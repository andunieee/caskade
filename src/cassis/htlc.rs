//! The HTLCs of Cassis payments, locked and claimed by the wallet's own Ark client.
//!
//! Cassis prepares a payment and hands over what to lock: the lockup is a plain offchain send
//! from the wallet's coins to the VHTLC address, and claims and refunds spend the VHTLC back to
//! the wallet's own address. No coins are ever moved to a wallet of Cassis's. The VHTLCs are
//! built with `cassis-arkade`'s helpers, so they are the ones Cassis receivers and routers expect.

use std::{sync::Arc, time::Duration};

use ark_client::GetVtxosRequestFilter;
use ark_core::{
    VTXO_CONDITION_KEY,
    send::{
        OffchainTransactions, SendReceiver, VtxoInput, build_offchain_transactions,
        sign_ark_transaction, sign_checkpoint_transaction,
    },
    server::VirtualTxOutPoint,
};
use async_trait::async_trait;
use bitcoin::{
    Amount, XOnlyPublicKey, absolute,
    key::{Keypair, Secp256k1},
    psbt,
    secp256k1::{Message, schnorr},
    taproot::LeafVersion,
};
use cassis_core::{
    Bytes32, Htlc, HtlcDescriptor, HtlcFunder, HtlcReceiver, HtlcRequest, InvoiceTarget,
    NetworkError, NetworkId, OutgoingHtlcs, OutgoingState, XOnlyPubKey, sats_for_msat, unix_now,
};
use cassis_networks::arkade::{
    SWEEP_MARGIN_SECS, VhtlcOptions, VhtlcScript, check_timelocks, exit_delay_secs,
    outgoing_vhtlc_options, preimage_from_psbt, vhtlc_descriptor, vhtlc_options, vhtlc_script,
};

use super::store::Store;
use crate::ark::Backend;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);

fn failed(error: impl std::fmt::Display) -> NetworkError {
    NetworkError::network(error)
}

/// What the HTLCs need to know of the server, read when they are made or spent.
struct Operator {
    signer: XOnlyPublicKey,
    /// The server rejects VHTLCs with an exit delay shorter than its own.
    exit_delay_floor_secs: u32,
    dust_sat: u64,
    network: bitcoin::Network,
}

pub(crate) struct ArkHtlcs {
    network: NetworkId,
    backend: Backend,
    keypair: Keypair,
    store: Arc<Store>,
}

impl ArkHtlcs {
    pub(crate) fn new(network: NetworkId, backend: Backend, store: Arc<Store>) -> Self {
        Self {
            network,
            keypair: backend.htlc_keypair(),
            backend,
            store,
        }
    }

    fn xonly(&self) -> XOnlyPublicKey {
        self.keypair.x_only_public_key().0
    }

    /// Where payers lock their HTLCs to: the same key whatever the payment.
    fn claim_target(&self) -> InvoiceTarget {
        InvoiceTarget::Arkade {
            network: self.network.clone(),
            target: XOnlyPubKey::from_bytes(self.xonly().serialize()).expect("valid key"),
        }
    }

    async fn operator(&self) -> Result<Operator, NetworkError> {
        let info = self.backend.client().server_info().await.map_err(failed)?;
        Ok(Operator {
            signer: info.signer_pk.x_only_public_key().0,
            exit_delay_floor_secs: exit_delay_secs(info.unilateral_exit_delay),
            dust_sat: info.dust.to_sat(),
            network: info.network,
        })
    }

    async fn script(&self, htlc: &Htlc) -> Result<(VhtlcOptions, VhtlcScript), NetworkError> {
        let operator = self.operator().await?;
        let options = vhtlc_options(htlc, operator.signer)?;
        let script = vhtlc_script(&options, operator.network)?;
        Ok((options, script))
    }

    /// Every VTXO at the VHTLC address, spent or not.
    async fn outpoints(
        &self,
        script: &VhtlcScript,
    ) -> Result<Vec<VirtualTxOutPoint>, NetworkError> {
        self.backend
            .client()
            .get_virtual_tx_outpoints(std::iter::once(script.address()))
            .await
            .map_err(failed)
    }

    /// The unspent VTXOs at the VHTLC address, largest first: anyone can send more there.
    async fn unspent(&self, script: &VhtlcScript) -> Result<Vec<VirtualTxOutPoint>, NetworkError> {
        let mut unspent: Vec<_> = self
            .outpoints(script)
            .await?
            .into_iter()
            .filter(|o| !o.is_spent && !o.is_swept && o.amount > Amount::ZERO)
            .collect();
        unspent.sort_by_key(|o| std::cmp::Reverse(o.amount));
        Ok(unspent)
    }

