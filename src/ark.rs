//! Arkade backend built on `ark-client`.
//!
//! The SDK is tokio based while Freya runs its own executor, so every SDK call is spawned on a
//! dedicated runtime and awaited through its `JoinHandle`.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    str::FromStr,
    sync::{Arc, LazyLock},
    time::Duration,
};

use ark_client::{
    AnnotatedVtxoList, Bip32KeyProvider, Blockchain, ContractManager, ContractStore, Error,
    InMemorySwapStorage, OfflineClient, OfflineClientConfig, SpendStatus, SqliteContractStore,
    TxStatus, wallet::OnchainWallet,
};
use ark_core::{
    ArkAddress, BoardingOutput as ArkBoardingOutput, ExplorerUtxo,
    contract::{BoardingContract, ContractState, ContractType, SpendPathKind},
    history,
    send::SendReceiver,
    server::{self, GetVtxosRequest, SubscriptionResponse, VirtualTxOutPoint},
};
use bip39::Mnemonic;
use bitcoin::{
    Address, Amount, FeeRate, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Txid,
    Witness, absolute,
    bip32::{ChildNumber, DerivationPath, Xpriv},
    hashes::Hash,
    key::{Keypair, Secp256k1},
    relative,
    secp256k1::Message,
    sighash::{Prevouts, SighashCache, TapSighashType},
    taproot::{ControlBlock, LeafVersion, TapLeafHash},
    transaction::Version,
};
use futures::StreamExt;
use rand::{SeedableRng, rngs::StdRng};

use crate::{
    onchain::SingleKeyWallet,
    state::Network,
    storage,
    vtxo_store::{SYNC_OVERLAP_MS, SYNC_SAFETY_LAG_MS, VtxoStore},
};

/// rustls cannot pick a process-level `CryptoProvider` automatically when more than one provider
/// feature is enabled. That is the case here: reqwest turns on `ring` while rustls' default
/// features turn on `aws-lc-rs`. Install one explicitly before any TLS client is created.
fn install_crypto_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Err(existing) = rustls::crypto::ring::default_provider().install_default() {
            log::warn!("rustls crypto provider was already installed: {existing:?}");
        }
    });
}

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    install_crypto_provider();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("failed to start tokio runtime")
});

/// The tokio runtime, for what needs to start its own tasks on it (Cassis order flows).
pub(crate) fn runtime() -> tokio::runtime::Handle {
    RUNTIME.handle().clone()
}

/// Runs `future` on the tokio runtime and awaits the result from any executor.
pub(crate) async fn on_runtime<T: Send + 'static>(
    future: impl Future<Output = T> + Send + 'static,
) -> T {
    RUNTIME.spawn(future).await.expect("backend task panicked")
}

/// Turns an SDK error into something a user can act on. The raw error is logged.
fn describe(error: impl std::fmt::Display) -> String {
    let raw = error.to_string();
    log::warn!("{raw}");
    friendly_error(&raw)
}

pub fn friendly_error(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let message = if lower.contains("insufficient") || lower.contains("cannot afford") {
        "Not enough funds for this payment."
    } else if lower.contains("sub-dust") || lower.contains("dust") {
        "The amount, or the change left over, is below the operator's dust limit."
    } else if lower.contains("duplicated input") || lower.contains("already registered") {
        "These coins are already queued for a batch. Try again in a minute."
    } else if lower.contains("timed out") || lower.contains("deadline") || lower.contains("timeout")
    {
        "The server took too long to respond. Try again."
    } else if lower.contains("transport error")
        || lower.contains("error trying to connect")
        || lower.contains("connection refused")
        || lower.contains("dns error")
        || lower.contains("tcp connect")
        || lower.contains("error sending request")
    {
        "Can't reach the server. Check your internet connection and server settings."
    } else if lower.contains("min-relay-fee") || lower.contains("insufficient fee") {
        "The network rejected the transaction fee. Try again later."
    } else {
        return raw.to_string();
    };
    message.to_string()
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

pub(crate) type ArkClient = ark_client::Client<Esplora, SingleKeyWallet, InMemorySwapStorage>;

/// Tags the derivation of the key Cassis HTLCs are claimed and refunded with.
const HTLC_KEY_TAG: &[u8] = b"caskade/cassis-htlc";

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
    onchain: Arc<SingleKeyWallet>,
    xpriv: Xpriv,
    network: bitcoin::Network,
    vtxos: std::sync::Mutex<VtxoStore>,
    /// Syncs run one at a time, so an older result never overwrites a newer one.
    vtxo_sync: tokio::sync::Mutex<()>,
    /// The last look at the boarding addresses. It takes a request per address, so it runs apart
    /// from the snapshot, which shows no boarding outputs until the first one finishes.
    boarding: std::sync::Mutex<Option<BoardingScan>>,
    boarding_scan: tokio::sync::Mutex<()>,
}

/// What the boarding addresses hold, from the explorer.
#[derive(Clone, Default)]
struct BoardingScan {
    outputs: Vec<BoardingOutput>,
    /// Every deposit to a boarding address, spent or not.
    deposits: Vec<history::Transaction>,
    /// Commitment transactions that spent a boarding output: the VTXOs they made are deposits,
    /// not payments.
    commitments: Vec<Txid>,
}

