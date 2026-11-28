//! Files kept in the app data directory: the recovery phrase, the settings and the records of
//! Cassis payments (see [`crate::cassis::store`]).
//!
//! The recovery phrase is stored as plain text with owner-only permissions. On Android
//! the directory is private to the app, but the phrase is not encrypted at rest.

use std::{collections::BTreeMap, fs, io, path::PathBuf, sync::OnceLock};

use bip39::Mnemonic;
use rand::RngCore;

use crate::state::{Currency, Identity, Settings, Unit};

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Overrides the default data directory. Android passes its internal files dir.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn set_data_dir(path: PathBuf) {
    let _ = DATA_DIR.set(path);
}

pub(crate) fn data_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(default_data_dir)
}

#[cfg(not(target_os = "android"))]
fn default_data_dir() -> PathBuf {
    use crate::state::Network;

    let base = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("caskade");
    // Each network gets its own keys, servers and Cassis records. Mutinynet keeps the original
    // directory so existing installs find their wallet after upgrading.
    match Network::CURRENT {
        Network::Mutinynet => base,
        other => base.with_file_name(format!("caskade-{}", other.id())),
    }
}

#[cfg(target_os = "android")]
fn default_data_dir() -> PathBuf {
    PathBuf::from(".")
}

pub(crate) fn write_private(name: &str, contents: &str) -> io::Result<()> {
    use std::io::Write;

    let path = data_dir().join(name);
    fs::create_dir_all(path.parent().unwrap_or(&data_dir()))?;
    // Write to a temporary file first so a crash never leaves a truncated file behind.
    let temp = data_dir().join(format!("{name}.tmp"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    fs::rename(temp, path)
}

pub(crate) fn read(name: &str) -> Option<String> {
    fs::read_to_string(data_dir().join(name)).ok()
}

pub(crate) fn remove(name: &str) -> io::Result<()> {
    match fs::remove_file(data_dir().join(name)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Loads the recovery phrase, `None` before a wallet was created or restored.
pub fn load_mnemonic() -> Result<Option<Mnemonic>, String> {
    match read("mnemonic") {
        None => Ok(None),
        Some(words) => Mnemonic::parse_normalized(words.trim())
            .map(Some)
            .map_err(|e| format!("stored recovery phrase is invalid: {e}")),
    }
}

pub fn generate_mnemonic() -> Mnemonic {
    let mut entropy = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut entropy);
    Mnemonic::from_entropy(&entropy).expect("16 bytes is valid entropy")
}

/// Parses a typed or pasted recovery phrase, tolerating extra spaces and capitals.
pub fn parse_mnemonic(text: &str) -> Result<Mnemonic, String> {
    let words = text
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if ![12, 15, 18, 21, 24].contains(&words.len()) {
        return Err(format!(
            "A recovery phrase has 12 or 24 words, this has {}",
            words.len()
        ));
    }
    let wordlist = bip39::Language::English.word_list();
    if let Some(word) = words.iter().find(|w| !wordlist.contains(&w.as_str())) {
        return Err(format!("\"{word}\" is not a recovery phrase word"));
    }
    Mnemonic::parse_normalized(&words.join(" "))
        .map_err(|_| "The words are valid but the phrase is not, check their order".to_string())
}

/// Saves the recovery phrase of a new or restored wallet. `backed_up` is set for restored
/// wallets, whose phrase the user evidently has.
pub fn save_mnemonic(mnemonic: &Mnemonic, backed_up: bool) -> Result<(), String> {
    write_private("mnemonic", &mnemonic.to_string())
        .map_err(|e| format!("could not save recovery phrase: {e}"))?;
    set_backed_up(backed_up);
    Ok(())
}

pub fn is_backed_up() -> bool {
    read("backed_up").is_some()
}

pub fn set_backed_up(backed_up: bool) {
    let result = if backed_up {
        write_private("backed_up", "1")
    } else {
        remove("backed_up")
    };
    if let Err(e) = result {
        log::warn!("could not save backup state: {e}");
    }
}

/// Whether a unilateral exit was started. Automatic renewal is paused while it runs, since
/// renewing a VTXO that is being published onchain would race the exit.
pub fn exit_started() -> bool {
    read("exit_started").is_some()
}

pub fn set_exit_started(started: bool) {
    let result = if started {
        write_private("exit_started", "1")
    } else {
        remove("exit_started")
    };
    if let Err(e) = result {
        log::warn!("could not save exit state: {e}");
    }
}

const MEMOS: &str = "memos.json";

/// The user's notes on transactions, by the id the history gives them.
pub fn load_memos() -> BTreeMap<String, String> {
    read(MEMOS)
        .and_then(|text| {
            serde_json::from_str(&text)
                .inspect_err(|e| log::warn!("could not read the memos: {e}"))
                .ok()
        })
        .unwrap_or_default()
}

pub fn save_memos(memos: &BTreeMap<String, String>) {
    let text = match serde_json::to_string(memos) {
        Ok(text) => text,
        Err(e) => return log::warn!("could not encode the memos: {e}"),
    };
    if read(MEMOS).as_deref() == Some(text.as_str()) {
        return;
    }
    if let Err(e) = write_private(MEMOS, &text) {
        log::warn!("could not save the memos: {e}");
    }
}

fn unit_id(unit: Unit) -> &'static str {
    match unit {
        Unit::Sats => "sats",
        Unit::Btc => "btc",
    }
}

/// Loads the saved settings, falling back to defaults for anything missing or unknown.
pub fn load_settings() -> Settings {
    let text = read("settings").unwrap_or_default();
    let values: std::collections::HashMap<&str, &str> = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect();
    let get = |key: &str| values.get(key).copied().filter(|v| !v.is_empty());

    let mut settings = Settings::new();
    if let Some(currency) =
        get("currency").and_then(|c| Currency::ALL.into_iter().find(|x| x.to_string() == c))
    {
        settings.currency = currency;
    }
    if let Some(unit) = get("unit").and_then(|u| {
        [Unit::Sats, Unit::Btc]
            .into_iter()
            .find(|x| unit_id(*x) == u)
    }) {
        settings.unit = unit;
    }
    // The network and its servers are compiled in, not settings.
    if let Some(relays) = get("relays") {
        let relays: Vec<String> = relays
            .split(',')
            .filter_map(crate::cassis::normalize_relay)
            .collect();
        if !relays.is_empty() {
            settings.relays = relays;
        }
    }
    settings.dark_mode = get("dark_mode") != Some("false");
    settings.identity = load_identity();
    settings
}

const IDENTITY: &str = "identity.json";

/// The identity the payment portal shows, in a file of its own: the picture is too long a line
/// for the settings.
pub fn load_identity() -> Identity {
    read(IDENTITY)
        .and_then(|text| {
            serde_json::from_str(&text)
                .inspect_err(|e| log::warn!("could not read the identity: {e}"))
                .ok()
        })
        .unwrap_or_default()
}

fn save_identity(identity: &Identity) {
    if identity.is_empty() {
        if let Err(e) = remove(IDENTITY) {
            log::warn!("could not remove the identity: {e}");
        }
        return;
    }
    let text = match serde_json::to_string(identity) {
        Ok(text) => text,
        Err(e) => return log::warn!("could not encode the identity: {e}"),
    };
    if read(IDENTITY).as_deref() == Some(text.as_str()) {
        return;
    }
    if let Err(e) = write_private(IDENTITY, &text) {
        log::warn!("could not save the identity: {e}");
    }
}

pub fn save_settings(settings: &Settings) {
    save_identity(&settings.identity);
    let text = format!(
        "currency={}\nunit={}\nrelays={}\ndark_mode={}\n",
        settings.currency,
        unit_id(settings.unit),
        settings.relays.join(","),
        settings.dark_mode,
    );
    if read("settings").as_deref() == Some(text.as_str()) {
        return;
    }
    if let Err(e) = write_private("settings", &text) {
        log::warn!("could not save settings: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_recovery_phrases() {
        let mnemonic = generate_mnemonic();
        let messy = format!(
            "  {}  ",
            mnemonic.to_string().to_uppercase().replace(' ', "   ")
        );
        assert_eq!(parse_mnemonic(&messy), Ok(mnemonic));
        assert!(parse_mnemonic("abandon abandon").is_err());
        assert!(parse_mnemonic(&"zzzz ".repeat(12)).is_err());
        assert!(parse_mnemonic(&"abandon ".repeat(12)).is_err());
    }
}
