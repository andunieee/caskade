//! Wallet state shared with the UI through context.

use std::{
    future::Future,
    time::{Duration, Instant},
};

use bip39::Mnemonic;
use freya::prelude::*;

use crate::{
    ark::{Backend, BoardingStatus, ConnectionConfig, Snapshot, VtxoStatus},
    cassis::Cassis,
    price::Prices,
    state::Network,
    storage,
};

/// Fallback refresh, the server subscription normally triggers refreshes as things happen.
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const PRICE_INTERVAL: Duration = Duration::from_secs(300);
/// How long automatic renewal waits after a failure before trying again.
const RENEW_RETRY: Duration = Duration::from_secs(600);
/// VTXOs are renewed when less than this is left, or a quarter of their lifetime if shorter.
const RENEW_BEFORE_SECS: i64 = 3 * 86_400;

#[derive(Clone, Default, PartialEq)]
pub enum Status {
    #[default]
    Connecting,
    /// No recovery phrase yet: the user has to create or restore a wallet.
    NoWallet,
    Ready,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpKind {
    Send,
    Offboard,
    Renew,
    Settle,
    Exit,
    Claim,
    MoveToArk,
    /// Paying a Cassis invoice: its HTLC is locked from the wallet's coins.
    Cassis,
}

impl OpKind {
    pub fn running_text(self) -> &'static str {
        match self {
            OpKind::Send => "Sending payment…",
            OpKind::Offboard => "Sending onchain in the next batch…",
            OpKind::Renew => "Renewing coins in the next batch…",
            OpKind::Settle => "Settling in the next batch…",
            OpKind::Exit => "Broadcasting exit transactions…",
            OpKind::Claim => "Claiming onchain…",
            OpKind::MoveToArk => "Moving onchain funds to Arkade…",
            OpKind::Cassis => "Paying with Cassis…",
        }
    }

    /// Whether this waits for a batch, which can take a while.
    pub fn joins_batch(self) -> bool {
        matches!(self, OpKind::Offboard | OpKind::Renew | OpKind::Settle)
    }
}

#[derive(Clone, PartialEq)]
pub enum OpState {
    Running,
    /// Finished, with the resulting transaction id if there is one.
    Done(Option<String>),
    Failed(String),
}

/// The one long running wallet action at a time: payments, batches and exits all compete for
/// the same coins, so they never overlap.
#[derive(Clone, PartialEq)]
pub struct Operation {
    pub id: u64,
    pub kind: OpKind,
    pub state: OpState,
    /// Started by the wallet itself rather than the user.
    pub automatic: bool,
}

#[derive(Clone, Default)]
pub struct Model {
    pub status: Status,
    pub backend: Option<Backend>,
    /// The wallet on Cassis, once its node is up.
    pub cassis: Option<Cassis>,
    /// Why the wallet is not on Cassis.
    pub cassis_error: Option<String>,
    pub snapshot: Option<Snapshot>,
    pub refreshing: bool,
    /// Error from the latest refresh, the previous snapshot stays visible.
    pub refresh_error: Option<String>,
    pub operation: Option<Operation>,
    pub backed_up: bool,
    pub exit_started: bool,
    renew_failed_at: Option<Instant>,
    refresh_generation: u64,
    applied_generation: u64,
}

#[derive(Clone, Copy)]
pub struct Wallet {
    pub model: State<Model>,
    pub prices: State<Prices>,
    reconnects: State<u32>,
    next_op: State<u64>,
    scope: ScopeId,
}

impl Wallet {
    /// Throws the connection away and connects again, e.g. after changing network or servers.
    pub fn reconnect(mut self) {
        *self.reconnects.write() += 1;
    }

    pub fn backend(&self) -> Option<Backend> {
        self.model.read().backend.clone()
    }

    pub fn cassis(&self) -> Option<Cassis> {
        self.model.read().cassis.clone()
    }

    /// [`Self::cassis`], without subscribing to changes.
    pub fn peek_cassis(&self) -> Option<Cassis> {
        self.model.peek_state().cassis.clone()
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.model.read().snapshot.clone()
    }

    pub fn operation(&self) -> Option<Operation> {
        self.model.read().operation.clone()
    }

    pub fn busy(&self) -> bool {
        self.model
            .read()
            .operation
            .as_ref()
            .is_some_and(|op| op.state == OpState::Running)
    }

    /// Saves a new or restored recovery phrase and connects with it.
    pub fn set_mnemonic(self, mnemonic: &Mnemonic, backed_up: bool) -> Result<(), String> {
        storage::save_mnemonic(mnemonic, backed_up)?;
        self.reconnect();
        Ok(())
    }

    pub fn mark_backed_up(mut self) {
        storage::set_backed_up(true);
        self.model.write().backed_up = true;
    }

    pub fn set_exit_started(mut self, started: bool) {
        storage::set_exit_started(started);
        self.model.write().exit_started = started;
    }

    pub fn dismiss_operation(mut self, id: u64) {
        let mut model = self.model.write();
        if model
            .operation
            .as_ref()
            .is_some_and(|op| op.id == id && op.state != OpState::Running)
        {
            model.operation = None;
        }
    }