    /// The preimage a spend of the VHTLC revealed, if one was a claim; `Some(None)` if it was
    /// only refunded, `None` while nothing spent it.
    async fn revealed(
        &self,
        script: &VhtlcScript,
    ) -> Result<Option<Option<Bytes32>>, NetworkError> {
        let mut refunded = false;
        for outpoint in self.outpoints(script).await? {
            let Some(txid) = outpoint.is_spent.then_some(outpoint.ark_txid).flatten() else {
                continue;
            };
            let txs = tokio::time::timeout(
                RPC_TIMEOUT,
                self.backend.client().network_client().get_virtual_txs(
                    vec![txid.to_string()],
                    None,
                    None,
                ),
            )
            .await
            .map_err(|_| failed("get_virtual_txs timed out"))?
            .map_err(failed)?;
            let psbt = txs
                .txs
                .into_iter()
                .next()
                .ok_or_else(|| failed("spending transaction not found"))?;
            match preimage_from_psbt(&psbt).map_err(failed)? {
                Some(preimage) => return Ok(Some(Some(Bytes32(preimage)))),
                None => refunded = true,
            }
        }
        Ok(refunded.then_some(None))
    }

    /// Spend the largest VTXO at the VHTLC address, worth at least `amount`, to the wallet's
    /// own address: through the claim leaf with `preimage`, else the refund leaf.
    async fn spend(
        &self,
        options: &VhtlcOptions,
        script: &VhtlcScript,
        amount: Amount,
        preimage: Option<[u8; 32]>,
    ) -> Result<bitcoin::Txid, NetworkError> {
        let client = self.backend.client();
        let info = client.server_info().await.map_err(failed)?;
        let vtxo = self
            .unspent(script)
            .await?
            .into_iter()
            .find(|vtxo| vtxo.amount >= amount)
            .ok_or_else(|| failed("no unspent virtual output of the HTLC at the VHTLC address"))?;
        let (address, _) = client.get_offchain_address().await.map_err(failed)?;
        let (leaf, locktime) = match preimage {
            Some(_) => (script.claim_script(), None),
            None => (
                script.refund_without_receiver_script(),
                Some(absolute::LockTime::from_consensus(options.refund_locktime)),
            ),
        };
        let control_block = script
            .taproot_spend_info()
            .control_block(&(leaf.clone(), LeafVersion::TapScript))
            .ok_or_else(|| failed("control block missing for VHTLC leaf"))?;
        let input = VtxoInput::new(
            leaf,
            locktime,
            control_block,
            // `tapscripts` consumes the script, which is no `Clone`.
            vhtlc_script(options, info.network)?.tapscripts(),
            script.script_pubkey(),
            vtxo.amount,
            vtxo.outpoint,
            vtxo.assets,
        );
        let outputs = [SendReceiver::bitcoin(address, vtxo.amount)];
        let OffchainTransactions {
            mut ark_tx,
            checkpoint_txs,
        } = build_offchain_transactions(&outputs, &address, std::slice::from_ref(&input), &info)
            .map_err(failed)?;
        let sign = signer(self.keypair, preimage);
        sign_ark_transaction(sign.clone(), &mut ark_tx, 0).map_err(failed)?;
        let txid = ark_tx.unsigned_tx.compute_txid();

        let network = client.network_client();
        let submitted = tokio::time::timeout(
            RPC_TIMEOUT,
            network.submit_offchain_transaction_request(ark_tx, checkpoint_txs),
        )
        .await
        .map_err(|_| failed("submitting the spend timed out"))?
        .map_err(failed)?;
        let mut checkpoint = submitted
            .signed_checkpoint_txs
            .first()
            .cloned()
            .ok_or_else(|| failed("the operator returned no checkpoint"))?;
        sign_checkpoint_transaction(sign, &mut checkpoint).map_err(failed)?;
        tokio::time::timeout(
            RPC_TIMEOUT,
            network.finalize_offchain_transaction(txid, vec![checkpoint]),
        )
        .await
        .map_err(|_| failed("finalizing the spend timed out"))?
        .map_err(failed)?;
        Ok(txid)
    }

