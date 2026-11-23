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
    /// Arkade's public signet deployment.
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

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub currency: Currency,
    pub unit: Unit,
    pub ark_server: String,
    pub esplora: String,
    /// The nostr relays Cassis routes are read from.
    pub relays: Vec<String>,
    pub hide_balance: bool,
    pub dark_mode: bool,
}

impl Settings {
    /// Defaults for this build's network.
    pub fn new() -> Self {
        let network = Network::CURRENT;
        Self {
            currency: Currency::Usd,
            unit: Unit::Sats,
            ark_server: network.default_ark_server().to_string(),
            esplora: network.default_esplora().to_string(),
            relays: crate::cassis::DEFAULT_RELAYS
                .iter()
                .map(|r| (*r).to_string())
                .collect(),
            hide_balance: false,
            dark_mode: true,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        crate::storage::load_settings()
    }
}
