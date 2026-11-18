//! Amount and time formatting.

use crate::state::{
    Currency,
    Unit,
};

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

pub fn format_signed_amount(sat: i64, unit: Unit) -> String {
    let formatted = format_amount(sat, unit);
    if sat > 0 { format!("+{formatted}") } else { formatted }
}

pub fn format_fiat(sat: i64, currency: Currency) -> String {
    let value = sat as f64 / 100_000_000. * currency.btc_price();
    let whole = value.abs().trunc() as u64;
    let cents = ((value.abs().fract() * 100.).round() as u64).min(99);
    let sign = if value < 0. { "-" } else { "" };
    if currency == Currency::Jpy {
        format!("{sign}{}{}", currency.symbol(), group_thousands(whole))
    } else {
        format!("{sign}{}{}.{cents:02}", currency.symbol(), group_thousands(whole))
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

/// Shortens long identifiers to `abcdef…uvwxyz`.
pub fn shorten(text: &str, head: usize, tail: usize) -> String {
    if text.chars().count() <= head + tail + 1 {
        return text.to_string();
    }
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(text.chars().count() - tail).collect();
    format!("{start}…{end}")
}
