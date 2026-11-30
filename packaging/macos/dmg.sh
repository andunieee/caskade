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
version="${VERSION:-$(git describe --tags --abbrev=0 | sed 's/^v//')}"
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
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>$bundle_id.cop</string>
            <key>CFBundleURLSchemes</key><array><string>cop</string></array>
        </dict>
    </array>
</dict>
</plist>
PLIST

# hdiutil's -srcfolder auto-sizing intermittently under-sizes the temporary image on CI and fails
# with "No space left on device", so make an explicitly sized read-write image, fill it, and
# compress that.
staging=$(mktemp -d)
mkdir -p "$staging/mnt"
cleanup() {
    hdiutil detach "$staging/mnt" -quiet 2>/dev/null || true
    rm -rf "$staging"
}
trap cleanup EXIT
hdiutil create -quiet -size 512m -fs HFS+ -volname "$display" "$staging/caskade.dmg"
hdiutil attach -quiet -nobrowse -readwrite -mountpoint "$staging/mnt" "$staging/caskade.dmg"
cp -a "$app" "$staging/mnt/"
ln -s /Applications "$staging/mnt/Applications"
hdiutil detach -quiet "$staging/mnt"
mkdir -p dist
rm -f "dist/caskade-$network-$version.dmg"
hdiutil convert -quiet "$staging/caskade.dmg" -format UDZO -o "dist/caskade-$network-$version.dmg"
