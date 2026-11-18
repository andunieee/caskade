//! Files kept in the app data directory: the recovery phrase and the selected network.
//!
//! The recovery phrase is stored as plain text with owner-only permissions. On Android
//! the directory is private to the app, but the phrase is not encrypted at rest.

use std::{
    fs,
    io,
    path::PathBuf,
    sync::OnceLock,
};

use bip39::Mnemonic;
use rand::RngCore;

use crate::state::Network;

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Overrides the default data directory. Android passes its internal files dir.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn set_data_dir(path: PathBuf) {
    let _ = DATA_DIR.set(path);
}

fn data_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(default_data_dir)
}

#[cfg(not(target_os = "android"))]
fn default_data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("caskade")
}

#[cfg(target_os = "android")]
fn default_data_dir() -> PathBuf {
    PathBuf::from(".")
}

fn write_private(name: &str, contents: &str) -> io::Result<()> {
    use std::io::Write;

    fs::create_dir_all(data_dir())?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(data_dir().join(name))?.write_all(contents.as_bytes())
}

fn read(name: &str) -> Option<String> {
    fs::read_to_string(data_dir().join(name)).ok()
}

/// Loads the recovery phrase, creating and saving a new one on first launch.
pub fn load_or_create_mnemonic() -> Result<Mnemonic, String> {
    if let Some(words) = read("mnemonic") {
        return Mnemonic::parse_normalized(words.trim())
            .map_err(|e| format!("stored recovery phrase is invalid: {e}"));
    }

    let mut entropy = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut entropy);
    let mnemonic = Mnemonic::from_entropy(&entropy).map_err(|e| e.to_string())?;
    write_private("mnemonic", &mnemonic.to_string())
        .map_err(|e| format!("could not save recovery phrase: {e}"))?;
    Ok(mnemonic)
}

/// Deletes the recovery phrase. The next connection generates a fresh wallet.
pub fn wipe() -> io::Result<()> {
    match fs::remove_file(data_dir().join("mnemonic")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub fn load_network() -> Network {
    read("network")
        .and_then(|name| Network::ALL.into_iter().find(|n| n.id() == name.trim()))
        .unwrap_or_default()
}

pub fn save_network(network: Network) {
    if let Err(e) = write_private("network", network.id()) {
        log::warn!("could not save network: {e}");
    }
}