    /// Starts `action` unless another operation is running, returning its id. It runs at the
    /// app root, so its result survives leaving the screen that started it.
    pub fn run<F>(self, kind: OpKind, action: impl FnOnce(Backend) -> F) -> Option<u64>
    where
        F: Future<Output = Result<Option<String>, String>> + 'static,
    {
        self.start(kind, false, action)
    }

    fn start<F>(
        mut self,
        kind: OpKind,
        automatic: bool,
        action: impl FnOnce(Backend) -> F,
    ) -> Option<u64>
    where
        F: Future<Output = Result<Option<String>, String>> + 'static,
    {
        if self.busy() {
            return None;
        }
        let backend = self.backend()?;
        let id = {
            let mut next = self.next_op.write();
            *next += 1;
            *next
        };
        self.model.write().operation = Some(Operation {
            id,
            kind,
            state: OpState::Running,
            automatic,
        });
        let future = action(backend);
        spawn_in_scope(
            async move {
                let result = future.await;
                {
                    let mut model = self.model.write();
                    if automatic {
                        model.renew_failed_at = result.is_err().then(Instant::now);
                    }
                    if let Some(op) = model.operation.as_mut().filter(|op| op.id == id) {
                        op.state = match result {
                            Ok(txid) => OpState::Done(txid),
                            Err(error) => OpState::Failed(error),
                        };
                    }
                    // A successful automatic renewal needs no attention.
                    if automatic
                        && matches!(
                            model.operation.as_ref().map(|o| &o.state),
                            Some(OpState::Done(_))
                        )
                    {
                        model.operation = None;
                    }
                }
                self.refresh().await;
            },
            self.scope,
        );
        Some(id)
    }

    /// Fetches a fresh snapshot, keeping the old one on failure, then looks for boarding deposits
    /// in the background and shows what that finds.
    pub async fn refresh(self) {
        self.update().await;
        let Some(backend) = self.model.peek_state().backend.clone() else {
            return;
        };
        spawn_in_scope(
            async move {
                match backend.scan_boarding().await {
                    Ok(true) if self.model.peek_state().backend.as_ref() == Some(&backend) => {
                        self.update().await
                    }
                    Ok(_) => {}
                    Err(e) => log::warn!("boarding scan failed: {e}"),
                }
            },
            self.scope,
        );
    }

    /// Fetches a fresh snapshot, keeping the old one on failure.
    async fn update(mut self) {
        let Some(backend) = self.model.peek_state().backend.clone() else {
            return;
        };
        let generation = {
            let mut model = self.model.write();
            model.refreshing = true;
            model.refresh_generation += 1;
            model.refresh_generation
        };
        let cassis = self.model.peek_state().cassis.clone();
        let mut result = backend.snapshot().await;
        if let (Ok(snapshot), Some(cassis)) = (&mut result, cassis) {
            cassis.annotate(&mut snapshot.history).await;
        }
        {
            let mut model = self.model.write();
            // Overlapping refreshes may finish out of order, keep the newest.
            if generation <= model.applied_generation || model.backend.as_ref() != Some(&backend) {
                return;
            }
            model.applied_generation = generation;
            model.refreshing = generation != model.refresh_generation;
            match result {
                Ok(snapshot) => {
                    model.snapshot = Some(snapshot);
                    model.refresh_error = None;
                }
                Err(error) => model.refresh_error = Some(error),
            }
        }
        self.maintain();
    }

    /// Renews expiring VTXOs and settles confirmed deposits in the background.
    fn maintain(self) {
        let (targets, dust) = {
            let model = self.model.peek_state();
            if model
                .renew_failed_at
                .is_some_and(|t| t.elapsed() < RENEW_RETRY)
            {
                return;
            }
            let Some(snapshot) = model.snapshot.as_ref() else {
                return;
            };
            (
                renewal_targets(snapshot, model.exit_started),
                snapshot.server.dust_sat,
            )
        };
        let Some((vtxos, boarding)) = targets else {
            return;
        };
        log::info!(
            "renewing {} VTXOs and {} boarding outputs (dust {dust})",
            vtxos.len(),
            boarding.len()
        );
        self.start(OpKind::Renew, true, move |backend| async move {
            backend.settle_outputs(vtxos, boarding).await
        });
    }
}

