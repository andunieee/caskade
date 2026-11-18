//! Wallet state shared with the UI through context.

use std::time::Duration;

use freya::prelude::*;

use crate::{
    ark::{
        Backend,
        ConnectionConfig,
        Snapshot,
    },
    state::Settings,
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Clone, Default, PartialEq)]
pub enum Status {
    #[default]
    Connecting,
    Ready,
    Failed(String),
}

#[derive(Clone, Default)]
pub struct Model {
    pub status: Status,
    pub backend: Option<Backend>,
    pub snapshot: Option<Snapshot>,
    pub refreshing: bool,
    /// Error from the latest refresh, the previous snapshot stays visible.
    pub refresh_error: Option<String>,
}

#[derive(Clone, Copy)]
pub struct Wallet {
    pub model: State<Model>,
    reconnects: State<u32>,
}

impl Wallet {
    /// Throws the connection away and connects again, e.g. after changing network or servers.
    pub fn reconnect(mut self) {
        *self.reconnects.write() += 1;
    }

    pub fn backend(&self) -> Option<Backend> {
        self.model.read().backend.clone()
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.model.read().snapshot.clone()
    }

    /// Fetches a fresh snapshot, keeping the old one on failure.
    pub async fn refresh(mut self) {
        let Some(backend) = self.model.peek_state().backend.clone() else {
            return;
        };
        self.model.write().refreshing = true;
        let result = backend.snapshot().await;
        let mut model = self.model.write();
        model.refreshing = false;
        match result {
            Ok(snapshot) => {
                model.snapshot = Some(snapshot);
                model.refresh_error = None;
            }
            Err(error) => model.refresh_error = Some(error),
        }
    }
}

pub fn use_wallet() -> Wallet {
    use_consume::<Wallet>()
}

/// Creates the wallet, connects to the Ark server and keeps the snapshot fresh.
/// Reconnects whenever the network or server settings change.
pub fn use_wallet_provider(settings: State<Settings>) -> Wallet {
    let model = use_state(Model::default);
    let reconnects = use_state(|| 0u32);
    let wallet = Wallet { model, reconnects };
    use_provide_context(move || wallet);

    use_future(move || {
        let config = {
            let s = settings.read();
            ConnectionConfig {
                network: s.network,
                ark_server: s.ark_server.clone(),
                esplora: s.esplora.clone(),
            }
        };
        let _ = reconnects.read();

        async move {
            let mut model = wallet.model;
            *model.write() = Model::default();

            match crate::ark::connect(config).await {
                Ok(backend) => {
                    let mut m = model.write();
                    m.backend = Some(backend);
                    m.status = Status::Ready;
                }
                Err(error) => {
                    model.write().status = Status::Failed(error);
                    return;
                }
            }

            loop {
                wallet.refresh().await;
                async_io::Timer::after(REFRESH_INTERVAL).await;
            }
        }
    });

    wallet
}