    /// Renew every spendable coin whose batch expires before `deadline`: an offchain send's
    /// outputs expire with its inputs' batch, so a VHTLC funded by them would expire too early.
    async fn refresh_coins_expiring_before(&self, deadline: u64) -> Result<(), NetworkError> {
        let client = self.backend.client();
        let expiring = || async {
            let vtxos = client
                .list_vtxos_filtered(GetVtxosRequestFilter::Spendable)
                .await
                .map_err(failed)?;
            Ok::<_, NetworkError>(
                vtxos
                    .spendable_offchain()
                    .map(|entry| entry.vtxo())
                    .filter(|vtxo| u64::try_from(vtxo.expires_at).unwrap_or(0) < deadline)
                    .map(|vtxo| vtxo.outpoint)
                    .collect::<Vec<_>>(),
            )
        };
        let outpoints = expiring().await?;
        if outpoints.is_empty() {
            return Ok(());
        }
        log::info!(
            "renewing {} coins before locking a Cassis HTLC",
            outpoints.len()
        );
        client
            .settle_vtxos(&mut rand::rngs::OsRng, &outpoints, &[])
            .await
            .map_err(failed)?;
        if !expiring().await?.is_empty() {
            return Err(NetworkError::invalid(
                "the operator's batches expire before this payment would, even renewed",
            ));
        }
        Ok(())
    }
}

/// Signs a VHTLC spend with `keypair`. A claim carries the preimage in the `condition` field of
/// the input, which the finalizer turns into the first witness element.
fn signer(
    keypair: Keypair,
    preimage: Option<[u8; 32]>,
) -> impl Fn(
    &mut psbt::Input,
    Message,
) -> Result<Vec<(schnorr::Signature, XOnlyPublicKey)>, ark_core::Error>
+ Clone {
    move |input: &mut psbt::Input, message: Message| {
        if let Some(preimage) = preimage {
            // `[witness element count][varint length][preimage]`, the SDK's own encoding.
            let mut condition = vec![1u8, preimage.len() as u8];
            condition.extend_from_slice(&preimage);
            input.unknown.insert(
                psbt::raw::Key {
                    type_value: 222,
                    key: VTXO_CONDITION_KEY.to_vec(),
                },
                condition,
            );
        }
        let signature = Secp256k1::new().sign_schnorr_no_aux_rand(&message, &keypair);
        Ok(vec![(signature, keypair.x_only_public_key().0)])
    }
}

#[async_trait]
impl OutgoingHtlcs for ArkHtlcs {
    fn network_id(&self) -> NetworkId {
        self.network.clone()
    }

    async fn check_outgoing(&self, htlc: &Htlc) -> Result<OutgoingState, NetworkError> {
        let (_, script) = self.script(htlc).await?;
        // Only our refund spends it without the preimage: any spend showing one is a claim.
        Ok(match self.revealed(&script).await? {
            Some(Some(preimage)) => OutgoingState::Claimed(preimage),
            Some(None) => OutgoingState::Refunded,
            None => OutgoingState::Pending,
        })
    }

    async fn refund_outgoing(&self, htlc: &Htlc) -> Result<(), NetworkError> {
        let (options, script) = self.script(htlc).await?;
        let tip = self.backend.tip_time().await.map_err(failed)?;
        if u64::from(options.refund_locktime) > tip {
            return Err(failed(format!(
                "refund opens at {}, chain tip is at {tip}",
                options.refund_locktime
            )));
        }
        // Never funded: nothing to take back.
        if self.outpoints(&script).await?.is_empty() {
            return Ok(());
        }
        let txid = self.spend(&options, &script, Amount::ZERO, None).await?;
        log::info!("refunded Cassis HTLC {}: {txid}", htlc.payment_hash);
        self.store.update(&htlc.payment_hash.to_string(), |p| {
            p.refund_txid = Some(txid.to_string())
        });
        Ok(())
    }
}

