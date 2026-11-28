//! Amount and time formatting.

use crate::state::{Currency, Unit};

fn group_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn format_amount(sat: i64, unit: Unit) -> String {
    let sign = if sat < 0 { "-" } else { "" };
    let abs = sat.unsigned_abs();
    match unit {
        Unit::Sats => format!("{sign}{} sat", group_thousands(abs)),
        Unit::Btc => format!("{sign}₿{}.{:08}", abs / 100_000_000, abs % 100_000_000),
    }
}

/// Like [`format_amount`], down to the msat when there is a fraction of a sat.
pub fn format_msat(msat: u64, unit: Unit) -> String {
    let (sat, rest) = (msat / 1000, msat % 1000);
    if rest == 0 {
        return format_amount(sat as i64, unit);
    }
    let fraction = format!("{rest:03}");
    let fraction = fraction.trim_end_matches('0');
    match unit {
        Unit::Sats => format!("{}.{fraction} sat", group_thousands(sat)),
        Unit::Btc => format!("₿{}.{:08}{fraction}", sat / 100_000_000, sat % 100_000_000),
    }
}

pub fn format_signed_amount(sat: i64, unit: Unit) -> String {
    let formatted = format_amount(sat, unit);
    if sat > 0 {
        format!("+{formatted}")
    } else {
        formatted
    }
}

/// Converts to fiat at `price` per BTC, `None` until a price is known.
pub fn format_fiat(sat: i64, currency: Currency, price: Option<f64>) -> Option<String> {
    Some(format_fiat_value(
        sat as f64 / 100_000_000. * price?,
        currency,
    ))
}

/// Formats an amount of fiat, e.g. `$12.50`.
pub fn format_fiat_value(value: f64, currency: Currency) -> String {
    let whole = value.abs().trunc() as u64;
    let cents = ((value.abs().fract() * 100.).round() as u64).min(99);
    let sign = if value < 0. { "-" } else { "" };
    if currency == Currency::Jpy {
        format!("{sign}{}{}", currency.symbol(), group_thousands(whole))
    } else {
        format!(
            "{sign}{}{}.{cents:02}",
            currency.symbol(),
            group_thousands(whole)
        )
    }
}

/// Parses typed fiat, with up to two decimals (none for yen), `.` or `,` before them. Empty input
/// is zero.
pub fn parse_fiat(text: &str, currency: Currency) -> Option<f64> {
    if text.is_empty() {
        return Some(0.);
    }
    let decimals = if currency == Currency::Jpy { 0 } else { 2 };
    let (whole, fraction) = text.split_once(['.', ',']).unwrap_or((text, ""));
    let digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    if fraction.len() > decimals || !digits(whole) || !digits(fraction) {
        return None;
    }
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    format!("{}.{fraction}", if whole.is_empty() { "0" } else { whole })
        .parse()
        .ok()
}

/// Formats a span of time coarsely, e.g. `3 days`, `5 hours`, `12 min`.
pub fn format_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let plural = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match secs {
        s if s >= 2 * 86_400 => plural(s / 86_400, "day"),
        s if s >= 2 * 3_600 => plural(s / 3_600, "hour"),
        s if s >= 60 => format!("{} min", s / 60),
        s => plural(s, "second"),
    }
}

/// Describes a unix timestamp relative to now, e.g. `in 3 days` or `2 hours ago`.
pub fn format_relative(unix_secs: i64) -> String {
    let delta = unix_secs - jiff::Timestamp::now().as_second();
    if delta >= 0 {
        format!("in {}", format_duration(delta))
    } else {
        format!("{} ago", format_duration(-delta))
    }
}

/// Parses keypad input in the given unit into sats. BTC input may have up to 8 decimals.
pub fn parse_amount(text: &str, unit: Unit) -> Option<u64> {
    if text.is_empty() {
        return Some(0);
    }
    match unit {
        Unit::Sats => text.parse().ok(),
        Unit::Btc => {
            let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
            if fraction.len() > 8 {
                return None;
            }
            let whole: u64 = if whole.is_empty() {
                0
            } else {
                whole.parse().ok()?
            };
            let fraction: u64 = format!("{fraction:0<8}").parse().ok()?;
            whole.checked_mul(100_000_000)?.checked_add(fraction)
        }
    }
}

