//! Arkade backend built on `ark-client`.
//!
//! The SDK is tokio based while Freya runs its own executor, so every SDK call is spawned on a
//! dedicated runtime and awaited through its `JoinHandle`.

use std::{
    collections::{
        HashMap,
        HashSet,
    },
    future::Future,
    str::FromStr,
    sync::{
        Arc,
        LazyLock,
    },
};

use ark_bdk_wallet::Wallet as BdkWallet;
use ark_client::{
    Blockchain,
    Error,
    GetVtxosRequestFilter,
    InMemorySwapStorage,
    OfflineClient,
    OfflineClientConfig,
    SpendStatus,
    TxStatus,
    wallet::OnchainWallet,
};
use ark_core::{
    ArkAddress,
    ExplorerUtxo,
    history,
    send::SendReceiver,
};
use bitcoin::{
    Address,
    Amount,
    OutPoint,
    Transaction,
    Txid,
    bip32::Xpriv,
};
use rand::{
    SeedableRng,
    rngs::StdRng,
};

use crate::state::Network;

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("failed to start tokio runtime")
});

/// Runs `future` on the tokio runtime and awaits the result from any executor.
async fn on_runtime<T: Send + 'static>(future: impl Future<Output = T> + Send + 'static) -> T {
    RUNTIME.spawn(future).await.expect("backend task panicked")
}

fn describe(error: impl std::fmt::Display) -> String {
    error.to_string()
}

type ArkClient = ark_client::Client<Esplora, BdkWallet, InMemorySwapStorage>;

#[derive(Clone)]
pub struct ConnectionConfig {
    pub network: Network,
    pub ark_server: String,
    pub esplora: String,
}

/// A connected wallet. Cheap to clone, compared by identity.
#[derive(Clone)]
pub struct Backend(Arc<Inner>);

struct Inner {
    client: ArkClient,
    esplora: Arc<Esplora>,
    onchain: Arc<BdkWallet>,
}

