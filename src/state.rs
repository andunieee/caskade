use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Currency {
    Usd,
    Eur,
    Gbp,
    Chf,
    Jpy,
    Brl,
}

impl Currency {
    pub const ALL: [Currency; 6] = [
        Currency::Usd,
        Currency::Eur,
        Currency::Gbp,
        Currency::Chf,
        Currency::Jpy,
        Currency::Brl,
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            Currency::Usd => "$",
            Currency::Eur => "€",
            Currency::Gbp => "£",
            Currency::Chf => "CHF ",
            Currency::Jpy => "¥",
            Currency::Brl => "R$",
        }
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Currency::Usd => "USD",
            Currency::Eur => "EUR",
            Currency::Gbp => "GBP",
            Currency::Chf => "CHF",
            Currency::Jpy => "JPY",
            Currency::Brl => "BRL",
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Sats,
    Btc,
}

#[cfg(any(
    all(feature = "mainnet", feature = "mutinynet"),
    all(feature = "mainnet", feature = "regtest"),
    all(feature = "mutinynet", feature = "regtest"),
))]
compile_error!(
    "enable exactly one network feature (`mainnet`, `mutinynet` or `regtest`); \
     build mainnet with `--no-default-features --features mainnet`"
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Network {
    #[cfg_attr(not(feature = "mainnet"), allow(dead_code))]
    Mainnet,
    /// Arkade's Mutinynet deployment, a signet with 30 second blocks.
    #[cfg_attr(any(feature = "mainnet", feature = "regtest"), allow(dead_code))]
    Mutinynet,
    #[cfg_attr(not(feature = "regtest"), allow(dead_code))]
    Regtest,
}

impl Network {
    /// The network this build is for, selected with the Cargo features in `Cargo.toml` rather
    /// than by the user. Without a feature this is Mutinynet, matching the default.
    #[cfg(feature = "mainnet")]
    pub const CURRENT: Network = Network::Mainnet;
    #[cfg(all(not(feature = "mainnet"), feature = "regtest"))]
    pub const CURRENT: Network = Network::Regtest;
    #[cfg(all(not(feature = "mainnet"), not(feature = "regtest")))]
    pub const CURRENT: Network = Network::Mutinynet;

    pub fn id(self) -> &'static str {
        match self {
            Network::Mainnet => "mainnet",
            Network::Mutinynet => "mutinynet",
            Network::Regtest => "regtest",
        }
    }

    pub fn bitcoin(self) -> bitcoin::Network {
        match self {
            Network::Mainnet => bitcoin::Network::Bitcoin,
            Network::Mutinynet => bitcoin::Network::Signet,
            Network::Regtest => bitcoin::Network::Regtest,
        }
    }

    pub fn default_ark_server(self) -> &'static str {
        match self {
            Network::Mainnet => ark_client::ARKADE_MAINNET_URL,
            Network::Mutinynet => ark_client::ARKADE_MUTINYNET_URL,
            Network::Regtest => "http://localhost:7070",
        }
    }

    pub fn default_esplora(self) -> &'static str {
        match self {
            Network::Mainnet => "https://mempool.space/api",
            Network::Mutinynet => "https://mutinynet.com/api",
            Network::Regtest => "http://localhost:3000/api",
        }
    }

    /// The nostr relays routes are read from, until the user picks their own.
    pub fn default_relays(self) -> &'static [&'static str] {
        match self {
            Network::Mainnet => &["wss://nostr.wine"],
            Network::Mutinynet | Network::Regtest => &[
                "wss://nos.lol",
                "wss://relay.ditto.pub",
                "wss://relay.primal.net",
                "wss://relay.damus.io",
            ],
        }
    }
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Network::Mainnet => "Mainnet",
            Network::Mutinynet => "Mutinynet",
            Network::Regtest => "Regtest",
        })
    }
}

/// Who the user is to payers: shown on the payment portal for the requests that include it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Identity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A small picture, as a `data:` URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

impl Identity {
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.picture.is_none()
    }
}

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub currency: Currency,
    pub unit: Unit,
    /// The nostr relays Cassis routes are read from.
    pub relays: Vec<String>,
    pub dark_mode: bool,
    pub identity: Identity,
}

impl Settings {
    /// Defaults for this build's network.
    pub fn new() -> Self {
        Self {
            currency: Currency::Usd,
            unit: Unit::Sats,
            relays: Network::CURRENT
                .default_relays()
                .iter()
                .map(|r| (*r).to_string())
                .collect(),
            dark_mode: true,
            identity: Identity::default(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        crate::storage::load_settings()
    }
}