/// Formats sats as keypad input in the given unit, the inverse of [`parse_amount`].
pub fn amount_input(sat: u64, unit: Unit) -> String {
    match unit {
        Unit::Sats => sat.to_string(),
        Unit::Btc => {
            let text = format!("{}.{:08}", sat / 100_000_000, sat % 100_000_000);
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        }
    }
}

/// Formats a unix timestamp in the system time zone, e.g. `Nov 3, 09:41`.
pub fn format_time(unix_secs: i64) -> String {
    match jiff::Timestamp::from_second(unix_secs) {
        Ok(ts) => ts
            .to_zoned(jiff::tz::TimeZone::system())
            .strftime("%b %-d, %H:%M")
            .to_string(),
        Err(_) => "Unknown time".to_string(),
    }
}

/// A Cassis network as people know it: `arkade::ark.example.com` is "Arkade (ark.example.com)".
pub fn network_name(id: &str) -> String {
    let (kind, param) = id.split_once("::").unwrap_or((id, ""));
    let mut chars = kind.chars();
    let kind: String = chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    // Fedimint networks are named by a long federation id or invite.
    let param = if kind == "Fedimint" {
        shorten(param, 6, 6)
    } else {
        param.to_string()
    };
    if param.is_empty() {
        kind
    } else {
        format!("{kind} ({param})")
    }
}

/// Shortens long identifiers to `abcdef…uvwxyz`.
pub fn shorten(text: &str, head: usize, tail: usize) -> String {
    if text.chars().count() <= head + tail + 1 {
        return text.to_string();
    }
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(text.chars().count() - tail).collect();
    format!("{start}…{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fiat() {
        assert_eq!(parse_fiat("", Currency::Usd), Some(0.));
        assert_eq!(parse_fiat("12", Currency::Usd), Some(12.));
        assert_eq!(parse_fiat("12.5", Currency::Eur), Some(12.5));
        assert_eq!(parse_fiat("12,50", Currency::Eur), Some(12.5));
        assert_eq!(parse_fiat(".5", Currency::Usd), Some(0.5));
        assert_eq!(parse_fiat("1.234", Currency::Usd), None);
        assert_eq!(parse_fiat("1.5", Currency::Jpy), None);
        assert_eq!(parse_fiat("1500", Currency::Jpy), Some(1500.));
        assert_eq!(parse_fiat("-1", Currency::Usd), None);
        assert_eq!(parse_fiat(".", Currency::Usd), None);
        assert_eq!(parse_fiat("1e3", Currency::Usd), None);
    }

    #[test]
    fn formats_msat() {
        assert_eq!(format_msat(12_000, Unit::Sats), "12 sat");
        assert_eq!(format_msat(1_234_500, Unit::Sats), "1,234.5 sat");
        assert_eq!(format_msat(1, Unit::Sats), "0.001 sat");
        assert_eq!(format_msat(1_500, Unit::Btc), "₿0.000000015");
    }

    #[test]
    fn names_networks() {
        assert_eq!(network_name("arkade"), "Arkade");
        assert_eq!(network_name("arkade::mutinynet"), "Arkade (mutinynet)");
        assert_eq!(
            network_name("cashu::mint.example.com"),
            "Cashu (mint.example.com)"
        );
        assert_eq!(
            network_name(
                "fedimint::fed11qgqzc2nhwden5te0vejkg6tdd9h8gepwvejkg6tdd9h8garhduhx6at5d9h8jmn9wshxxmmd9uqqzgxg6s3evnr6m9zdxr6hxkdkukexpcs3mn7mj3g5pc5dfh63l4tj6g9zk4er"
            ),
            "Fedimint (fed11q…9zk4er)"
        );
    }

    #[test]
    fn parses_keypad_amounts() {
        assert_eq!(parse_amount("1500", Unit::Sats), Some(1500));
        assert_eq!(parse_amount("0.0015", Unit::Btc), Some(150_000));
        assert_eq!(parse_amount("1.", Unit::Btc), Some(100_000_000));
        assert_eq!(parse_amount("0.000000001", Unit::Btc), None);
        assert_eq!(amount_input(150_000, Unit::Btc), "0.0015");
        assert_eq!(amount_input(100_000_000, Unit::Btc), "1");
    }

    #[test]
    fn formats_fiat_only_with_a_price() {
        assert_eq!(format_fiat(100_000, Currency::Usd, None), None);
        assert_eq!(
            format_fiat(100_000, Currency::Usd, Some(100_000.)),
            Some("$100.00".to_string())
        );
    }
}