impl PartialEq for Backend {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

pub async fn connect(config: ConnectionConfig) -> Result<Backend, String> {
    on_runtime(async move {
        let mnemonic = crate::storage::load_or_create_mnemonic()?;
        let network = config.network.bitcoin();
        let xpriv = Xpriv::new_master(network, &mnemonic.to_seed("")).map_err(describe)?;

        let esplora = Arc::new(Esplora::new(&config.esplora)?);
        let onchain = Arc::new(
            BdkWallet::new_from_xpriv(xpriv, network, &config.esplora).map_err(describe)?,
        );
        let client_config = OfflineClientConfig {
            ark_server_url: config.ark_server,
            ..Default::default()
        };

        let client = OfflineClient::with_bip32(
            client_config,
            xpriv,
            None,
            esplora.clone(),
            onchain.clone(),
            Arc::new(InMemorySwapStorage::new()),
        )
        .connect()
        .await
        .map_err(describe)?;

        // Contracts are only kept in memory, so find the keys that were used before.
        if let Err(e) = client.restore_contracts(20).await {
            log::warn!("could not restore contracts: {e}");
        }

        Ok(Backend(Arc::new(Inner {
            client,
            esplora,
            onchain,
        })))
    })
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VtxoStatus {
    PreConfirmed,
    Confirmed,
    Recoverable,
}

#[derive(Clone, PartialEq)]
pub struct Vtxo {
    pub outpoint: String,
    pub amount_sat: u64,
    pub expires_at: i64,
    pub status: VtxoStatus,
}

#[derive(Clone, PartialEq)]
pub struct BoardingOutput {
    pub outpoint: String,
    pub address: String,
    pub amount_sat: u64,
    pub confirmations: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TxKind {
    /// An offchain transfer between VTXOs.
    Ark,
    /// An onchain deposit into a boarding address.
    Boarding,
    /// VTXOs renewed or moved in a batch.
    Settlement,
    /// VTXOs exited to an onchain address.
    Offboard,
}

#[derive(Clone, PartialEq)]
pub struct HistoryEntry {
    pub txid: String,
    pub kind: TxKind,
    pub amount_sat: i64,
    /// Unix seconds, `None` while an onchain transaction is unconfirmed.
    pub time: Option<i64>,
    pub pending: bool,
}

#[derive(Clone, PartialEq)]
pub struct Server {
    pub version: String,
    pub dust_sat: u64,
    pub session_duration_secs: u64,
    pub vtxo_min_sat: Option<u64>,
}

#[derive(Clone, PartialEq)]
pub struct Snapshot {
    pub pre_confirmed_sat: u64,
    pub confirmed_sat: u64,
    pub recoverable_sat: u64,
    /// Boarding deposits that are not yet part of a batch.
    pub boarding_sat: u64,
    /// Balance of the plain onchain wallet.
    pub onchain_sat: u64,
    pub vtxos: Vec<Vtxo>,
    pub boarding: Vec<BoardingOutput>,
    pub history: Vec<HistoryEntry>,
    pub ark_address: String,
    pub boarding_address: String,
    pub onchain_address: String,
    pub server: Server,
}

impl Snapshot {
    pub fn offchain_sat(&self) -> u64 {
        self.pre_confirmed_sat + self.confirmed_sat + self.recoverable_sat
    }
}

impl Backend {
    /// Fetches everything the UI shows.
    pub async fn snapshot(&self) -> Result<Snapshot, String> {
        let inner = self.0.clone();
        on_runtime(async move {
            let client = &inner.client;

            // The onchain wallet is separate and best effort, the Ark data is what matters.
            let onchain_sat = match inner.onchain.sync().await {
                Ok(()) => inner
                    .onchain
                    .balance()
                    .map(|b| (b.confirmed + b.trusted_pending + b.untrusted_pending).to_sat())
                    .unwrap_or_default(),
                Err(e) => {
                    log::warn!("onchain sync failed: {e}");
                    0
                }
            };

            let balance = client.offchain_balance().await.map_err(describe)?;
            let vtxo_list = client
                .list_vtxos_filtered(GetVtxosRequestFilter::Renewable)
                .await
                .map_err(describe)?;

            let mut vtxos = Vec::new();
            for (list, status) in [
                (vtxo_list.pre_confirmed().collect::<Vec<_>>(), VtxoStatus::PreConfirmed),
                (vtxo_list.confirmed().collect(), VtxoStatus::Confirmed),
                (vtxo_list.recoverable().collect(), VtxoStatus::Recoverable),
            ] {
                vtxos.extend(list.into_iter().map(|entry| Vtxo {
                    outpoint: entry.vtxo().outpoint.to_string(),
                    amount_sat: entry.vtxo().amount.to_sat(),
                    expires_at: entry.vtxo().expires_at,
                    status,
                }));
            }
            vtxos.sort_by(|a, b| {
                a.expires_at
                    .cmp(&b.expires_at)
                    .then(b.amount_sat.cmp(&a.amount_sat))
            });

            let mut boarding = Vec::new();
            let mut seen = HashSet::new();
            for address in client.get_boarding_addresses().await.map_err(describe)? {
                let outputs = inner
                    .esplora
                    .find_outpoints(&address)
                    .await
                    .map_err(describe)?;
                for utxo in outputs.into_iter().filter(|u| !u.is_spent) {
                    if seen.insert(utxo.outpoint) {
                        boarding.push(BoardingOutput {
                            outpoint: utxo.outpoint.to_string(),
                            address: address.to_string(),
                            amount_sat: utxo.amount.to_sat(),
                            confirmations: utxo.confirmations,
                        });
                    }
                }
            }
            boarding.sort_by_key(|b| std::cmp::Reverse(b.amount_sat));

            let history = client
                .transaction_history()
                .await
                .map_err(describe)?
                .into_iter()
                .map(history_entry)
                .collect::<Vec<_>>();

            let (ark_address, _) = client.get_offchain_address().await.map_err(describe)?;
            let boarding_address = client.get_boarding_address().await.map_err(describe)?;
            let onchain_address = client.get_onchain_address().map_err(describe)?;

            let info = client.server_info().await.map_err(describe)?;

            Ok(Snapshot {
                pre_confirmed_sat: balance.pre_confirmed().to_sat(),
                confirmed_sat: balance.confirmed().to_sat(),
                recoverable_sat: balance.recoverable().to_sat()
                    + balance.pending_recovery().to_sat(),
                boarding_sat: boarding.iter().map(|b| b.amount_sat).sum(),
                onchain_sat,
                vtxos,
                boarding,
                history,
                ark_address: ark_address.encode(),
                boarding_address: boarding_address.to_string(),
                onchain_address: onchain_address.to_string(),
                server: Server {
                    version: info.version,
                    dust_sat: info.dust.to_sat(),
                    session_duration_secs: info.session_duration,
                    vtxo_min_sat: info.vtxo_min_amount.map(|a| a.to_sat()),
                },
            })
        })
        .await
    }

    /// Sends `amount_sat` to an Ark address, returns the Ark transaction id.
    pub async fn send(&self, address: ArkAddress, amount_sat: u64) -> Result<String, String> {
        let inner = self.0.clone();
        on_runtime(async move {
            let receiver = SendReceiver::bitcoin(address, Amount::from_sat(amount_sat));
            inner
                .client
                .send(vec![receiver])
                .await
                .map(|txid| txid.to_string())
                .map_err(describe)
        })
        .await
    }

    /// Joins the next batch with boarding outputs and VTXOs that need renewing.
    pub async fn settle(&self) -> Result<Option<String>, String> {
        let inner = self.0.clone();
        on_runtime(async move {
            let mut rng = StdRng::from_entropy();
            inner
                .client
                .settle(&mut rng)
                .await
                .map(|txid| txid.map(|t| t.to_string()))
                .map_err(describe)
        })
        .await
    }

    /// Joins the next batch with every VTXO and boarding output, refreshing all expiries.
    pub async fn settle_all(&self) -> Result<Option<String>, String> {
        let inner = self.0.clone();
        on_runtime(async move {
            let mut rng = StdRng::from_entropy();
            inner
                .client
                .settle_all(&mut rng)
                .await
                .map(|txid| txid.map(|t| t.to_string()))
                .map_err(describe)
        })
        .await
    }

    /// Settles only the given VTXOs.
    pub async fn settle_vtxos(&self, outpoints: Vec<String>) -> Result<Option<String>, String> {
        let inner = self.0.clone();
        on_runtime(async move {
            let outpoints = outpoints
                .iter()
                .map(|o| OutPoint::from_str(o).map_err(describe))
                .collect::<Result<Vec<_>, _>>()?;
            let mut rng = StdRng::from_entropy();
            inner
                .client
                .settle_vtxos(&mut rng, &outpoints, &[])
                .await
                .map(|txid| txid.map(|t| t.to_string()))
                .map_err(describe)
        })
        .await
    }
}

fn history_entry(tx: history::Transaction) -> HistoryEntry {
    let (kind, amount_sat, pending) = match tx {
        history::Transaction::Boarding {
            amount,
            confirmed_at,
            ..
        } => (
            TxKind::Boarding,
            amount.to_sat() as i64,
            confirmed_at.is_none(),
        ),
        history::Transaction::Commitment { amount, .. } => {
            (TxKind::Settlement, amount.to_sat(), false)
        }
        history::Transaction::Ark {
            amount, is_settled, ..
        } => (TxKind::Ark, amount.to_sat(), !is_settled),
        history::Transaction::Offboard {
            amount,
            confirmed_at,
            ..
        } => (
            TxKind::Offboard,
            -(amount.to_sat() as i64),
            confirmed_at.is_none(),
        ),
    };

    HistoryEntry {
        txid: tx.txid().to_string(),
        kind,
        amount_sat,
        time: tx.created_at(),
        pending,
    }
}

/// Extracts an Ark address from pasted or scanned text.
///
/// Accepts a bare address, an `ark:` prefix, or a BIP21 URI carrying an `ark=` parameter.
pub fn parse_ark_address(raw: &str) -> Result<ArkAddress, String> {
    let text = raw.trim();
    let candidate = text
        .split_once('?')
        .and_then(|(_, query)| {
            query
                .split('&')
                .find_map(|pair| pair.strip_prefix("ark="))
        })
        .unwrap_or_else(|| text.strip_prefix("ark:").filter(|rest| !rest.starts_with("1")).unwrap_or(text));

    ArkAddress::decode(candidate).map_err(|_| "Not a valid Ark address".to_string())
}

/// Esplora backed [`Blockchain`] used by the Ark client.
pub struct Esplora {
    client: esplora_client::AsyncClient,
}

impl Esplora {
    fn new(url: &str) -> Result<Self, String> {
        let client = esplora_client::Builder::new(url)
            .build_async()
            .map_err(describe)?;
        Ok(Self { client })
    }
}

impl Blockchain for Esplora {
    async fn find_outpoints(&self, address: &Address) -> Result<Vec<ExplorerUtxo>, Error> {
        let height = self.client.get_height().await.map_err(Error::consumer)?;

        let script_pubkey = address.script_pubkey();
        let txs = self
            .client
            .scripthash_txs(&script_pubkey, None)
            .await
            .map_err(Error::consumer)?;

        let spent: HashSet<OutPoint> = txs
            .iter()
            .flat_map(|tx| {
                tx.vin
                    .iter()
                    .filter(|input| {
                        input
                            .prevout
                            .as_ref()
                            .is_some_and(|prevout| prevout.scriptpubkey == script_pubkey)
                    })
                    .map(|input| OutPoint {
                        txid: input.txid,
                        vout: input.vout,
                    })
            })
            .collect();

        Ok(txs
            .into_iter()
            .flat_map(|tx| {
                let confirmations = tx
                    .status
                    .block_height
                    .and_then(|h| height.checked_sub(h))
                    .map_or(0, |depth| depth as u64 + 1);
                let block_time = tx.status.block_time;
                let spent = &spent;
                let script_pubkey = &script_pubkey;
                tx.vout
                    .iter()
                    .enumerate()
                    .filter(|(_, out)| out.scriptpubkey == *script_pubkey)
                    .map(|(vout, out)| {
                        let outpoint = OutPoint {
                            txid: tx.txid,
                            vout: vout as u32,
                        };
                        ExplorerUtxo {
                            outpoint,
                            amount: Amount::from_sat(out.value),
                            confirmation_blocktime: block_time,
                            confirmations,
                            is_spent: spent.contains(&outpoint),
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .collect())
    }

    async fn find_tx(&self, txid: &Txid) -> Result<Option<Transaction>, Error> {
        self.client.get_tx(txid).await.map_err(Error::consumer)
    }

    async fn get_tx_status(&self, txid: &Txid) -> Result<TxStatus, Error> {
        let info = self
            .client
            .get_tx_info(txid)
            .await
            .map_err(Error::consumer)?;

        Ok(TxStatus {
            confirmed_at: info.and_then(|s| s.status.block_time.map(|t| t as i64)),
        })
    }

    async fn get_output_status(&self, txid: &Txid, vout: u32) -> Result<SpendStatus, Error> {
        let status = self
            .client
            .get_output_status(txid, vout as u64)
            .await
            .map_err(Error::consumer)?;

        Ok(SpendStatus {
            spend_txid: status.and_then(|s| s.txid),
        })
    }

    async fn broadcast(&self, tx: &Transaction) -> Result<(), Error> {
        self.client.broadcast(tx).await.map_err(Error::consumer)
    }

    async fn get_fee_rate(&self) -> Result<f64, Error> {
        let estimates: HashMap<u16, f64> = self
            .client
            .get_fee_estimates()
            .await
            .map_err(Error::consumer)?;
        Ok(estimates.get(&2).copied().unwrap_or(1.0))
    }

    async fn broadcast_package(&self, _txs: &[&Transaction]) -> Result<(), Error> {
        Err(Error::consumer("package broadcast is not supported by esplora"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address() -> String {
        use bitcoin::{
            XOnlyPublicKey,
            key::TweakedPublicKey,
        };
        let key = XOnlyPublicKey::from_str(
            "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        ArkAddress::new(
            bitcoin::Network::Signet,
            key,
            TweakedPublicKey::dangerous_assume_tweaked(key),
        )
        .encode()
    }

    #[test]
    fn parses_bare_and_bip21_addresses() {
        let address = address();
        let bare = parse_ark_address(&address);
        assert_eq!(bare.is_ok(), true, "{bare:?}");
        let uri = format!("bitcoin:tb1qexample?amount=0.001&ark={address}");
        assert_eq!(parse_ark_address(&uri), bare);
        assert!(parse_ark_address("lnbc1230n1pjexample").is_err());
        assert!(parse_ark_address("").is_err());
    }

    /// Connects to Mutinynet with a throwaway wallet.
    #[test]
    #[ignore = "needs network"]
    fn connects_and_reads_snapshot() {
        let dir = std::env::temp_dir().join(format!("caskade-test-{}", std::process::id()));
        crate::storage::set_data_dir(dir);
        let network = Network::Mutinynet;
        let snapshot = futures_lite_block(async {
            let backend = connect(ConnectionConfig {
                network,
                ark_server: network.default_ark_server().to_string(),
                esplora: network.default_esplora().to_string(),
            })
            .await
            .expect("connect");
            backend.snapshot().await.expect("snapshot")
        });
        assert!(snapshot.ark_address.starts_with("tark1"));
        assert!(snapshot.boarding_address.starts_with("tb1"));
        assert_eq!(snapshot.offchain_sat(), 0);
    }

    fn futures_lite_block<T>(future: impl Future<Output = T>) -> T {
        async_io::block_on(future)
    }
}
