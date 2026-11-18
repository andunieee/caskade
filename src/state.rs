use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq)]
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

    pub fn btc_price(self) -> f64 {
        match self {
            Currency::Usd => 98_450.,
            Currency::Eur => 91_120.,
            Currency::Gbp => 77_830.,
            Currency::Chf => 86_900.,
            Currency::Jpy => 15_020_000.,
            Currency::Brl => 571_300.,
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Network {
    Mainnet,
    /// Arkade's public signet deployment.
    #[default]
    Mutinynet,
    Regtest,
}

impl Network {
    pub const ALL: [Network; 3] = [Network::Mainnet, Network::Mutinynet, Network::Regtest];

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
    pub network: Network,
    pub ark_server: String,
    pub esplora: String,
    pub hide_balance: bool,
    pub dark_mode: bool,
}

impl Settings {
    pub fn for_network(network: Network) -> Self {
        Self {
            currency: Currency::Usd,
            unit: Unit::Sats,
            network,
            ark_server: network.default_ark_server().to_string(),
            esplora: network.default_esplora().to_string(),
            hide_balance: false,
            dark_mode: true,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::for_network(crate::storage::load_network())
    }
}