/// The VTXOs and boarding outputs automatic renewal should settle, if any.
pub fn renewal_targets(s: &Snapshot, exit_started: bool) -> Option<(Vec<String>, Vec<String>)> {
    let now = jiff::Timestamp::now().as_second();
    let lifetime = s
        .vtxos
        .iter()
        .filter(|v| v.status != VtxoStatus::Recoverable)
        .map(|v| v.expires_at - v.created_at)
        .max()
        .unwrap_or(0);
    let threshold = RENEW_BEFORE_SECS.min(lifetime / 4);

    let mut amount = 0;
    let mut vtxos = Vec::new();
    if !exit_started {
        for vtxo in &s.vtxos {
            if vtxo.status == VtxoStatus::Recoverable || vtxo.expires_at - now < threshold {
                vtxos.push(vtxo.outpoint.clone());
                amount += vtxo.amount_sat;
            }
        }
    }
    let boarding: Vec<String> = s
        .boarding
        .iter()
        .filter(|b| b.status == BoardingStatus::Settleable)
        .inspect(|b| amount += b.amount_sat)
        .map(|b| b.outpoint.clone())
        .collect();
    if vtxos.is_empty() && boarding.is_empty() {
        return None;
    }

    // Sub-dust coins can only be renewed together with others that carry enough value.
    if amount < s.server.dust_sat {
        if exit_started {
            return None;
        }
        for vtxo in &s.vtxos {
            if !vtxos.contains(&vtxo.outpoint) {
                vtxos.push(vtxo.outpoint.clone());
                amount += vtxo.amount_sat;
            }
        }
        if amount < s.server.dust_sat {
            return None;
        }
    }
    Some((vtxos, boarding))
}

pub fn use_wallet() -> Wallet {
    use_consume::<Wallet>()
}

/// A wallet that never connects and shows `snapshot`, for drawing screens with made-up data.
#[cfg(test)]
pub fn use_fake_wallet(status: Status, snapshot: Option<Snapshot>, prices: Prices) -> Wallet {
    let model = use_state(move || Model {
        status,
        snapshot,
        backed_up: true,
        ..Model::default()
    });
    let wallet = Wallet {
        model,
        prices: use_state(move || prices),
        reconnects: use_state(|| 0),
        next_op: use_state(|| 0),
        scope: use_hook(current_scope_id),
    };
    use_provide_context(move || wallet);
    wallet
}

/// Creates the wallet, connects to the Ark server and keeps the snapshot fresh.
pub fn use_wallet_provider() -> Wallet {
    let model = use_state(Model::default);
    let prices = use_state(Prices::default);
    let reconnects = use_state(|| 0u32);
    let next_op = use_state(|| 0u64);
    let scope = use_hook(current_scope_id);
    let wallet = Wallet {
        model,
        prices,
        reconnects,
        next_op,
        scope,
    };
    use_provide_context(move || wallet);

    use_future(move || async move {
        let mut prices = wallet.prices;
        loop {
            match crate::price::fetch().await {
                Ok(fresh) => prices.set(fresh),
                Err(e) => log::warn!("could not fetch prices: {e}"),
            }
            async_io::Timer::after(PRICE_INTERVAL).await;
        }
    });

    use_future(move || {
        let config = ConnectionConfig {
            network: Network::CURRENT,
            ark_server: Network::CURRENT.default_ark_server().to_string(),
            esplora: Network::CURRENT.default_esplora().to_string(),
        };
        let _ = reconnects.read();

        async move {
            let mut model = wallet.model;
            *model.write() = Model {
                backed_up: storage::is_backed_up(),
                exit_started: storage::exit_started(),
                ..Model::default()
            };

            let mnemonic = match storage::load_mnemonic() {
                Ok(Some(mnemonic)) => mnemonic,
                Ok(None) => {
                    model.write().status = Status::NoWallet;
                    return;
                }
                Err(error) => {
                    model.write().status = Status::Failed(error);
                    return;
                }
            };

            let server = config.ark_server.clone();
            let backend = match crate::ark::connect(config, mnemonic.clone()).await {
                Ok(backend) => backend,
                Err(error) => {
                    model.write().status = Status::Failed(error);
                    return;
                }
            };
            {
                let mut m = model.write();
                m.backend = Some(backend.clone());
                m.status = Status::Ready;
            }

            // The wallet works without Cassis: it starts alongside, and failing only shows in the
            // settings.
            spawn({
                let backend = backend.clone();
                async move {
                    let result = crate::cassis::open(backend.clone(), server, mnemonic).await;
                    if model.peek_state().backend.as_ref() != Some(&backend) {
                        return;
                    }
                    match result {
                        Ok(cassis) => {
                            model.write().cassis = Some(cassis.clone());
                            wallet.refresh().await;
                            // A payment the node claims shows in the history right away.
                            let mut changes = cassis.watch_payments();
                            while changes.changed().await.is_ok() {
                                if model.peek_state().cassis.as_ref() != Some(&cassis) {
                                    return;
                                }
                                // Edits come in bursts, take them all at once.
                                async_io::Timer::after(Duration::from_millis(500)).await;
                                changes.borrow_and_update();
                                wallet.refresh().await;
                            }
                        }
                        Err(error) => {
                            log::warn!("not on Cassis: {error}");
                            model.write().cassis_error = Some(error);
                        }
                    }
                }
            });

            let (sender, mut changes) = tokio::sync::mpsc::unbounded_channel();
            let _watch = backend.watch(sender);
            loop {
                wallet.refresh().await;
                let timer = async_io::Timer::after(REFRESH_INTERVAL);
                futures::future::select(Box::pin(timer), Box::pin(changes.recv())).await;
                // Events come in bursts, give the server a moment and take them all at once.
                async_io::Timer::after(Duration::from_millis(500)).await;
                while changes.try_recv().is_ok() {}
            }
        }
    });

    wallet
}
