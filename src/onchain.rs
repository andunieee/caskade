//! The onchain wallet: a single taproot address derived once from the recovery phrase.
//!
//! It only pays the fees of a unilateral exit and receives change, so one address is enough and
//! there is nothing to persist: its state is the address' UTXO set, fetched again on every sync.

use std::sync::{Arc, RwLock};

use ark_client::{
    Error,
    wallet::{Balance, OnchainWallet},
};
use ark_core::{SelectedUtxo, UtxoCoinSelection};
use bitcoin::{
    Address, Amount, FeeRate, OutPoint, Psbt, ScriptBuf, Sequence, Transaction, TxIn, TxOut,
    Witness, absolute,
    bip32::{DerivationPath, Xpriv},
    hashes::Hash,
    key::{Keypair, Secp256k1, TapTweak, TweakedKeypair},
    secp256k1::Message,
    sighash::{Prevouts, SighashCache, TapSighashType},
    taproot,
    transaction::Version,
};

use crate::ark::Esplora;

/// Below this a taproot output does not relay.
const P2TR_DUST: Amount = Amount::from_sat(330);

#[derive(Clone, Copy)]
struct Coin {
    outpoint: OutPoint,
    amount: Amount,
    confirmed: bool,
}

pub struct SingleKeyWallet {
    keypair: TweakedKeypair,
    address: Address,
    esplora: Arc<Esplora>,
    coins: RwLock<Vec<Coin>>,
}

impl SingleKeyWallet {
    /// Uses the first BIP86 receive address, the one the previous BDK wallet handed out first.
    pub fn new(xpriv: Xpriv, network: bitcoin::Network, esplora: Arc<Esplora>) -> Self {
        let secp = Secp256k1::new();
        let coin = if network == bitcoin::Network::Bitcoin {
            0
        } else {
            1
        };
        let path: DerivationPath = format!("m/86'/{coin}'/0'/0/0")
            .parse()
            .expect("valid derivation path");
        let key = xpriv
            .derive_priv(&secp, &path)
            .expect("hardened derivation from a master key");
        let keypair = Keypair::from_secret_key(&secp, &key.private_key);
        let (internal, _) = keypair.x_only_public_key();
        Self {
            keypair: keypair.tap_tweak(&secp, None),
            address: Address::p2tr(&secp, internal, None, network),
            esplora,
            coins: RwLock::new(Vec::new()),
        }
    }

    fn script(&self) -> ScriptBuf {
        self.address.script_pubkey()
    }

    fn coins(&self) -> Vec<Coin> {
        self.coins.read().expect("coins lock").clone()
    }

    /// Confirmed coins first: a TRUC child, like an exit's fee bump, may not spend unconfirmed
    /// outputs of another transaction than its parent.
    fn by_preference(&self) -> Vec<Coin> {
        let mut coins = self.coins();
        coins.sort_by_key(|c| (!c.confirmed, std::cmp::Reverse(c.amount)));
        coins
    }

    /// Spends every coin to `destination`, paying `fee_rate`. Returns the signed transaction.
    pub fn sweep(&self, destination: &Address, fee_rate: FeeRate) -> Result<Transaction, String> {
        let coins = self.coins();
        if coins.is_empty() {
            return Err("The onchain wallet is empty.".to_string());
        }
        let total: Amount = coins.iter().map(|c| c.amount).sum();
        let output = |value| TxOut {
            value,
            script_pubkey: destination.script_pubkey(),
        };
        let fee = fee_rate
            .fee_vb(vsize(&coins, &[output(total)]))
            .ok_or("Invalid fee rate")?;
        let amount = total
            .checked_sub(fee)
            .filter(|a| *a >= P2TR_DUST)
            .ok_or("Balance is too small to move")?;
        let mut psbt = self.psbt(&coins, vec![output(amount)])?;
        self.sign(&mut psbt).map_err(|e| e.to_string())?;
        psbt.extract_tx().map_err(|e| e.to_string())
    }

    fn psbt(&self, coins: &[Coin], output: Vec<TxOut>) -> Result<Psbt, String> {
        let mut psbt =
            Psbt::from_unsigned_tx(unsigned_tx(coins, output)).map_err(|e| e.to_string())?;
        for (input, coin) in psbt.inputs.iter_mut().zip(coins) {
            input.witness_utxo = Some(TxOut {
                value: coin.amount,
                script_pubkey: self.script(),
            });
        }
        Ok(psbt)
    }
}

fn unsigned_tx(coins: &[Coin], output: Vec<TxOut>) -> Transaction {
    Transaction {
        version: Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: coins
            .iter()
            .map(|c| TxIn {
                previous_output: c.outpoint,
                script_sig: ScriptBuf::new(),
                sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
                witness: Witness::new(),
            })
            .collect(),
        output,
    }
}

/// Virtual size once every input carries its key path signature.
fn vsize(coins: &[Coin], output: &[TxOut]) -> u64 {
    let mut tx = unsigned_tx(coins, output.to_vec());
    for input in &mut tx.input {
        input.witness = Witness::from_slice(&[[0u8; 64]]);
    }
    tx.vsize() as u64
}