#[async_trait]
impl HtlcFunder for ArkHtlcs {
    async fn fund(&self, request: &HtlcRequest) -> Result<HtlcDescriptor, NetworkError> {
        let InvoiceTarget::Arkade {
            target: receiver, ..
        } = &request.target
        else {
            return Err(NetworkError::invalid(
                "arkade HTLCs are locked to an x-only key",
            ));
        };
        let operator = self.operator().await?;
        let amount_sat = sats_for_msat(request.amount_msat);
        if amount_sat < operator.dust_sat {
            return Err(NetworkError::invalid(format!(
                "{amount_sat} sats is below the operator's dust limit of {} sats",
                operator.dust_sat
            )));
        }
        let options = outgoing_vhtlc_options(
            &request.payment_hash,
            self.xonly(),
            receiver,
            operator.signer,
            request.expiry,
            operator.exit_delay_floor_secs,
        )?;

        let balance = self
            .backend
            .client()
            .offchain_balance()
            .await
            .map_err(failed)?;
        let available = balance.confirmed().to_sat() + balance.pre_confirmed().to_sat();
        if available < amount_sat {
            return Err(NetworkError::invalid(format!(
                "need {amount_sat} sats, the wallet has {available}"
            )));
        }
        // The server rejects change below its dust limit.
        let change = available - amount_sat;
        if change > 0 && change < operator.dust_sat {
            return Err(NetworkError::invalid(format!(
                "paying {amount_sat} sats would leave {change} sats of change, below the server's \
                 dust limit of {} sats",
                operator.dust_sat
            )));
        }

        self.refresh_coins_expiring_before(request.expiry.saturating_add(SWEEP_MARGIN_SECS))
            .await?;
        let address = vhtlc_script(&options, operator.network)?.address();
        let txid = self
            .backend
            .client()
            .send(vec![SendReceiver::bitcoin(
                address,
                Amount::from_sat(amount_sat),
            )])
            .await
            .map_err(|e| failed(format!("lock: {e}")))?;
        self.backend.record_sent(txid);
        log::info!(
            "locked {amount_sat} sats for Cassis payment {} until {}: {txid}",
            request.payment_hash,
            request.expiry
        );
        self.store.update(&request.payment_hash.to_string(), |p| {
            p.txid = Some(txid.to_string());
            p.locked_sat = amount_sat;
            p.refund_at = Some(u64::from(options.refund_locktime));
        });
        Ok(vhtlc_descriptor(&options))
    }
}

#[async_trait]
impl HtlcReceiver for ArkHtlcs {
    fn network_id(&self) -> NetworkId {
        self.network.clone()
    }

    fn incoming_delta_secs(&self) -> u64 {
        self.network.default_incoming_delta()
    }

    async fn incoming_target(
        &self,
        _payment_hash: Bytes32,
        _amount_msat: u64,
        _expiry: u64,
    ) -> Result<InvoiceTarget, NetworkError> {
        Ok(self.claim_target())
    }

    async fn cancel_incoming(&self, _payment_hash: Bytes32) -> Result<(), NetworkError> {
        Ok(())
    }

    async fn verify_incoming(&self, htlc: &Htlc) -> Result<(), NetworkError> {
        if !htlc.descriptor.pays(&self.claim_target()) {
            return Err(NetworkError::invalid(
                "HTLC is not addressed to this wallet",
            ));
        }
        let operator = self.operator().await?;
        let options = vhtlc_options(htlc, operator.signer)?;
        check_timelocks(&options, operator.exit_delay_floor_secs)?;
        if u64::from(options.refund_locktime) < htlc.expiry {
            return Err(NetworkError::invalid("refund opens before the expiry"));
        }
        // The address is rebuilt from the payment hash, our key and our server, so coins there
        // are bound to all three. The claim picks the largest.
        let script = vhtlc_script(&options, operator.network)?;
        let vtxo = self
            .unspent(&script)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| {
                NetworkError::not_yet("no unspent virtual output at the VHTLC address")
            })?;
        if vtxo.amount < Amount::from_sat(sats_for_msat(htlc.amount_msat)) {
            return Err(NetworkError::invalid("VHTLC is worth less than the HTLC"));
        }
        let expires_at = u64::try_from(vtxo.expires_at).unwrap_or(0);
        if expires_at < htlc.expiry.saturating_add(SWEEP_MARGIN_SECS) {
            return Err(NetworkError::invalid(format!(
                "VHTLC's batch expires at {expires_at}, less than {SWEEP_MARGIN_SECS}s after the HTLC"
            )));
        }
        Ok(())
    }

    async fn claim_incoming(&self, htlc: &Htlc, preimage: Bytes32) -> Result<(), NetworkError> {
        let (options, script) = self.script(htlc).await?;
        let amount = Amount::from_sat(sats_for_msat(htlc.amount_msat));
        let txid = match self
            .spend(&options, &script, amount, Some(preimage.0))
            .await
        {
            Ok(txid) => txid.to_string(),
            // An earlier attempt whose answer was lost claimed it.
            Err(error) => match self.revealed(&script).await {
                Ok(Some(Some(revealed))) if revealed == preimage => {
                    self.store.update(&htlc.payment_hash.to_string(), |p| {
                        p.settled_at.get_or_insert_with(unix_now);
                    });
                    return Ok(());
                }
                _ => return Err(error),
            },
        };
        log::info!("claimed Cassis HTLC {}: {txid}", htlc.payment_hash);
        self.store.update(&htlc.payment_hash.to_string(), |p| {
            p.txid = Some(txid);
            p.settled_at = Some(unix_now());
        });
        Ok(())
    }
}
