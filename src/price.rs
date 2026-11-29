//! Live BTC prices for the fiat conversions.

use std::collections::HashMap;

use crate::state::Currency;

#[derive(Clone, Default, PartialEq)]
pub struct Prices(HashMap<Currency, f64>);

impl Prices {
    #[cfg(test)]
    pub fn of(currency: Currency, price: f64) -> Self {
        Self(HashMap::from([(currency, price)]))
    }

    pub fn get(&self, currency: Currency) -> Option<f64> {
        self.0.get(&currency).copied()
    }
}

/// How long a price fetched for [`current`] is used for.
const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// The last prices [`current`] fetched, and when.
static LATEST: std::sync::Mutex<Option<(std::time::Instant, Prices)>> = std::sync::Mutex::new(None);

/// The price of a bitcoin in `currency` now, fetched again when the last one is over a minute old.
pub async fn current(currency: Currency) -> Result<f64, String> {
    let latest = |at_most: Option<std::time::Duration>| {
        let latest = LATEST.lock().unwrap_or_else(|e| e.into_inner());
        let (at, prices) = latest.as_ref()?;
        at_most
            .is_none_or(|age| at.elapsed() <= age)
            .then(|| prices.get(currency))
            .flatten()
    };
    if let Some(price) = latest(Some(FRESH_FOR)) {
        return Ok(price);
    }
    let prices = fetch().await?;
    let price = prices.get(currency);
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), prices));
    price.ok_or_else(|| format!("no price for {currency} right now"))
}

fn code(currency: Currency) -> String {
    currency.to_string().to_lowercase()
}

/// Fetches prices from CoinGecko, falling back to mempool.space (which has no BRL).
pub async fn fetch() -> Result<Prices, String> {
    crate::ark::on_runtime(async {
        match coingecko().await {
            Ok(prices) => Ok(prices),
            Err(e) => {
                log::warn!("coingecko prices failed: {e}");
                mempool().await
            }
        }
    })
    .await
}

async fn get_json(url: &str) -> Result<serde_json::Value, String> {
    // CoinGecko answers 403 to requests without a descriptive User-Agent.
    reqwest::Client::builder()
        .user_agent(concat!("caskade/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?
        .get(url)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())
}

fn collect(object: &serde_json::Value, key: impl Fn(Currency) -> String) -> Result<Prices, String> {
    let prices: HashMap<_, _> = Currency::ALL
        .into_iter()
        .filter_map(|c| Some((c, object.get(key(c))?.as_f64()?)))
        .collect();
    if prices.is_empty() {
        return Err("no prices in response".to_string());
    }
    Ok(Prices(prices))
}

async fn coingecko() -> Result<Prices, String> {
    let currencies = Currency::ALL.map(code).join(",");
    let json = get_json(&format!(
        "https://api.coingecko.com/api/v3/simple/price?ids=bitcoin&vs_currencies={currencies}"
    ))
    .await?;
    collect(&json["bitcoin"], code)
}

async fn mempool() -> Result<Prices, String> {
    let json = get_json("https://mempool.space/api/v1/prices").await?;
    collect(&json, |c| c.to_string())
}