impl OnchainWallet for SingleKeyWallet {
    fn get_onchain_address(&self) -> Result<Address, Error> {
        Ok(self.address.clone())
    }

    async fn sync(&self) -> Result<(), Error> {
        let coins = self
            .esplora
            .utxos(&self.script())
            .await
            .map_err(Error::wallet)?
            .into_iter()
            .map(|utxo| Coin {
                outpoint: OutPoint {
                    txid: utxo.txid,
                    vout: utxo.vout,
                },
                amount: utxo.value,
                confirmed: utxo.status.confirmed,
            })
            .collect();
        *self.coins.write().expect("coins lock") = coins;
        Ok(())
    }

    fn balance(&self) -> Result<Balance, Error> {
        let (confirmed, pending): (Vec<_>, Vec<_>) =
            self.coins().into_iter().partition(|c| c.confirmed);
        Ok(Balance {
            immature: Amount::ZERO,
            trusted_pending: Amount::ZERO,
            untrusted_pending: pending.iter().map(|c| c.amount).sum(),
            confirmed: confirmed.iter().map(|c| c.amount).sum(),
        })
    }

    fn prepare_send_to_address(
        &self,
        address: Address,
        amount: Amount,
        fee_rate: FeeRate,
    ) -> Result<Psbt, Error> {
        let recipient = TxOut {
            value: amount,
            script_pubkey: address.script_pubkey(),
        };
        let change = |value| TxOut {
            value,
            script_pubkey: self.script(),
        };
        let fee = |selected: &[Coin], output: &[TxOut]| {
            fee_rate
                .fee_vb(vsize(selected, output))
                .ok_or_else(|| Error::wallet("invalid fee rate"))
        };
        let mut selected = Vec::new();
        for coin in self.by_preference() {
            selected.push(coin);
            let total: Amount = selected.iter().map(|c| c.amount).sum();
            let with_change = [recipient.clone(), change(Amount::ZERO)];
            if let Some(left) = total.checked_sub(amount + fee(&selected, &with_change)?)
                && left >= P2TR_DUST
            {
                let output = vec![recipient, change(left)];
                return self.psbt(&selected, output).map_err(Error::wallet);
            }
            // Change too small to relay goes to the fee instead.
            let output = vec![recipient.clone()];
            if total >= amount + fee(&selected, &output)? {
                return self.psbt(&selected, output).map_err(Error::wallet);
            }
        }
        Err(Error::wallet(format!(
            "Insufficient funds: need {amount} plus fees"
        )))
    }

    /// Signs the inputs spending this wallet's address, leaving any other input alone.
    ///
    /// The signed transaction is assumed broadcast: its inputs leave the coin list and its
    /// outputs to this address join it, so the next fee bump of the same exit does not pick a
    /// spent coin before the next sync.
    fn sign(&self, psbt: &mut Psbt) -> Result<bool, Error> {
        let script = self.script();
        let prevouts = psbt
            .inputs
            .iter()
            .map(|input| input.witness_utxo.clone())
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Error::wallet("an input is missing its witness UTXO"))?;
        let secp = Secp256k1::new();
        let mut cache = SighashCache::new(&psbt.unsigned_tx);
        for (index, input) in psbt.inputs.iter_mut().enumerate() {
            if prevouts[index].script_pubkey != script || input.final_script_witness.is_some() {
                continue;
            }
            let sighash = cache
                .taproot_key_spend_signature_hash(
                    index,
                    &Prevouts::All(&prevouts),
                    TapSighashType::Default,
                )
                .map_err(Error::wallet)?;
            let message = Message::from_digest(sighash.to_byte_array());
            let signature = taproot::Signature {
                signature: secp.sign_schnorr(&message, &self.keypair.to_keypair()),
                sighash_type: TapSighashType::Default,
            };
            input.final_script_witness = Some(Witness::p2tr_key_spend(&signature));
        }

