# Caskade

An [Arkade](https://arkadeos.com) wallet for desktop and Android, built with [Freya](https://github.com/marc2332/freya), that also pays with [Cassis](https://github.com/andunieee/cassis) through the [Cassis Order Protocol](https://github.com/cassiscash/cassis_order_protocol) (COP).

- **Ark**: send and receive offchain, deposit onchain through boarding, withdraw through a batch, renew coins before they expire, and exit unilaterally.
- **Cassis**: scan or paste a `cop://` address, or a web address that publishes one, on the Send screen. An order is a hypereffect page the merchant streams; when it sends an invoice the wallet shows its own payment screen for it, and when it offers money (a refund) the wallet makes an invoice for it. Payments show in the history next to the Ark transactions they made.
- One recovery phrase covers everything: the Ark keys, the Cassis node's identity and the key Cassis HTLCs are locked to all derive from it.

## Layout

```
src/
  main.rs          desktop entry point
  lib.rs           android_main + crate root
  app.rs           theme, routes, shell with bottom navigation
  ark.rs           the Ark wallet on ark-client, on its own tokio runtime
  wallet.rs        wallet state shared with the UI, operations, automatic renewal
  cassis/          Cassis on the wallet's own coins
    mod.rs           the node, paying an invoice, answering an invoicerequest, history
    htlc.rs          VHTLCs locked, claimed and refunded by the Ark client
    store.rs         payments as the history shows them, recent orders
  storage.rs       recovery phrase and settings files
  screens/         home, send, pay, order, receive, transaction, internals, settings, onboarding
  ui.rs            shared widgets
android/           Gradle project that wraps the Rust cdylib
```

The Ark server is a Cassis network: `arkade` for `arkade.computer`, `arkade::mutinynet` for Mutinynet, `arkade::<host>` for any other server at the root of its host. Cassis gets no wallet of its own. Paying locks a VHTLC with an offchain send from the wallet's coins, being paid claims the VHTLC into the wallet's own address, and failed payments are refunded once they expire. The VHTLCs are built with `cassis-arkade`'s helpers, so they are the ones Cassis routers expect. The node keeps its database in `cassis/<id>/wallet.redb` in the data directory, and the wallet its records of payments and orders in `cassis/<id>/caskade.json` beside it.

The page of an order is drawn by [`freya-hypereffect`](https://crates.io/crates/freya-hypereffect) and the protocol is [`freya-cop`](https://crates.io/crates/freya-cop).

## Desktop

```sh
cargo run
```

Data lives in `~/.local/share/caskade` (the platform data directory). Back up the recovery phrase from Settings.

## Android

Requirements: Android SDK with API 36, NDK r26, `cargo-ndk`, and the `aarch64-linux-android` / `x86_64-linux-android` Rust targets.

```sh
export ANDROID_HOME=/path/to/android-sdk
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/26.3.11579264
cd android
./gradlew installDebug && adb shell am start -n dev.caskade.wallet/.MainActivity
```

Gradle runs `cargo ndk ... build --lib --release` from the repo root before packaging.

Android support in Freya is still experimental. Soft keyboard input is limited, which is why Receive uses its own numeric keypad.

## Trying Cassis

On Mutinynet, run a merchant from the Cassis repo and paste its `cop:` address on the Send screen:

```sh
cassis-wallet enable arkade::mutinynet
cassis-wallet order-demo
```
