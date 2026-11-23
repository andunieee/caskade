#!/usr/bin/env bash
# Build the release app as dist/<app>.app, and dist/caskade-<network>-<version>.dmg with it (and a
# link to /Applications to drag it to). On macOS, with the Xcode command line tools.
# Usage: packaging/macos/dmg.sh [mainnet|mutinynet]
set -euo pipefail
cd "$(dirname "$0")/../.."
network="${1:-mutinynet}"
case "$network" in
    mainnet)
        display="Caskade"
        bundle_id=dev.caskade.wallet
        features=(--no-default-features --features mainnet)
        ;;
    mutinynet)
        display="Caskade Mutinynet"
        bundle_id=dev.caskade.wallet.mutinynet
        features=(--features mutinynet)
        ;;
    *)
        echo "network must be mainnet or mutinynet, not \"$network\"" >&2
        exit 1
        ;;
esac
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
# macOS versions need a major of at least 1
IFS=. read -r major minor patch <<<"$version"
bundle_version="$(( major < 1 ? 1 : major )).$minor.$patch"
cargo build --release --locked --bin caskade "${features[@]}"
target=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import sys,json; print(json.load(sys.stdin)["target_directory"])')

app="dist/$display.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$target/release/caskade" "$app/Contents/MacOS/caskade"
cp packaging/macos/caskade.icns "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>$display</string>
    <key>CFBundleDisplayName</key><string>$display</string>
    <key>CFBundleIdentifier</key><string>$bundle_id</string>
    <key>CFBundleExecutable</key><string>caskade</string>
    <key>CFBundleIconFile</key><string>caskade.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>$bundle_version</string>
    <key>CFBundleShortVersionString</key><string>$bundle_version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.finance</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

dir=$(mktemp -d)
cp -a "$app" "$dir/"
ln -s /Applications "$dir/Applications"
mkdir -p dist
rm -f "dist/caskade-$network-$version.dmg"
hdiutil create -volname "$display" -srcfolder "$dir" -ov -format UDZO "dist/caskade-$network-$version.dmg"