        let tx = &psbt.unsigned_tx;
        let txid = tx.compute_txid();
        let mut coins = self.coins.write().expect("coins lock");
        coins.retain(|c| !tx.input.iter().any(|i| i.previous_output == c.outpoint));
        for (vout, output) in tx.output.iter().enumerate() {
            if output.script_pubkey == script {
                coins.push(Coin {
                    outpoint: OutPoint {
                        txid,
                        vout: vout as u32,
                    },
                    amount: output.value,
                    confirmed: false,
                });
            }
        }
        Ok(psbt.inputs.iter().all(|i| i.final_script_witness.is_some()))
    }

    fn select_coins(&self, target_amount: Amount) -> Result<UtxoCoinSelection, Error> {
        let mut selected_utxos = Vec::new();
        let mut total_selected = Amount::ZERO;
        // The change output must relay too.
        for coin in self.by_preference() {
            if total_selected >= target_amount + P2TR_DUST {
                break;
            }
            selected_utxos.push(SelectedUtxo {
                outpoint: coin.outpoint,
                amount: coin.amount,
                address: self.address.clone(),
            });
            total_selected += coin.amount;
        }
        if total_selected < target_amount + P2TR_DUST {
            return Err(Error::wallet(format!(
                "Insufficient funds: need {target_amount}, have {total_selected}"
            )));
        }
        Ok(UtxoCoinSelection {
            selected_utxos,
            total_selected,
            change_amount: total_selected - target_amount,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use bitcoin::{Txid, XOnlyPublicKey, secp256k1::schnorr};

    use super::*;

    fn wallet(network: bitcoin::Network) -> SingleKeyWallet {
        let mnemonic = bip39::Mnemonic::from_str(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon \
             abandon about",
        )
        .unwrap();
        let xpriv = Xpriv::new_master(network, &mnemonic.to_seed("")).unwrap();
        let esplora = Arc::new(Esplora::new("http://localhost:3000").unwrap());
        SingleKeyWallet::new(xpriv, network, esplora)
    }

    fn fund(wallet: &SingleKeyWallet, amounts: &[(u64, bool)]) {
        *wallet.coins.write().unwrap() = amounts
            .iter()
            .enumerate()
            .map(|(i, &(sat, confirmed))| Coin {
                outpoint: OutPoint {
                    txid: Txid::from_byte_array([i as u8 + 1; 32]),
                    vout: 0,
                },
                amount: Amount::from_sat(sat),
                confirmed,
            })
            .collect();
    }

    #[test]
    fn uses_the_first_bip86_address() {
        // The first receive address of BIP86's test vector.
        assert_eq!(
            wallet(bitcoin::Network::Bitcoin).address.to_string(),
            "bc1p5cyxnuxmeuwuvkwfem96lqzszd02n6xdcjrs20cac6yqjjwudpxqkedrcr"
        );
    }

    #[test]
    fn sweep_signs_every_input() {
        let wallet = wallet(bitcoin::Network::Signet);
        fund(&wallet, &[(10_000, true), (5_000, false)]);
        let destination = wallet.address.clone();
        let tx = wallet
            .sweep(&destination, FeeRate::from_sat_per_vb(2).unwrap())
            .unwrap();

        assert_eq!(tx.input.len(), 2);
        assert_eq!(tx.output.len(), 1);
        let fee = 15_000 - tx.output[0].value.to_sat();
        assert_eq!(fee, 2 * tx.vsize() as u64);

        let prevouts = [10_000, 5_000].map(|sat| TxOut {
            value: Amount::from_sat(sat),
            script_pubkey: wallet.script(),
        });
        let key = XOnlyPublicKey::from_slice(&wallet.script().as_bytes()[2..]).unwrap();
        let secp = Secp256k1::new();
        for (index, input) in tx.input.iter().enumerate() {
            let sighash = SighashCache::new(&tx)
                .taproot_key_spend_signature_hash(
                    index,
                    &Prevouts::All(&prevouts),
                    TapSighashType::Default,
                )
                .unwrap();
            let signature = schnorr::Signature::from_slice(&input.witness[0]).unwrap();
            let message = Message::from_digest(sighash.to_byte_array());
            secp.verify_schnorr(&signature, &message, &key).unwrap();
        }

        // The sweep spent both coins and paid back to the address.
        let coins = wallet.coins();
        assert_eq!(coins.len(), 1);
        assert!(!coins[0].confirmed);
    }

    #[test]
    fn selects_confirmed_coins_first_and_keeps_change_above_dust() {
        let wallet = wallet(bitcoin::Network::Signet);
        fund(&wallet, &[(50_000, false), (1_000, true), (2_000, true)]);

        let selection = wallet.select_coins(Amount::from_sat(2_500)).unwrap();
        let picked: Vec<_> = selection
            .selected_utxos
            .iter()
            .map(|u| u.amount.to_sat())
            .collect();
        assert_eq!(picked, [2_000, 1_000]);
        assert_eq!(selection.change_amount.to_sat(), 500);

        // 2_900 leaves only 100 of change on the confirmed coins, below dust.
        let selection = wallet.select_coins(Amount::from_sat(2_900)).unwrap();
        assert_eq!(selection.selected_utxos.len(), 3);

        assert!(wallet.select_coins(Amount::from_sat(60_000)).is_err());
    }

    #[test]
    fn send_drops_dust_change_into_the_fee() {
        let wallet = wallet(bitcoin::Network::Signet);
        fund(&wallet, &[(10_000, true)]);
        let rate = FeeRate::from_sat_per_vb(1).unwrap();
        let destination = wallet.address.clone();

        let psbt = wallet
            .prepare_send_to_address(destination.clone(), Amount::from_sat(5_000), rate)
            .unwrap();
        assert_eq!(psbt.unsigned_tx.output.len(), 2);

        let psbt = wallet
            .prepare_send_to_address(destination.clone(), Amount::from_sat(9_800), rate)
            .unwrap();
        assert_eq!(psbt.unsigned_tx.output.len(), 1);

        assert!(
            wallet
                .prepare_send_to_address(destination, Amount::from_sat(9_950), rate)
                .is_err()
        );
    }
}