impl PartialEq for Backend {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Where the Ark keys come from: BIP86's receive chain, `m/86'/coin'/0'/0/*`, as in Arkade's own
/// wallet, so its phrases restore here. Its first key is also the on-chain wallet's.
fn key_path(network: bitcoin::Network) -> DerivationPath {
    let coin = if network == bitcoin::Network::Bitcoin {
        0
    } else {
        1
    };
    DerivationPath::from_str(&format!("m/86'/{coin}'/0'/0")).expect("valid derivation path")
}

pub async fn connect(config: ConnectionConfig, mnemonic: Mnemonic) -> Result<Backend, String> {
    on_runtime(async move {
        let network = config.network.bitcoin();
        let xpriv = Xpriv::new_master(network, &mnemonic.to_seed("")).map_err(describe)?;

        // The contract and VTXO stores sit next to the wallet's other files, under a directory
        // named after a hash of the phrase so another wallet never opens them. The keys' path is in
        // it too: the ones from before BIP86 keep their own stores, and this one restores afresh.
        let tag =
            bitcoin::hashes::sha256::Hash::hash(format!("caskade/ark/bip86/{mnemonic}").as_bytes());
        let tag = tag.to_string();
        let dir = storage::data_dir().join("ark").join(&tag[..16]);
        let contracts = SqliteContractStore::new(dir.join("contracts.sqlite")).map_err(describe)?;
        let vtxos = VtxoStore::open(&dir.join("vtxos.sqlite")).map_err(describe)?;
        let restored = format!("ark/{}/contracts.restored", &tag[..16]);
        let stored = contracts.list();
        // The key provider's next index is memory-only: start past every index the store knows,
        // so a restart does not derive keys that already have contracts.
        let start_index = stored
            .as_ref()
            .ok()
            .and_then(|list| list.iter().filter_map(|contract| contract.key_index).max())
            .map_or(0, |index| index.saturating_add(1));
        // Restore runs once per wallet; the marker says it finished.
        let restore = storage::read(&restored).is_none();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("contracts.sqlite");
            if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            {
                log::warn!("could not restrict {}: {e}", path.display());
            }
        }

        let esplora = Arc::new(Esplora::new(&config.esplora)?);
        let onchain = Arc::new(SingleKeyWallet::new(xpriv, network, esplora.clone()));
        let client_config = OfflineClientConfig {
            ark_server_url: config.ark_server,
            ..Default::default()
        };

        let key_provider = Bip32KeyProvider::new_with_index(xpriv, key_path(network), start_index);
        let client = OfflineClient::with_discoverable_key_provider(
            client_config,
            Arc::new(key_provider),
            esplora.clone(),
            onchain.clone(),
            Arc::new(InMemorySwapStorage::new()),
        )
        .with_contract_store(Box::new(contracts))
        .connect()
        .await
        .map_err(describe)?;

        if restore {
            match client.restore_contracts(20).await {
                Ok(_) => {
                    if let Err(e) = storage::write_private(&restored, "1") {
                        log::warn!("could not mark the contract restore done: {e}");
                    }
                }
                Err(e) => log::warn!("could not restore contracts: {e}"),
            }
        }

        let inner = Inner {
            client,
            esplora,
            onchain,
            xpriv,
            network,
            vtxos: std::sync::Mutex::new(vtxos),
            vtxo_sync: tokio::sync::Mutex::new(()),
            boarding: std::sync::Mutex::new(None),
            boarding_scan: tokio::sync::Mutex::new(()),
        };
        // Finish Arkade transactions that were interrupted, e.g. by the app being killed mid-send.
        inner.continue_pending_offchain_txs().await;

        Ok(Backend(Arc::new(inner)))
    })
    .await
}

/// A relative timelock, either in seconds or in blocks.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Delay {
    Seconds(u64),
    Blocks(u64),
}

impl Delay {
    fn from_sequence(sequence: Sequence) -> Option<Self> {
        match sequence.to_relative_lock_time()? {
            relative::LockTime::Time(t) => Some(Delay::Seconds(t.value() as u64 * 512)),
            relative::LockTime::Blocks(h) => Some(Delay::Blocks(h.value() as u64)),
        }
    }

    /// When an output confirmed at `blocktime` with `confirmations` gets past this delay.
    /// Block based delays are approximated with ten minute blocks.
    fn deadline(self, blocktime: i64, confirmations: u64) -> i64 {
        match self {
            Delay::Seconds(secs) => blocktime + secs as i64,
            Delay::Blocks(blocks) => now() + blocks.saturating_sub(confirmations) as i64 * 600,
        }
    }

    fn passed(self, blocktime: i64, confirmations: u64) -> bool {
        match self {
            Delay::Seconds(secs) => now() > blocktime + secs as i64,
            Delay::Blocks(blocks) => confirmations >= blocks,
        }
    }
}

impl std::fmt::Display for Delay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Delay::Blocks(blocks) => write!(f, "{blocks} blocks"),
            Delay::Seconds(secs) => f.write_str(&crate::format::format_duration(*secs as i64)),
        }
    }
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
    pub created_at: i64,
    pub expires_at: i64,
    pub status: VtxoStatus,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BoardingStatus {
    /// Waiting for an onchain confirmation.
    Unconfirmed,
    /// Confirmed and can join a batch until its deadline.
    Settleable,
    /// The exit path is open: the server will not cosign anymore, it can only be claimed onchain.
    Expired,
}

#[derive(Clone, PartialEq)]
pub struct BoardingOutput {
    pub outpoint: String,
    pub address: String,
    pub amount_sat: u64,
    pub confirmations: u64,
    pub status: BoardingStatus,
    /// When the exit path opens. Settle before this, or claim onchain after.
    pub deadline: Option<i64>,
}

/// A VTXO that was published onchain through a unilateral exit.
#[derive(Clone, PartialEq)]
pub struct ExitOutput {
    pub outpoint: String,
    pub amount_sat: u64,
    /// `None` while the VTXO transaction is unconfirmed.
    pub claimable_at: Option<i64>,
    pub claimable: bool,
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

impl TxKind {
    /// Whether the transaction id refers to an onchain transaction.
    pub fn onchain(self) -> bool {
        self != TxKind::Ark
    }
}

#[derive(Clone, PartialEq)]
pub struct HistoryEntry {
    pub txid: String,
    pub kind: TxKind,
    pub amount_sat: i64,
    /// Unix seconds, `None` while an onchain transaction is unconfirmed.
    pub time: Option<i64>,
    pub pending: bool,
    /// The Cassis payment this transaction made, see [`crate::cassis::Cassis::annotate`].
    pub cassis: Option<crate::cassis::CassisInfo>,
}

#[derive(Clone, PartialEq)]
pub struct Server {
    pub version: String,
    pub dust_sat: u64,
    pub session_duration_secs: u64,
    pub vtxo_min_sat: Option<u64>,
    pub utxo_min_sat: Option<u64>,
    pub boarding_exit_delay: Option<Delay>,
    pub unilateral_exit_delay: Option<Delay>,
}

#[derive(Clone, PartialEq)]
pub struct Snapshot {
    pub pre_confirmed_sat: u64,
    pub confirmed_sat: u64,
    pub recoverable_sat: u64,
    /// Boarding deposits that can still join a batch, confirmed or not.
    pub boarding_sat: u64,
    /// Expired boarding outputs and exited VTXOs that can be claimed onchain.
    pub claimable_sat: u64,
    /// Balance of the plain onchain wallet.
    pub onchain_sat: u64,
    pub vtxos: Vec<Vtxo>,
    pub boarding: Vec<BoardingOutput>,
    pub exits: Vec<ExitOutput>,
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

    /// What an offchain payment can spend right away.
    pub fn spendable_sat(&self) -> u64 {
        self.pre_confirmed_sat + self.confirmed_sat
    }

    /// What a collaborative exit can use: VTXOs plus confirmed boarding outputs.
    pub fn batch_inputs_sat(&self) -> u64 {
        self.offchain_sat()
            + self
                .boarding
                .iter()
                .filter(|b| b.status == BoardingStatus::Settleable)
                .map(|b| b.amount_sat)
                .sum::<u64>()
    }

    pub fn soonest_expiry(&self) -> Option<i64> {
        self.vtxos
            .iter()
            .filter(|v| v.status != VtxoStatus::Recoverable)
            .map(|v| v.expires_at)
            .min()
    }
}

/// The offchain balance, counted as `ark_client::Client::offchain_balance` does but from the
/// stored VTXOs.
struct Balance {
    pre_confirmed_sat: u64,
    confirmed_sat: u64,
    /// Recoverable VTXOs, and spendable ones under a server key that requires recovery.
    recoverable_sat: u64,
}

impl Balance {
    fn of(list: &AnnotatedVtxoList, info: &server::Info) -> Self {
        let now = now();
        let spendable: HashSet<OutPoint> = list
            .spendable_offchain_at(info, now)
            .map(|entry| entry.vtxo().outpoint)
            .collect();
        let sum = |entries: &mut dyn Iterator<Item = &ark_client::AnnotatedVtxo>| -> u64 {
            entries.map(|entry| entry.vtxo().amount.to_sat()).sum()
        };
        Balance {
            pre_confirmed_sat: sum(&mut list
                .pre_confirmed()
                .filter(|e| spendable.contains(&e.vtxo().outpoint))),
            confirmed_sat: sum(&mut list
                .confirmed()
                .filter(|e| spendable.contains(&e.vtxo().outpoint))),
            recoverable_sat: sum(&mut list.recoverable())
                + sum(&mut list.pending_recovery_due_to_signer_at(info, now)),
        }
    }
}

/// Progress of one branch of a unilateral exit, from the commitment output down to a VTXO.
#[derive(Clone, PartialEq)]
pub struct ExitBranch {
    pub total: usize,
    pub confirmed: usize,
    /// The next transaction is in the mempool, waiting for a confirmation.
    pub in_mempool: bool,
}

#[derive(Clone, PartialEq)]
pub struct ExitPlan {
    pub branches: Vec<ExitBranch>,
    /// Rough fee for the transactions still to broadcast, paid by the onchain wallet.
    pub fee_estimate_sat: u64,
}

impl ExitPlan {
    pub fn remaining(&self) -> usize {
        self.branches.iter().map(|b| b.total - b.confirmed).sum()
    }

    pub fn started(&self) -> bool {
        self.branches
            .iter()
            .any(|b| b.confirmed > 0 || b.in_mempool)
    }
}

#[derive(Clone, PartialEq)]
pub struct ClaimEstimate {
    pub total_sat: u64,
    pub fee_sat: u64,
    pub inputs: usize,
}

impl ClaimEstimate {
    pub fn receive_sat(&self) -> u64 {
        self.total_sat.saturating_sub(self.fee_sat)
    }
}

/// An output the wallet can spend through its exit path, with the key that signs it.
struct ExitInput {
    outpoint: OutPoint,
    txout: TxOut,
    sequence: Sequence,
    script: ScriptBuf,
    control_block: ControlBlock,
    keypair: Keypair,
}

/// Approximate vsize of a script path input spending a `csv sig` leaf.
const EXIT_INPUT_VBYTES: u64 = 100;
/// Approximate vsize of the transaction header and one taproot output.
const EXIT_TX_BASE_VBYTES: u64 = 60;
/// Approximate vsize of the child that pays for a zero fee exit transaction.
const ANCHOR_CHILD_VBYTES: u64 = 160;
/// The smallest output that relays for any address type.
const ONCHAIN_DUST_SAT: u64 = 546;

impl Backend {
    fn inner(&self) -> Arc<Inner> {
        self.0.clone()
    }

    /// The SDK client. Only for code already running on the runtime.
    /// See [`Inner::record_sent`], for payments made with [`Self::client`] directly.
    pub(crate) fn record_sent(&self, txid: Txid) {
        self.0.record_sent(txid);
    }

    pub(crate) fn client(&self) -> &ArkClient {
        &self.0.client
    }

    /// Timestamp of the chain tip: what the server holds timestamp locktimes against.
    pub(crate) async fn tip_time(&self) -> Result<u64, String> {
        self.0.esplora.tip_time().await
    }

    /// The key Cassis HTLCs are locked to when paying this wallet, and refunded with when it
    /// pays. It derives from the recovery phrase, so the phrase also recovers stuck HTLCs.
    pub(crate) fn htlc_keypair(&self) -> Keypair {
        let mut tagged = HTLC_KEY_TAG.to_vec();
        tagged.extend_from_slice(&self.0.xpriv.private_key.secret_bytes());
        tagged.extend_from_slice(self.0.xpriv.chain_code.as_bytes());
        let digest = bitcoin::hashes::sha256::Hash::hash(&tagged);
        let secret = bitcoin::secp256k1::SecretKey::from_slice(digest.as_byte_array())
            .expect("a hash is a valid key, but for a chance of 2^-128");
        Keypair::from_secret_key(&Secp256k1::new(), &secret)
    }

    /// Looks at the boarding addresses for deposits. It is slow, a request per address, so it
    /// runs apart from [`Self::snapshot`], which uses the last result. Returns whether it ran:
    /// false when another scan was in progress.
    pub async fn scan_boarding(&self) -> Result<bool, String> {
        let inner = self.inner();
        on_runtime(async move { inner.scan_boarding().await }).await
    }

    /// Fetches everything the UI shows.
    pub async fn snapshot(&self) -> Result<Snapshot, String> {
        let inner = self.inner();
        on_runtime(async move {
            let client = &inner.client;

            // The onchain wallet is separate and best effort, the Ark data is what matters.
            let onchain = async {
                match inner.onchain.sync().await {
                    Ok(()) => inner
                        .onchain
                        .balance()
                        .map(|b| (b.confirmed + b.trusted_pending + b.untrusted_pending).to_sat())
                        .unwrap_or_default(),
                    Err(e) => {
                        log::warn!("onchain sync failed: {e}");
                        0
                    }
                }
            };

            let info = client.server_info().await.map_err(describe)?;
            let boarding_delay = Delay::from_sequence(info.boarding_exit_delay);

            let (onchain_sat, vtxo_list) = tokio::join!(onchain, inner.vtxos(&info));
            let vtxo_list = vtxo_list?;
            let scan = inner
                .boarding
                .lock()
                .expect("boarding scan lock poisoned")
                .clone()
                .unwrap_or_default();
            let boarding = scan.outputs.clone();
            let balance = Balance::of(&vtxo_list, &info);

            let mut vtxos = Vec::new();
            for (list, status) in [
                (
                    vtxo_list.pre_confirmed().collect::<Vec<_>>(),
                    VtxoStatus::PreConfirmed,
                ),
                (vtxo_list.confirmed().collect(), VtxoStatus::Confirmed),
                (vtxo_list.recoverable().collect(), VtxoStatus::Recoverable),
            ] {
                vtxos.extend(list.into_iter().map(|entry| Vtxo {
                    outpoint: entry.vtxo().outpoint.to_string(),
                    amount_sat: entry.vtxo().amount.to_sat(),
                    created_at: entry.vtxo().created_at,
                    expires_at: entry.vtxo().expires_at,
                    status,
                }));
            }
            vtxos.sort_by(|a, b| {
                a.expires_at
                    .cmp(&b.expires_at)
                    .then(b.amount_sat.cmp(&a.amount_sat))
            });

            let exits = inner.exit_outputs(&vtxo_list).await;

            let history = inner
                .history(&vtxo_list, &scan)
                .await?
                .into_iter()
                .map(history_entry)
                .collect::<Vec<_>>();

            let (ark_address, _) = client.get_offchain_address().await.map_err(describe)?;
            let boarding_address = client.get_boarding_address().await.map_err(describe)?;
            let onchain_address = client.get_onchain_address().map_err(describe)?;

            let boarding_sat = boarding
                .iter()
                .filter(|b| b.status != BoardingStatus::Expired)
                .map(|b| b.amount_sat)
                .sum();
            let claimable_sat = boarding
                .iter()
                .filter(|b| b.status == BoardingStatus::Expired)
                .map(|b| b.amount_sat)
                .chain(exits.iter().filter(|e| e.claimable).map(|e| e.amount_sat))
                .sum();

            Ok(Snapshot {
                pre_confirmed_sat: balance.pre_confirmed_sat,
                confirmed_sat: balance.confirmed_sat,
                recoverable_sat: balance.recoverable_sat,
                boarding_sat,
                claimable_sat,
                onchain_sat,
                vtxos,
                boarding,
                exits,
                history,
                ark_address: ark_address.encode(),
                boarding_address: boarding_address.to_string(),
                onchain_address: onchain_address.to_string(),
                server: Server {
                    version: info.version,
                    dust_sat: info.dust.to_sat(),
                    session_duration_secs: info.session_duration,
                    vtxo_min_sat: info.vtxo_min_amount.map(|a| a.to_sat()),
                    utxo_min_sat: info.utxo_min_amount.map(|a| a.to_sat()),
                    boarding_exit_delay: boarding_delay,
                    unilateral_exit_delay: Delay::from_sequence(info.unilateral_exit_delay),
                },
            })
        })
        .await
    }

    /// Sends `amount_sat` to an Ark address, returns the Ark transaction id.
    pub async fn send(&self, address: ArkAddress, amount_sat: u64) -> Result<String, String> {
        let inner = self.inner();
        on_runtime(async move {
            let receiver = SendReceiver::bitcoin(address, Amount::from_sat(amount_sat));
            inner
                .client
                .send(vec![receiver])
                .await
                .inspect(|txid| inner.record_sent(*txid))
                .map(|txid| txid.to_string())
                .map_err(describe)
        })
        .await
    }

    /// Fee for a collaborative exit of `amount_sat` to `address`.
    pub async fn estimate_offboard_fee(
        &self,
        address: Address,
        amount_sat: u64,
    ) -> Result<u64, String> {
        let inner = self.inner();
        on_runtime(async move {
            let mut rng = StdRng::from_entropy();
            inner
                .client
                .estimate_onchain_fees(&mut rng, address, Amount::from_sat(amount_sat))
                .await
                .map(|fee| fee.to_sat().max(0) as u64)
                .map_err(describe)
        })
        .await
    }

    /// Sends `amount_sat` to an onchain address in the next batch. The fee is taken from the
    /// change, which stays in Ark. Returns the commitment transaction id.
    pub async fn offboard(&self, address: Address, amount_sat: u64) -> Result<String, String> {
        let inner = self.inner();
        on_runtime(async move {
            let mut rng = StdRng::from_entropy();
            inner
                .client
                .collaborative_redeem(&mut rng, address, Amount::from_sat(amount_sat))
                .await
                .map(|txid| txid.to_string())
                .map_err(describe)
        })
        .await
    }

    /// Fee to renew every VTXO and settle every boarding output in the next batch.
    pub async fn estimate_batch_fee(&self) -> Result<u64, String> {
        let inner = self.inner();
        on_runtime(async move {
            let mut rng = StdRng::from_entropy();
            let (address, _) = inner
                .client
                .get_offchain_address()
                .await
                .map_err(describe)?;
            inner
                .client
                .estimate_batch_fees(&mut rng, address)
                .await
                .map(|fee| fee.to_sat().max(0) as u64)
                .map_err(describe)
        })
        .await
    }

    /// Joins the next batch with every VTXO and boarding output, refreshing all expiries.
    pub async fn settle_all(&self) -> Result<Option<String>, String> {
        let inner = self.inner();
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

    /// Settles the given VTXOs and boarding outputs in the next batch.
    pub async fn settle_outputs(
        &self,
        vtxos: Vec<String>,
        boarding: Vec<String>,
    ) -> Result<Option<String>, String> {
        let inner = self.inner();
        on_runtime(async move {
            let parse = |list: &[String]| {
                list.iter()
                    .map(|o| OutPoint::from_str(o).map_err(describe))
                    .collect::<Result<Vec<_>, _>>()
            };
            let (vtxos, boarding) = (parse(&vtxos)?, parse(&boarding)?);
            let mut rng = StdRng::from_entropy();
            inner
                .client
                .settle_vtxos(&mut rng, &vtxos, &boarding)
                .await
                .map(|txid| txid.map(|t| t.to_string()))
                .map_err(describe)
        })
        .await
    }

    /// Where the unilateral exit of every spendable VTXO stands.
    pub async fn exit_plan(&self) -> Result<ExitPlan, String> {
        let inner = self.inner();
        on_runtime(async move {
            let trees = inner
                .client
                .build_unilateral_exit_trees()
                .await
                .map_err(describe)?;
            let fee_rate = inner.esplora.get_fee_rate().await.unwrap_or(1.0).max(1.0);

            let mut branches = Vec::new();
            let mut pending_vbytes = 0;
            for branch in &trees {
                let mut state = ExitBranch {
                    total: branch.len(),
                    confirmed: 0,
                    in_mempool: false,
                };
                for tx in branch {
                    match inner.esplora.tx_state(&tx.compute_txid()).await? {
                        TxState::Confirmed => state.confirmed += 1,
                        TxState::Mempool => {
                            state.in_mempool = true;
                            break;
                        }
                        TxState::Missing => break,
                    }
                }
                for tx in &branch[state.confirmed + state.in_mempool as usize..] {
                    pending_vbytes += tx.vsize() as u64 + ANCHOR_CHILD_VBYTES;
                }
                branches.push(state);
            }

            Ok(ExitPlan {
                branches,
                fee_estimate_sat: (pending_vbytes as f64 * fee_rate).ceil() as u64,
            })
        })
        .await
    }

    /// Broadcasts the next transaction of every exit branch whose parent is confirmed. Each
    /// transaction is paid for by a child spending its anchor and funded by the onchain wallet.
    ///
    /// Returns how many transactions were broadcast.
    pub async fn continue_exit(&self) -> Result<usize, String> {
        let inner = self.inner();
        on_runtime(async move {
            if let Err(e) = inner.onchain.sync().await {
                log::warn!("onchain sync failed: {e}");
            }
            let trees = inner
                .client
                .build_unilateral_exit_trees()
                .await
                .map_err(describe)?;

            let mut broadcast = 0;
            for branch in &trees {
                let mut next = None;
                for (i, tx) in branch.iter().enumerate() {
                    match inner.esplora.tx_state(&tx.compute_txid()).await? {
                        TxState::Confirmed => continue,
                        // Only one unconfirmed transaction per branch: its child must wait.
                        TxState::Mempool => break,
                        TxState::Missing => {
                            next = Some(i);
                            break;
                        }
                    }
                }
                if let Some(i) = next {
                    inner
                        .client
                        .broadcast_next_unilateral_exit_node(&branch[i..])
                        .await
                        .map_err(describe)?;
                    broadcast += 1;
                }
            }
            Ok(broadcast)
        })
        .await
    }

    /// What claiming every expired boarding output and exited VTXO onchain would yield.
    pub async fn estimate_claim(&self) -> Result<ClaimEstimate, String> {
        let inner = self.inner();
        on_runtime(async move {
            let inputs = inner.claimable_inputs().await?;
            let fee_rate = inner.esplora.get_fee_rate().await.unwrap_or(1.0).max(1.0);
            Ok(ClaimEstimate {
                total_sat: inputs.iter().map(|i| i.txout.value.to_sat()).sum(),
                fee_sat: claim_fee(inputs.len(), fee_rate),
                inputs: inputs.len(),
            })
        })
        .await
    }

    /// Spends every expired boarding output and exited VTXO to `address` through their exit
    /// paths. Returns the onchain transaction id.
    pub async fn claim(&self, address: Address) -> Result<String, String> {
        let inner = self.inner();
        on_runtime(async move {
            let inputs = inner.claimable_inputs().await?;
            if inputs.is_empty() {
                return Err("Nothing can be claimed yet.".to_string());
            }
            let fee_rate = inner.esplora.get_fee_rate().await.unwrap_or(1.0).max(1.0);
            let tx = build_claim_tx(&inputs, address, claim_fee(inputs.len(), fee_rate))?;
            let txid = tx.compute_txid();
            inner.esplora.broadcast(&tx).await.map_err(describe)?;
            Ok(txid.to_string())
        })
        .await
    }

    /// Sends the whole onchain wallet balance to the boarding address, so it joins Ark.
    pub async fn move_onchain_to_ark(&self) -> Result<String, String> {
        let inner = self.inner();
        on_runtime(async move {
            let wallet = &inner.onchain;
            wallet.sync().await.map_err(describe)?;
            let destination = inner
                .client
                .get_boarding_address()
                .await
                .map_err(describe)?;
            let rate = inner.esplora.get_fee_rate().await.unwrap_or(1.0).max(1.0);
            let fee_rate =
                FeeRate::from_sat_per_vb((rate.ceil() as u64).max(1)).ok_or("Invalid fee rate")?;
            let tx = wallet.sweep(&destination, fee_rate)?;
            let txid = tx.compute_txid();
            inner.esplora.broadcast(&tx).await.map_err(describe)?;
            Ok(txid.to_string())
        })
        .await
    }

    /// Calls `on_change` whenever the server reports activity on one of the wallet's scripts.
    /// The watch stops when the returned guard is dropped.
    pub fn watch(&self, on_change: tokio::sync::mpsc::UnboundedSender<()>) -> WatchGuard {
        let inner = self.inner();
        let handle = RUNTIME.spawn(async move {
            let mut backoff = Duration::from_secs(1);
            let mut reconnecting = false;
            loop {
                let started = tokio::time::Instant::now();
                let result = inner.watch_once(&on_change, reconnecting).await;
                reconnecting = true;
                // Only a connection that held up earns a quick retry, not one that keeps dropping.
                if started.elapsed() > Duration::from_secs(60) {
                    backoff = Duration::from_secs(1);
                }
                if let Err(e) = result {
                    log::warn!("subscription ended: {e}");
                }
                if on_change.is_closed() {
                    return;
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        });
        WatchGuard(handle)
    }
}

pub struct WatchGuard(tokio::task::JoinHandle<()>);

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Inner {
    /// Finishes Arkade transactions whose submission was interrupted. Best effort.
    async fn continue_pending_offchain_txs(&self) {
        match self.client.continue_pending_offchain_txs().await {
            Ok(txids) if !txids.is_empty() => log::info!("finished pending Ark txs: {txids:?}"),
            Ok(_) => {}
            Err(e) => log::warn!("could not continue pending Ark txs: {e}"),
        }
    }

    /// Every VTXO the wallet ever held, spent ones included: the stored ones, brought up to date
    /// with the indexer first. Covers the scripts `ark_client::Client::list_vtxos` does.
    async fn vtxos(&self, info: &server::Info) -> Result<AnnotatedVtxoList, String> {
        let delays = ark_core::candidate_exit_delays(info.unilateral_exit_delay, info.network)
            .map_err(describe)?;
        let secp = Secp256k1::new();
        let mut manager =
            ContractManager::in_memory_with_builtins(self.network).map_err(describe)?;
        let mut addresses = Vec::new();
        for contract in self.client.list_contracts().await.map_err(describe)? {
            let stored = &contract.contract;
            if stored.state != ContractState::Active {
                continue;
            }
            let address = if stored.contract_type == ContractType::default_vtxo()
                || stored.contract_type == ContractType::delegate_vtxo()
            {
                contract
                    .address
                    .as_deref()
                    .and_then(|a| ArkAddress::decode(a).ok())
            } else if stored.contract_type == ContractType::boarding() {
                // A boarding script is also a VTXO script when its delay is an exit delay.
                serde_json::from_value::<BoardingContract>(stored.data.clone())
                    .ok()
                    .filter(|b| delays.contains(&b.exit_delay))
                    .and_then(|b| {
                        ark_core::Vtxo::new_default(
                            &secp,
                            b.server,
                            b.owner,
                            b.exit_delay,
                            info.network,
                        )
                        .ok()
                    })
                    .map(|vtxo| vtxo.to_ark_address())
            } else {
                None
            };
            let Some(address) = address else {
                continue;
            };
            match manager.insert_stored(contract.contract) {
                Ok(()) => addresses.push(address),
                Err(e) => log::warn!("skipping contract {address}: {e}"),
            }
        }

        self.sync_vtxos(&addresses).await?;

        let scripts = addresses
            .iter()
            .map(ArkAddress::to_p2tr_script_pubkey)
            .collect();
        let stored = self.vtxo_store().load(&scripts)?;
        let annotated = manager.annotate_vtxos(stored).map_err(describe)?;
        Ok(AnnotatedVtxoList::new(info.dust, annotated))
    }

    /// Remembers when this wallet sent `txid`, so a payment without change needs no lookup to
    /// show its time.
    fn record_sent(&self, txid: Txid) {
        let now = jiff::Timestamp::now().as_second();
        if let Err(e) = self.vtxo_store().save_tx_times(&[(txid, now)]) {
            log::warn!("could not record the time of {txid}: {e}");
        }
    }

    fn vtxo_store(&self) -> std::sync::MutexGuard<'_, VtxoStore> {
        self.vtxos.lock().expect("VTXO store lock poisoned")
    }

    /// Saves what changed on the indexer for `addresses` since the last sync. Addresses never
    /// synced before are fetched in full.
    async fn sync_vtxos(&self, addresses: &[ArkAddress]) -> Result<(), String> {
        let _guard = self.vtxo_sync.lock().await;
        let (cursor, synced) = {
            let store = self.vtxo_store();
            (store.cursor()?, store.synced_scripts()?)
        };
        let (known, new): (Vec<ArkAddress>, Vec<ArkAddress>) =
            addresses.iter().partition(|address| {
                cursor.is_some() && synced.contains(&address.to_p2tr_script_pubkey())
            });

        let started = jiff::Timestamp::now().as_millisecond();
        let mut fetched = Vec::new();
        if let (Some(cursor), false) = (cursor, known.is_empty()) {
            let after = cursor.saturating_sub(SYNC_OVERLAP_MS).max(0) as u64;
            let request = GetVtxosRequest::new_for_addresses(known.into_iter()).with_after(after);
            fetched.extend(self.fetch_vtxos(request).await?);
        }
        if !new.is_empty() {
            let request = GetVtxosRequest::new_for_addresses(new.into_iter());
            fetched.extend(self.fetch_vtxos(request).await?);
        }

        let scripts: Vec<ScriptBuf> = addresses
            .iter()
            .map(ArkAddress::to_p2tr_script_pubkey)
            .collect();
        self.vtxo_store()
            .save(&fetched, &scripts, started - SYNC_SAFETY_LAG_MS)
    }

    /// Every page of the indexer's answer to `request`.
    async fn fetch_vtxos(
        &self,
        request: GetVtxosRequest,
    ) -> Result<Vec<VirtualTxOutPoint>, String> {
        const PAGE_SIZE: i32 = 100;
        let mut vtxos = Vec::new();
        let mut index = 0;
        loop {
            let response = tokio::time::timeout(
                Duration::from_secs(30),
                self.client
                    .network_client()
                    .list_vtxos(request.clone().with_page(PAGE_SIZE, index)),
            )
            .await
            .map_err(|_| "Fetching VTXOs timed out".to_string())?
            .map_err(describe)?;
            vtxos.extend(response.vtxos);
            match response.page {
                Some(page) if page.current < page.total => {
                    // A page that does not advance would loop forever, or truncate the sync.
                    if page.next <= page.current {
                        return Err(format!(
                            "The server returned a VTXO page that does not advance ({} of {})",
                            page.current, page.total
                        ));
                    }
                    index = page.next;
                }
                _ => return Ok(vtxos),
            }
        }
    }

    /// Follows the operator's events for the wallet's scripts until the stream fails. On a
    /// `reconnecting` call, it first finishes the Arkade transactions the outage may have
    /// interrupted.
    async fn watch_once(
        &self,
        on_change: &tokio::sync::mpsc::UnboundedSender<()>,
        reconnecting: bool,
    ) -> Result<(), String> {
        let addresses = |list: Vec<(ArkAddress, ark_core::Vtxo)>| {
            list.into_iter().map(|(a, _)| a).collect::<Vec<_>>()
        };
        let mut known = addresses(
            self.client
                .get_offchain_addresses()
                .await
                .map_err(describe)?,
        );
        let id = self
            .client
            .subscribe_to_scripts(known.clone(), None)
            .await
            .map_err(describe)?;
        let mut stream = self
            .client
            .get_subscription(id.clone(), None)
            .await
            .map_err(describe)?;
        if reconnecting {
            self.continue_pending_offchain_txs().await;
            // Whatever happened while disconnected has to show.
            if on_change.send(()).is_err() {
                return Ok(());
            }
        }
        let mut rescan = tokio::time::interval(Duration::from_secs(60));

        loop {
            tokio::select! {
                event = stream.next() => match event {
                    Some(Ok(SubscriptionResponse::Event(_))) => {
                        if on_change.send(()).is_err() {
                            return Ok(());
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(e.to_string()),
                    None => return Err("stream closed".to_string()),
                },
                _ = rescan.tick() => {
                    // New change and receive addresses appear as the wallet is used.
                    let current = addresses(
                        self.client.get_offchain_addresses().await.map_err(describe)?,
                    );
                    let added: Vec<_> = current
                        .iter()
                        .filter(|a| !known.contains(a))
                        .cloned()
                        .collect();
                    if !added.is_empty() {
                        self.client
                            .subscribe_to_scripts(added, Some(id.clone()))
                            .await
                            .map_err(describe)?;
                        known = current;
                    }
                    if on_change.is_closed() {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Looks at every known boarding address, one after another, and keeps what it finds for
    /// the next snapshots. Returns false when another scan was already running.
    async fn scan_boarding(&self) -> Result<bool, String> {
        let Ok(_guard) = self.boarding_scan.try_lock() else {
            return Ok(false);
        };
        let info = self.client.server_info().await.map_err(describe)?;
        let delay = Delay::from_sequence(info.boarding_exit_delay);
        let height = self.esplora.client.get_height().await.map_err(describe)?;

        let mut scan = BoardingScan::default();
        let mut seen = HashSet::new();
        for address in self
            .client
            .get_boarding_addresses()
            .await
            .map_err(describe)?
        {
            let outputs = self
                .esplora
                .outputs_at(&address, height)
                .await
                .map_err(describe)?;
            for (utxo, spent_by) in outputs {
                if !seen.insert(utxo.outpoint) {
                    continue;
                }
                scan.deposits.push(history::Transaction::Boarding {
                    txid: utxo.outpoint.txid,
                    amount: utxo.amount,
                    confirmed_at: utxo.confirmation_blocktime.map(|t| t as i64),
                });
                if let Some(txid) = spent_by {
                    scan.commitments.push(txid);
                    continue;
                }
                let (status, deadline) = match (utxo.confirmation_blocktime, delay) {
                    (None, _) => (BoardingStatus::Unconfirmed, None),
                    (Some(time), Some(delay)) => {
                        let time = time as i64;
                        let status = if delay.passed(time, utxo.confirmations) {
                            BoardingStatus::Expired
                        } else {
                            BoardingStatus::Settleable
                        };
                        (status, Some(delay.deadline(time, utxo.confirmations)))
                    }
                    (Some(_), None) => (BoardingStatus::Settleable, None),
                };
                scan.outputs.push(BoardingOutput {
                    outpoint: utxo.outpoint.to_string(),
                    address: address.to_string(),
                    amount_sat: utxo.amount.to_sat(),
                    confirmations: utxo.confirmations,
                    status,
                    deadline,
                });
            }
        }
        scan.outputs
            .sort_by_key(|b| std::cmp::Reverse(b.amount_sat));
        *self.boarding.lock().expect("boarding scan lock poisoned") = Some(scan);
        Ok(true)
    }

    /// The wallet's history, from the stored VTXOs and the last boarding scan. This follows
    /// `ark_client::Client::transaction_history`, which fetches every VTXO again instead.
    ///
    /// The VTXOs date every transaction but two kinds: a payment that left no change, and an
    /// offboard's confirmation. Their times are stored, recorded when this wallet sends or else
    /// looked up once. If a lookup fails, a payment is dated just after its newest input, as the
    /// TypeScript SDK does, and an offboard shows as unconfirmed.
    async fn history(
        &self,
        list: &AnnotatedVtxoList,
        scan: &BoardingScan,
    ) -> Result<Vec<history::Transaction>, String> {
        let spent: Vec<VirtualTxOutPoint> = list.spent().map(|e| e.vtxo().clone()).collect();
        let unspent: Vec<VirtualTxOutPoint> =
            list.all_unspent().map(|e| e.vtxo().clone()).collect();
        let incoming = history::generate_incoming_vtxo_transaction_history(
            &spent,
            &unspent,
            &scan.commitments,
        )
        .map_err(describe)?;

        let mut times = self.vtxo_store().tx_times()?;
        let mut outgoing = Vec::new();
        let mut payments = Vec::new();
        let mut offboards = Vec::new();
        for tx in history::generate_outgoing_vtxo_transaction_history(&spent, &unspent)
            .map_err(describe)?
        {
            match tx {
                history::OutgoingTransaction::Complete(tx) => outgoing.push(tx),
                history::OutgoingTransaction::Incomplete(tx) => payments.push(tx),
                history::OutgoingTransaction::IncompleteOffboard(tx) => offboards.push(tx),
            }
        }

        // The payee's VTXO carries the payment's time.
        let unknown: Vec<OutPoint> = payments
            .iter()
            .map(|t| t.first_outpoint())
            .filter(|o| !times.contains_key(&o.txid))
            .collect();
        let mut found = Vec::new();
        if !unknown.is_empty() {
            match self
                .fetch_vtxos(GetVtxosRequest::new_for_outpoints(&unknown))
                .await
            {
                Ok(vtxos) => found.extend(
                    vtxos
                        .into_iter()
                        .filter(|v| unknown.contains(&v.outpoint))
                        .map(|v| (v.outpoint.txid, v.created_at)),
                ),
                Err(e) => log::warn!("could not date {} payments: {e}", unknown.len()),
            }
        }
        // Offboards are dated by their commitment's confirmation, saved once it has one.
        let unknown: Vec<Txid> = offboards
            .iter()
            .map(|t| t.commitment_txid())
            .filter(|txid| !times.contains_key(txid))
            .collect();
        let statuses = futures::future::join_all(
            unknown
                .iter()
                .map(|txid| async move { self.esplora.get_tx_status(txid).await }),
        )
        .await;
        for (txid, status) in unknown.into_iter().zip(statuses) {
            match status {
                Ok(TxStatus {
                    confirmed_at: Some(time),
                }) => found.push((txid, time)),
                Ok(_) => {}
                Err(e) => log::warn!("could not check offboard {txid}: {e}"),
            }
        }
        if !found.is_empty() {
            self.vtxo_store().save_tx_times(&found)?;
            times.extend(found);
        }

        for tx in payments {
            let outpoint = tx.first_outpoint();
            let created_at = match times.get(&outpoint.txid) {
                Some(time) => *time,
                None => {
                    spent
                        .iter()
                        .filter(|v| v.ark_txid == Some(outpoint.txid))
                        .map(|v| v.created_at)
                        .max()
                        .unwrap_or_default()
                        + 1
                }
            };
            // An Ark transaction's outputs are pre-confirmed: only the time is needed.
            let payee = VirtualTxOutPoint {
                outpoint,
                created_at,
                expires_at: 0,
                amount: Amount::ZERO,
                script: ScriptBuf::new(),
                is_preconfirmed: true,
                is_swept: false,
                is_unrolled: false,
                is_spent: false,
                spent_by: None,
                commitment_txids: Vec::new(),
                settled_by: None,
                ark_txid: None,
                assets: Vec::new(),
                depth: 0,
            };
            outgoing.push(tx.finish(&payee).map_err(describe)?);
        }
        for tx in offboards {
            let confirmed_at = times.get(&tx.commitment_txid()).copied();
            outgoing.push(tx.finish(confirmed_at));
        }

        let mut txs = [scan.deposits.clone(), incoming, outgoing].concat();
        history::sort_transactions_by_created_at(&mut txs);
        Ok(txs)
    }

    /// VTXOs that were unrolled onchain and are not claimed yet.
    async fn exit_outputs(&self, list: &ark_client::AnnotatedVtxoList) -> Vec<ExitOutput> {
        let mut exits = Vec::new();
        for entry in list
            .all()
            .filter(|e| e.vtxo().is_unrolled && !e.vtxo().is_spent)
        {
            let vtxo = entry.vtxo();
            let outpoint = vtxo.outpoint;
            if let Ok(Some(_)) = self
                .esplora
                .get_output_status(&outpoint.txid, outpoint.vout)
                .await
                .map(|s| s.spend_txid)
            {
                continue;
            }
            let delay = entry.exit_delay().ok().and_then(Delay::from_sequence);
            let (claimable_at, claimable) =
                match (self.esplora.confirmation(&outpoint.txid).await, delay) {
                    (Some((time, confirmations)), Some(delay)) => (
                        Some(delay.deadline(time, confirmations)),
                        delay.passed(time, confirmations),
                    ),
                    _ => (None, false),
                };
            exits.push(ExitOutput {
                outpoint: outpoint.to_string(),
                amount_sat: vtxo.amount.to_sat(),
                claimable_at,
                claimable,
            });
        }
        exits
    }

    /// Derives the wallet key with the given x-only public key, looking at `hint` first.
    fn keypair_for(&self, pk: bitcoin::XOnlyPublicKey, hint: Option<u32>) -> Option<Keypair> {
        let secp = Secp256k1::new();
        let base = key_path(self.network);
        let derive = |index: u32| {
            let path = base.extend([ChildNumber::Normal { index }]);
            let key = self.xpriv.derive_priv(&secp, &path).ok()?;
            let keypair = Keypair::from_secret_key(&secp, &key.private_key);
            (keypair.x_only_public_key().0 == pk).then_some(keypair)
        };
        hint.and_then(derive).or_else(|| (0..500).find_map(derive))
    }

    /// Outputs whose exit path is open: expired boarding outputs and exited VTXOs.
    async fn claimable_inputs(&self) -> Result<Vec<ExitInput>, String> {
        let secp = Secp256k1::new();
        let mut inputs = Vec::new();
        let mut seen = HashSet::new();

        for info in self.client.list_contracts().await.map_err(describe)? {
            let stored = info.contract;
            if stored.contract_type != ContractType::boarding() {
                continue;
            }
            let Ok(contract) = serde_json::from_value::<BoardingContract>(stored.data.clone())
            else {
                continue;
            };
            let Ok(output) = ArkBoardingOutput::new(
                &secp,
                contract.server,
                contract.owner,
                contract.exit_delay,
                self.network,
            ) else {
                continue;
            };
            let Some(delay) = Delay::from_sequence(output.exit_delay()) else {
                continue;
            };
            let utxos = self
                .esplora
                .find_outpoints(output.address())
                .await
                .map_err(describe)?;
            for utxo in utxos {
                let ExplorerUtxo {
                    outpoint,
                    amount,
                    confirmation_blocktime: Some(time),
                    confirmations,
                    is_spent: false,
                } = utxo
                else {
                    continue;
                };
                if !delay.passed(time as i64, confirmations) || !seen.insert(outpoint) {
                    continue;
                }
                let Some(keypair) = self.keypair_for(output.owner_pk(), stored.key_index) else {
                    log::warn!("no key for boarding output {outpoint}");
                    continue;
                };
                let (script, control_block) = output.exit_spend_info();
                inputs.push(ExitInput {
                    outpoint,
                    txout: TxOut {
                        value: amount,
                        script_pubkey: output.script_pubkey(),
                    },
                    sequence: output.exit_delay(),
                    script,
                    control_block,
                    keypair,
                });
            }
        }

        let info = self.client.server_info().await.map_err(describe)?;
        let list = self.vtxos(&info).await?;
        for entry in list
            .all()
            .filter(|e| e.vtxo().is_unrolled && !e.vtxo().is_spent)
        {
            let outpoint = entry.vtxo().outpoint;
            if seen.contains(&outpoint) {
                continue;
            }
            let (Ok(sequence), Ok(selection), Ok(owner)) = (
                entry.exit_delay(),
                entry.spend_selection(SpendPathKind::Exit),
                entry.owner_pk(),
            ) else {
                continue;
            };
            let Some(delay) = Delay::from_sequence(sequence) else {
                continue;
            };
            let Some((time, confirmations)) = self.esplora.confirmation(&outpoint.txid).await
            else {
                continue;
            };
            if !delay.passed(time, confirmations) {
                continue;
            }
            if let Ok(Some(_)) = self
                .esplora
                .get_output_status(&outpoint.txid, outpoint.vout)
                .await
                .map(|s| s.spend_txid)
            {
                continue;
            }
            let Some(keypair) = self.keypair_for(owner, entry.contract().key_index) else {
                log::warn!("no key for exited VTXO {outpoint}");
                continue;
            };
            let (script, control_block) = selection.spend_info();
            seen.insert(outpoint);
            inputs.push(ExitInput {
                outpoint,
                txout: TxOut {
                    value: entry.vtxo().amount,
                    script_pubkey: entry.script_pubkey(),
                },
                sequence,
                script,
                control_block,
                keypair,
            });
        }

        Ok(inputs)
    }
}

fn claim_fee(inputs: usize, fee_rate: f64) -> u64 {
    let vbytes = EXIT_TX_BASE_VBYTES + EXIT_INPUT_VBYTES * inputs as u64;
    (vbytes as f64 * fee_rate).ceil() as u64
}

/// Builds and signs a transaction spending `inputs` through their exit leaves to `address`.
///
/// `ark_client::Client::send_on_chain` would do this, but it assigns every input sat to an output
/// and so produces a transaction without fee.
fn build_claim_tx(
    inputs: &[ExitInput],
    address: Address,
    fee_sat: u64,
) -> Result<Transaction, String> {
    let total: u64 = inputs.iter().map(|i| i.txout.value.to_sat()).sum();
    let amount = total
        .checked_sub(fee_sat)
        .filter(|a| *a >= ONCHAIN_DUST_SAT)
        .ok_or_else(|| "The claimable amount does not cover the network fee.".to_string())?;

    let mut tx = Transaction {
        version: Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: inputs
            .iter()
            .map(|i| TxIn {
                previous_output: i.outpoint,
                sequence: i.sequence,
                ..Default::default()
            })
            .collect(),
        output: vec![TxOut {
            value: Amount::from_sat(amount),
            script_pubkey: address.script_pubkey(),
        }],
    };

    let secp = Secp256k1::new();
    let prevouts: Vec<TxOut> = inputs.iter().map(|i| i.txout.clone()).collect();
    let mut witnesses = Vec::new();
    {
        let mut cache = SighashCache::new(&tx);
        for (index, input) in inputs.iter().enumerate() {
            let leaf = TapLeafHash::from_script(&input.script, LeafVersion::TapScript);
            let sighash = cache
                .taproot_script_spend_signature_hash(
                    index,
                    &Prevouts::All(&prevouts),
                    leaf,
                    TapSighashType::Default,
                )
                .map_err(describe)?;
            let message = Message::from_digest(sighash.to_raw_hash().to_byte_array());
            let signature = secp.sign_schnorr_no_aux_rand(&message, &input.keypair);
            let mut witness = Witness::new();
            witness.push(signature.as_ref());
            witness.push(input.script.as_bytes());
            witness.push(input.control_block.serialize());
            witnesses.push(witness);
        }
    }
    for (input, witness) in tx.input.iter_mut().zip(witnesses) {
        input.witness = witness;
    }
    Ok(tx)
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
        cassis: None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DestinationKind {
    Ark,
    Onchain,
}

impl DestinationKind {
    pub fn id(self) -> &'static str {
        match self {
            DestinationKind::Ark => "ark",
            DestinationKind::Onchain => "onchain",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "ark" => Some(DestinationKind::Ark),
            "onchain" => Some(DestinationKind::Onchain),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Destination {
    pub kind: DestinationKind,
    pub address: String,
    pub amount_sat: Option<u64>,
}

/// Parses a BIP21 `amount=` value in BTC into sats, without going through floats.
fn parse_btc_amount(value: &str) -> Option<u64> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if fraction.len() > 8 || (whole.is_empty() && fraction.is_empty()) {
        return None;
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let fraction: u64 = if fraction.is_empty() {
        0
    } else {
        format!("{fraction:0<8}").parse().ok()?
    };
    whole.checked_mul(100_000_000)?.checked_add(fraction)
}

pub fn parse_ark_address(text: &str, network: bitcoin::Network) -> Result<ArkAddress, String> {
    let address = ArkAddress::decode(text).map_err(|_| "Not a valid Arkade address".to_string())?;
    let mainnet = address.encode().starts_with("ark1");
    if mainnet != (network == bitcoin::Network::Bitcoin) {
        return Err("This Arkade address is for a different network".to_string());
    }
    Ok(address)
}

pub fn parse_onchain_address(text: &str, network: bitcoin::Network) -> Result<Address, String> {
    Address::from_str(text)
        .map_err(|_| "Not a valid Bitcoin address".to_string())?
        .require_network(network)
        .map_err(|_| "This Bitcoin address is for a different network".to_string())
}

/// Reads pasted or scanned text: an Ark address, a Bitcoin address, or a BIP21 URI.
///
/// A BIP21 URI with an `ark=` parameter pays offchain, otherwise its address is paid onchain.
pub fn parse_destination(raw: &str, network: bitcoin::Network) -> Result<Destination, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("Enter an address".to_string());
    }
    if text.to_lowercase().starts_with("lightning:") || text.to_lowercase().starts_with("lnbc") {
        return Err("Lightning invoices are not supported".to_string());
    }

    let lower = text.to_lowercase();
    let (body, query) = match lower.strip_prefix("bitcoin:") {
        Some(_) => {
            let rest = &text["bitcoin:".len()..];
            rest.split_once('?').unwrap_or((rest, ""))
        }
        None => match lower.strip_prefix("ark:") {
            Some(_) => (&text["ark:".len()..], ""),
            None => (text, ""),
        },
    };

    let mut ark = None;
    let mut amount_sat = None;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key.to_lowercase().as_str() {
            "ark" => ark = Some(value.to_string()),
            "amount" => {
                amount_sat =
                    Some(parse_btc_amount(value).ok_or("The requested amount is not valid")?)
            }
            _ => {}
        }
    }
    let amount_sat = amount_sat.filter(|a| *a > 0);

    if let Some(ark) = ark {
        let address = parse_ark_address(&ark, network)?;
        return Ok(Destination {
            kind: DestinationKind::Ark,
            address: address.encode(),
            amount_sat,
        });
    }
    if let Ok(address) = parse_ark_address(body, network) {
        return Ok(Destination {
            kind: DestinationKind::Ark,
            address: address.encode(),
            amount_sat,
        });
    }
    if ArkAddress::decode(body).is_ok() {
        return Err("This Arkade address is for a different network".to_string());
    }
    match parse_onchain_address(body, network) {
        Ok(address) => Ok(Destination {
            kind: DestinationKind::Onchain,
            address: address.to_string(),
            amount_sat,
        }),
        Err(error) if Address::from_str(body).is_ok() => Err(error),
        Err(_) => Err("Not an Arkade or Bitcoin address".to_string()),
    }
}

enum TxState {
    Confirmed,
    Mempool,
    Missing,
}

/// Esplora backed [`Blockchain`] used by the Ark client.
pub struct Esplora {
    client: esplora_client::AsyncClient,
}

impl Esplora {
    pub(crate) fn new(url: &str) -> Result<Self, String> {
        let client = esplora_client::Builder::new(url)
            .build_async()
            .map_err(describe)?;
        Ok(Self { client })
    }

    /// Unspent outputs locked to `script`, mempool included.
    pub(crate) async fn utxos(
        &self,
        script: &bitcoin::Script,
    ) -> Result<Vec<esplora_client::Utxo>, String> {
        self.client
            .get_scripthash_utxos(script)
            .await
            .map_err(|e| e.to_string())
    }

    async fn tx_state(&self, txid: &Txid) -> Result<TxState, String> {
        Ok(
            match self.client.get_tx_info(txid).await.map_err(describe)? {
                Some(tx) if tx.status.confirmed => TxState::Confirmed,
                Some(_) => TxState::Mempool,
                None => TxState::Missing,
            },
        )
    }

    async fn tip_time(&self) -> Result<u64, String> {
        let hash = self.client.get_tip_hash().await.map_err(describe)?;
        let header = self
            .client
            .get_header_by_hash(&hash)
            .await
            .map_err(describe)?;
        Ok(u64::from(header.time))
    }

    /// Block time and confirmation count of a confirmed transaction.
    async fn confirmation(&self, txid: &Txid) -> Option<(i64, u64)> {
        let info = self.client.get_tx_info(txid).await.ok()??;
        let height = info.status.block_height?;
        let time = info.status.block_time?;
        let tip = self.client.get_height().await.ok()?;
        Some((time as i64, tip.saturating_sub(height) as u64 + 1))
    }
}

impl Esplora {
    /// The outputs ever paid to `address`, each with the transaction that spent it, if any.
    /// Confirmations are counted from `height`.
    async fn outputs_at(
        &self,
        address: &Address,
        height: u32,
    ) -> Result<Vec<(ExplorerUtxo, Option<Txid>)>, Error> {
        let script_pubkey = address.script_pubkey();
        let txs = self
            .client
            .scripthash_txs(&script_pubkey, None)
            .await
            .map_err(Error::consumer)?;

        let spent: HashMap<OutPoint, Txid> = txs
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
                    .map(|input| {
                        let outpoint = OutPoint {
                            txid: input.txid,
                            vout: input.vout,
                        };
                        (outpoint, tx.txid)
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
                        let spent_by = spent.get(&outpoint).copied();
                        let utxo = ExplorerUtxo {
                            outpoint,
                            amount: Amount::from_sat(out.value),
                            confirmation_blocktime: block_time,
                            confirmations,
                            is_spent: spent_by.is_some(),
                        };
                        (utxo, spent_by)
                    })
                    .collect::<Vec<_>>()
            })
            .collect())
    }
}

impl Blockchain for Esplora {
    async fn find_outpoints(&self, address: &Address) -> Result<Vec<ExplorerUtxo>, Error> {
        let height = self.client.get_height().await.map_err(Error::consumer)?;
        let outputs = self.outputs_at(address, height).await?;
        Ok(outputs.into_iter().map(|(utxo, _)| utxo).collect())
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

    async fn broadcast_package(&self, txs: &[&Transaction]) -> Result<(), Error> {
        let txs: Vec<Transaction> = txs.iter().map(|tx| (*tx).clone()).collect();
        let result = self
            .client
            .submit_package(&txs, None, None)
            .await
            .map_err(Error::consumer)?;
        if result.package_msg == "success" {
            return Ok(());
        }
        let errors: Vec<String> = result
            .tx_results
            .values()
            .filter_map(|r| r.error.clone())
            .collect();
        Err(Error::consumer(format!(
            "package rejected: {} {}",
            result.package_msg,
            errors.join(", ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(network: bitcoin::Network) -> String {
        use bitcoin::{XOnlyPublicKey, key::TweakedPublicKey};
        let key = XOnlyPublicKey::from_str(
            "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        ArkAddress::new(
            network,
            key,
            TweakedPublicKey::dangerous_assume_tweaked(key),
        )
        .encode()
    }

    const SIGNET: bitcoin::Network = bitcoin::Network::Signet;

    #[test]
    fn parses_bare_and_bip21_addresses() {
        let ark = address(SIGNET);
        let bare = parse_destination(&ark, SIGNET).unwrap();
        assert_eq!(bare.kind, DestinationKind::Ark);
        assert_eq!(bare.amount_sat, None);

        let uri =
            format!("bitcoin:tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx?amount=0.001&ark={ark}");
        let parsed = parse_destination(&uri, SIGNET).unwrap();
        assert_eq!(parsed.kind, DestinationKind::Ark);
        assert_eq!(parsed.address, ark);
        assert_eq!(parsed.amount_sat, Some(100_000));

        let onchain = parse_destination(
            "BITCOIN:TB1QW508D6QEJXTDG4Y5R3ZARVARY0C5XW7KXPJZSX?amount=1.5",
            SIGNET,
        )
        .unwrap();
        assert_eq!(onchain.kind, DestinationKind::Onchain);
        assert_eq!(onchain.amount_sat, Some(150_000_000));

        assert!(parse_destination("lnbc1230n1pjexample", SIGNET).is_err());
        assert!(parse_destination("", SIGNET).is_err());
        assert!(parse_destination(&address(bitcoin::Network::Bitcoin), SIGNET).is_err());
        assert!(parse_destination("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4", SIGNET).is_err());
    }

    #[test]
    fn parses_btc_amounts() {
        assert_eq!(parse_btc_amount("0.00000001"), Some(1));
        assert_eq!(parse_btc_amount("1"), Some(100_000_000));
        assert_eq!(parse_btc_amount(".5"), Some(50_000_000));
        assert_eq!(parse_btc_amount("0.123456789"), None);
        assert_eq!(parse_btc_amount("abc"), None);
    }

    /// Connects to the build's network with a throwaway wallet.
    #[test]
    #[ignore = "needs network"]
    fn connects_and_reads_snapshot() {
        let network = Network::CURRENT;
        let snapshot = async_io::block_on(async {
            let backend = connect(
                ConnectionConfig {
                    network,
                    ark_server: network.default_ark_server().to_string(),
                    esplora: network.default_esplora().to_string(),
                },
                crate::storage::generate_mnemonic(),
            )
            .await
            .expect("connect");
            backend.snapshot().await.expect("snapshot");
            assert!(backend.scan_boarding().await.expect("boarding scan"));
            let snapshot = backend.snapshot().await.expect("snapshot");

            // The claim path reads boarding contracts back from the SDK's contract store.
            let contracts = backend.0.client.list_contracts().await.expect("contracts");
            let boarding: Vec<_> = contracts
                .iter()
                .filter(|c| c.contract.contract_type == ContractType::boarding())
                .collect();
            assert!(!boarding.is_empty());
            for info in boarding {
                let contract: BoardingContract =
                    serde_json::from_value(info.contract.data.clone()).expect("boarding contract");
                assert!(
                    backend
                        .0
                        .keypair_for(contract.owner, info.contract.key_index)
                        .is_some()
                );
            }

            assert_eq!(backend.estimate_claim().await.expect("claim").inputs, 0);
            assert!(
                backend
                    .exit_plan()
                    .await
                    .expect("exit plan")
                    .branches
                    .is_empty()
            );
            snapshot
        });
        assert!(snapshot.ark_address.starts_with("tark1"));
        assert!(snapshot.boarding_address.starts_with("tb1"));
        assert_eq!(snapshot.offchain_sat(), 0);
    }
}
