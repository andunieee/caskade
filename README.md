<p align="center"><img src="packaging/icons/256.png" alt="Caskade" width="128"></p>

# Caskade

An [Arkade](https://arkadeos.com) wallet for desktop and Android, built with [Freya](https://github.com/marc2332/freya), that also pays with [Cassis](https://github.com/andunieee/cassis) through the [Cassis Order Protocol](https://github.com/cassiscash/cassis_order_protocol) (COP).

- **Ark**: send and receive offchain, deposit onchain through boarding, withdraw through a batch, renew coins before they expire, and exit unilaterally.
- **Cassis**: scan or paste a `cop://` address, or a web address that publishes one, on the Pay screen, which also lists the addresses whose servers can start new orders (with the name, description and icon they first gave; they can be renamed, hidden and dragged into another order). An order is a hypereffect page the merchant streams; when it sends an invoice the wallet shows its own payment screen for it, and when it offers money (a refund) the wallet makes an invoice for it. Payments show in the history next to the Ark transactions they made, with their route, the order they were paid in, named by what its server said of itself, with its description and icon (to reopen it, or to see its last screen if the server no longer has it) and the HTLC transactions that locked, claimed or took them back; the coins locked in HTLCs still waiting are on the home screen.
- **Receiving with Cassis**: the Request screen opens on a `cop://` link, as a QR code, to the wallet's own payment portal, a COP server it runs while it is open. The link either sets the amount, in sats or in fiat (turned into sats at the price of the moment the payer asks for the invoice), and the payer's wallet gets the invoice as soon as it connects, or, by default, leaves the amount to the payer, and the page only asks them for it. Such a page can show the name and picture set up in Settings, and let the payer leave a note, which is kept with the payment. The wallet keeps no record of these invoices: their metadata brings the terms back with the payment.
- **Memos**: any transaction of the history, Ark or Cassis, can get a note of your own on its details screen; the activity list shows it under the title.
- One recovery phrase covers everything: the Ark keys, the Cassis node's identity and the key Cassis HTLCs are locked to all derive from it.
- **One network per build**: a binary is compiled for Mutinynet or mainnet (or regtest), never switched from inside the app. Each network gets its own data directory, so both builds can live on one machine or phone.

<p align="center">
  <img src="docs/screenshots/home-mobile.png" alt="The wallet's home screen" width="240">
  <img src="docs/screenshots/activity-mobile.png" alt="The activity list, with memos" width="240">
  <img src="docs/screenshots/order-mobile.png" alt="A subscription renewal page sent by a merchant" width="240">
</p>

<p align="center"><img src="docs/screenshots/order-desktop.png" alt="An order page on desktop" width="760"></p>

The screenshots are drawn from made-up data by `src/shots/`: `cargo test --no-default-features --features mainnet readme_screenshots -- --ignored` draws them again.

## Install

Grab the file for your system from the [latest release](https://github.com/andunieee/caskade/releases/latest), or use the commands below, which all download the latest one. They install the **mainnet** build; replace `mainnet` with `mutinynet` in the pattern for Arkade's public signet build.

<details>
<summary>Linux</summary>

**Debian / Ubuntu**, `.deb`:
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*linux-x86_64-mainnet[^"]*\.deb')" -o /tmp/caskade.deb && sudo apt install /tmp/caskade.deb
```

**Fedora / openSUSE**, `.rpm`:
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*linux-x86_64-mainnet[^"]*\.rpm')" -o /tmp/caskade.rpm && sudo dnf install /tmp/caskade.rpm
```

**AppImage**, saves it to `~/.local/bin`:
```
mkdir -p ~/.local/bin && curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*linux-x86_64-mainnet[^"]*\.AppImage')" -o ~/.local/bin/caskade.AppImage && chmod +x ~/.local/bin/caskade.AppImage && ~/.local/bin/caskade.AppImage
```
It needs FUSE (otherwise run it with `--appimage-extract-and-run`).

**Portable** (`.tar.gz`), unpacks it to `~/.local/lib/caskade`, puts `caskade` in `~/.local/bin`:
```
mkdir -p ~/.local/lib ~/.local/bin && curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*linux-x86_64-mainnet[^"]*\.tar\.gz')" | tar -xz -C ~/.local/lib && ln -sf ~/.local/lib/caskade/bin/caskade ~/.local/bin/caskade
```

The `.deb` installs as `caskade`, the Mutinynet one as `caskade-mutinynet`, so both packages can be installed together.
</details>

<details>
<summary>Windows</summary>

**Manually**: download the `windows-x64-mainnet-setup-` `.msi` from the [releases page](https://github.com/andunieee/caskade/releases) and run it. It installs for your user (no admin rights) and adds a Start menu entry and an uninstaller.

**One-liner** (PowerShell), does the same: downloads the installer and runs it.
```
$u=(irm https://api.github.com/repos/andunieee/caskade/releases/latest).assets.browser_download_url -match 'windows-x64-mainnet-setup-v'; iwr $u -OutFile $env:TEMP\caskade-setup.msi; Start-Process $env:TEMP\caskade-setup.msi
```

**No installer** (PowerShell): downloads the `.zip` and unzips it to `%LOCALAPPDATA%`. No Start menu entry.
```
$u=((irm https://api.github.com/repos/andunieee/caskade/releases/latest).assets.browser_download_url -match 'windows-x64-mainnet-v.*\.zip$')[0]; iwr $u -OutFile $env:TEMP\caskade.zip; Expand-Archive -Force $env:TEMP\caskade.zip $env:LOCALAPPDATA; & $env:LOCALAPPDATA\caskade\caskade.exe
```

The app is unsigned, so SmartScreen shows "Windows protected your PC": More info → Run anyway.
</details>

<details>
<summary>macOS</summary>

Apple Silicon only, and the app is unsigned.

**Manually**: open the `macos-arm64-mainnet` `.dmg` and drag Caskade to Applications. On first launch right-click it and choose Open, or run `xattr -dr com.apple.quarantine /Applications/Caskade.app`.

**One-liner** (Terminal), copies the app out of the `.dmg` into `/Applications` (a download made with `curl` is not quarantined, so it opens straight away):
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*macos-arm64-mainnet[^"]*\.dmg')" -o /tmp/caskade.dmg && hdiutil attach -nobrowse -mountpoint /tmp/caskade-dmg /tmp/caskade.dmg && ditto /tmp/caskade-dmg/Caskade.app /Applications/Caskade.app; hdiutil detach /tmp/caskade-dmg
```
</details>

<details>
<summary>Android</summary>

Android 7+, on a 64-bit ARM phone.

**Zapstore**: install [Zapstore](https://zapstore.dev) and search for Caskade. It keeps the app up to date. Only the mainnet build is published there.

**Manually**: download the `.apk`, open it and allow installing from this source. The mainnet and Mutinynet APKs have different package ids, so both can be installed at once.

**With adb**, on a phone connected over `adb`:
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*android-mainnet[^"]*\.apk')" -o /tmp/caskade.apk && adb install /tmp/caskade.apk
```
</details>

## Network builds

The network is a compile-time Cargo feature, not a setting:

```sh
cargo run                                          # Mutinynet (default)
cargo run --no-default-features --features mainnet # mainnet
cargo run --no-default-features --features regtest # local regtest
```

`cargo build`, the APK and every release package take the same feature flags. The onboarding and Settings screens only display the network; they never offer to change it. A build refuses to use server URLs saved by a build for another network, and on desktop each network keeps its state separately:

- Mutinynet: `~/.local/share/caskade` (`%APPDATA%\caskade` on Windows, `~/Library/Application Support/caskade` on macOS)
- Mainnet: `~/.local/share/caskade-mainnet`
- Regtest: `~/.local/share/caskade-regtest`

Back up the recovery phrase from Settings. The phrase is stored as plain text with owner-only permissions: on Android the directory is private to the app, but the phrase is not encrypted at rest.

## Layout

```
src/
  main.rs          desktop entry point
  lib.rs           android_main + crate root
  app.rs           theme, routes, shell with a sidebar or bottom navigation
  ark.rs           the Ark wallet on ark-client, on its own tokio runtime
  wallet.rs        wallet state shared with the UI, operations, automatic renewal
  cassis/          Cassis on the wallet's own coins
    mod.rs           the node, paying an invoice, answering an invoicerequest, history
    htlc.rs          VHTLCs locked, claimed and refunded by the Ark client
    store.rs         payments as the history shows them, orders, known addresses
  storage.rs       recovery phrase, settings and transaction memo files
  frozen.rs        the last screen of an order, kept and drawn again
  shots/           the README screenshots, drawn headless from made-up data
  screens/         home, send, pay, order, receive, transaction, internals, settings, onboarding
  ui.rs            shared widgets
android/           Gradle project that wraps the Rust cdylib
packaging/         icons, Linux/Windows/macOS packages and the Zapstore publisher
```

The Ark server is a Cassis network: `arkade` for `arkade.computer`, `arkade::mutinynet` for Mutinynet, `arkade::<host>` for any other server at the root of its host. Cassis gets no wallet of its own. Paying locks a VHTLC with an offchain send from the wallet's coins, being paid claims the VHTLC into the wallet's own address, and failed payments are refunded once they expire. The VHTLCs are built with `cassis-arkade`'s helpers, so they are the ones Cassis routers expect. The node keeps its database in `cassis/<id>/wallet.redb` in the data directory, and the wallet its records of payments, orders and order addresses in `cassis/<id>/caskade.json` beside it, and the last screen of each order in `cassis/<id>/orders/`.

The page of an order is drawn by [`freya-hypereffect`](https://crates.io/crates/freya-hypereffect) and the protocol is [`freya-cop`](https://crates.io/crates/freya-cop).

## Desktop

```sh
cargo run
```

## Android

Requirements: Android SDK with API 36, NDK r26, `cargo-ndk`, and the `aarch64-linux-android` / `x86_64-linux-android` Rust targets.

```sh
export ANDROID_HOME=/path/to/android-sdk
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/26.3.11579264
cd android
./gradlew installDebug -Pnetwork=mainnet && adb shell am start -n dev.caskade.wallet/.MainActivity
```

Gradle runs `cargo ndk ... build --lib --release` from the repo root before packaging. `-Pnetwork=mainnet` selects the network; the default is `mutinynet`. `-PrustAbis=arm64-v8a,x86_64` also builds the emulator's ABI.

Local release builds use the shared key when `~/android-release/signing.properties` exists, or `android/keystore.properties` if that one is preferred. Both `debug` and `release` are signed with it, so a local debug APK can update a release one. Without a keystore the debug key is used.

Android support in Freya is still experimental. Soft keyboard input is limited, which is why Receive uses its own numeric keypad.

## Publishing

Pushing a `v*` tag runs [`.github/workflows/release.yml`](.github/workflows/release.yml), which builds every Linux, Windows, macOS and Android package for both networks, creates the GitHub release and, when the secrets below are set, publishes the mainnet APK to Zapstore ([`zapstore.yaml`](zapstore.yaml)). The tag must match the `version` in `Cargo.toml`.

The Android jobs use the same release keystore as local builds. Add these repository secrets:

| Secret | What it is |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | `base64 -w0 ~/android-release/release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | the keystore password |
| `ANDROID_KEY_ALIAS` | the key alias (`hyperb` for the shared key) |
| `ANDROID_KEY_PASSWORD` | the key password |
| `ZAPSTORE_OWNER_NSEC` | the `nsec` of the Nostr key that owns the Zapstore listing |

`ZAPSTORE_SIGN_WITH` can be used instead of `ZAPSTORE_OWNER_NSEC` with a `bunker://` URL. Without the Android secrets the APKs are signed with the runner's debug key and the Zapstore job is skipped.

## Trying Cassis

On Mutinynet, run a merchant from the Cassis repo and paste its `cop:` address on the Send screen:

```sh
cassis-wallet enable arkade::mutinynet
cassis-wallet order-demo
```
