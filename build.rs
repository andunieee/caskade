//! The version comes from the git tag, never from the manifest: `CASKADE_VERSION` is what the app
//! shows and sends as its user agent, and it matches the version the packaging scripts use. A build
//! outside a repository (or without tags) falls back to `0.0.0`.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/refs/tags");
    println!("cargo:rerun-if-changed=.git/packed-refs");

    let version = Command::new("git")
        .args(["describe", "--tags", "--abbrev=0"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|version| version.trim().to_owned())
        .filter(|version| !version.is_empty())
        .map(|version| version.strip_prefix('v').unwrap_or(&version).to_owned())
        .unwrap_or_else(|| "0.0.0".to_owned());

    println!("cargo:rustc-env=CASKADE_VERSION={version}");
}
