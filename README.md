<p align="center"><img src="packaging/icons/256.png" alt="Caskade" width="128"></p>

# Caskade

A Bitcoin wallet for [Arkade](https://arkadeos.com) and [Cassis](https://github.com/andunieee/cassis) on desktop and Android.

<p align="center">
  <img src="docs/screenshots/home-mobile.png" alt="Home screen on mobile" width="190">
  <img src="docs/screenshots/pay-mobile.png" alt="Send screen on mobile" width="190">
  <img src="docs/screenshots/activity-mobile.png" alt="Activity screen on mobile" width="190">
  <img src="docs/screenshots/order-mobile.png" alt="Order screen on mobile" width="190">
</p>

## Features

- **Arkade**: send and receive offchain, board from onchain, withdraw in a batch, renew virtual outputs before expiry, or exit unilaterally.
- **Cassis & COP**: scan, paste or tap a `cop://` link (or scan or paste a domain that publishes one) to open an interactive [Cassis Order Protocol](https://github.com/cassiscash/cassis_order_protocol) session streamed by the merchant. The wallet handles invoices and refunds directly inside the order flow, saves the last screen of each order for offline viewing, and keeps reusable merchants on the Pay screen so you can rename, reorder, or hide them.
- **Receive**: share a bare Arkade address, or share a `cop://` QR code served directly by the wallet while it's open. Request a fixed amount in sats or fiat (converted at payment time), or let the payer choose the amount, see your name and avatar, and attach a note.
- **Activity & notes**: full history of Arkade transactions and Cassis payments with merchant names, icons, payment routes, and underlying HTLCs, plus personal memos on any transaction.
- **Single seed**: one 12-word recovery phrase derives your Arkade keys, Cassis node identity, and HTLC keys.

<p align="center">
  <img src="docs/screenshots/home-desktop.png" alt="Home screen on desktop" width="390">
  <img src="docs/screenshots/order-desktop.png" alt="Order screen on desktop" width="390">
</p>
<p align="center">
  <img src="docs/screenshots/pay-desktop.png" alt="Send screen on desktop" width="390">
  <img src="docs/screenshots/activity-desktop.png" alt="Activity screen on desktop" width="390">
</p>

## Install

Download an installer from the [latest release](https://github.com/andunieee/caskade/releases/latest) or use the commands below.

Mainnet and Mutinynet are shipped as separate apps with separate data directories on Linux and Android, so both can be installed side by side. Windows and macOS builds are mainnet only. The commands below install **mainnet**; on Linux replace `mainnet` with `mutinynet` for Arkade's Mutinynet deployment.

<details>
<summary>Linux</summary>

**Debian / Ubuntu** (`.deb`):
```sh
curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*linux-x86_64-mainnet[^"]*\.deb')" -o /tmp/caskade.deb && sudo apt install /tmp/caskade.deb
```

**Fedora / openSUSE** (`.rpm`):
```sh
curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*linux-x86_64-mainnet[^"]*\.rpm')" -o /tmp/caskade.rpm && sudo dnf install /tmp/caskade.rpm
```

**AppImage** (installed to `~/.local/bin`):
```sh
mkdir -p ~/.local/bin && curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*linux-x86_64-mainnet[^"]*\.AppImage')" -o ~/.local/bin/caskade.AppImage && chmod +x ~/.local/bin/caskade.AppImage && ~/.local/bin/caskade.AppImage
```
Requires FUSE, or pass `--appimage-extract-and-run`.

**Tarball** (`.tar.gz`, unpacked to `~/.local/lib/caskade` and linked in `~/.local/bin`):
```sh
mkdir -p ~/.local/lib ~/.local/bin && curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*linux-x86_64-mainnet[^"]*\.tar\.gz')" | tar -xz -C ~/.local/lib && ln -sf ~/.local/lib/caskade/bin/caskade ~/.local/bin/caskade
```
</details>

<details>
<summary>Windows</summary>

**Installer** (`.msi`): download `windows-x64-mainnet-setup-*.msi` from the [releases page](https://github.com/andunieee/caskade/releases/latest) and run it, or run in PowerShell:
```powershell
$u=(irm https://api.github.com/repos/andunieee/caskade/releases/latest).assets.browser_download_url -match 'windows-x64-mainnet-setup-v'; iwr $u -OutFile $env:TEMP\caskade-setup.msi; Start-Process $env:TEMP\caskade-setup.msi
```

**Portable** (`.zip`, extracted to `%LOCALAPPDATA%\caskade`):
```powershell
$u=((irm https://api.github.com/repos/andunieee/caskade/releases/latest).assets.browser_download_url -match 'windows-x64-mainnet-v.*\.zip$')[0]; iwr $u -OutFile $env:TEMP\caskade.zip; Expand-Archive -Force $env:TEMP\caskade.zip $env:LOCALAPPDATA; & $env:LOCALAPPDATA\caskade\caskade.exe
```

Builds are unsigned; if SmartScreen prompts, click **More info → Run anyway**.
</details>

<details>
<summary>macOS (Apple Silicon)</summary>

**Manual**: open the `macos-arm64-mainnet` `.dmg` and drag **Caskade** to **Applications**. Because the app is unsigned, right-click and choose **Open** on first launch (or run `xattr -dr com.apple.quarantine /Applications/Caskade.app`).

**Terminal**:
```sh
curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*macos-arm64-mainnet[^"]*\.dmg')" -o /tmp/caskade.dmg && hdiutil attach -nobrowse -mountpoint /tmp/caskade-dmg /tmp/caskade.dmg && ditto /tmp/caskade-dmg/Caskade.app /Applications/Caskade.app; hdiutil detach /tmp/caskade-dmg
```
</details>

<details>
<summary>Android</summary>

Requires Android 7+ on 64-bit ARM.

- **Zapstore**: install [Zapstore](https://zapstore.dev) and search for **Caskade** (mainnet only).
- **APK**: download the `android-mainnet` `.apk` from the [latest release](https://github.com/andunieee/caskade/releases/latest) and open it on your phone.
- **ADB**:
  ```sh
  curl -fL "$(curl -s https://api.github.com/repos/andunieee/caskade/releases/latest | grep -o 'https://[^"]*android-mainnet[^"]*\.apk')" -o /tmp/caskade.apk && adb install /tmp/caskade.apk
  ```
</details>
