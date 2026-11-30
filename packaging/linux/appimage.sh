#!/usr/bin/env bash
# Build dist/<package>-<version>-x86_64.AppImage from the portable folder (dist/stage, see stage.sh,
# which this runs). Needs cargo, and appimagetool in PATH (or it is downloaded).
# Usage: packaging/linux/appimage.sh [mainnet|mutinynet]   -> dist/
set -euo pipefail
cd "$(dirname "$0")/../.."
network="${1:-mutinynet}"
# shellcheck source=packaging/linux/flavor.sh
source packaging/linux/flavor.sh "$network"
version="${VERSION:-$(git describe --tags --abbrev=0 | sed 's/^v//')}"
[ -x "dist/stage/$network/portable/$package/bin/caskade" ] || packaging/linux/stage.sh "$network"

app=dist/stage/$network/portable/$package
dir=$(mktemp -d)/$package.AppDir
mkdir -p "$dir/usr/lib" "$dir/usr/share/applications" "$dir/usr/share/metainfo"
cp -r "$app" "$dir/usr/lib/$package"
sed -e "s|@PACKAGE@|$package|g" \
    -e "s|@APP_ID@|$app_id|g" \
    -e "s|@NAME@|$display|g" \
    -e "s|@EXEC@|caskade|g" \
    packaging/linux/caskade.desktop.in > "$dir/usr/share/applications/$app_id.desktop"
cp "$dir/usr/share/applications/$app_id.desktop" "$dir/"
sed -e "s|@APP_ID@|$app_id|g" -e "s|@NAME@|$display|g" -e "s|@VERSION@|$version|g" \
    packaging/linux/caskade.metainfo.xml.in > "$dir/usr/share/metainfo/$app_id.metainfo.xml"
cp packaging/icons/512.png "$dir/$app_id.png"
for s in 16 24 32 48 64 128 256 512 1024; do
    mkdir -p "$dir/usr/share/icons/hicolor/${s}x${s}/apps"
    cp "packaging/icons/$s.png" "$dir/usr/share/icons/hicolor/${s}x${s}/apps/$app_id.png"
done
cat > "$dir/AppRun" <<RUN
#!/bin/sh
HERE="\$(dirname "\$(readlink -f "\$0")")"
exec "\$HERE/usr/lib/$package/bin/caskade" "\$@"
RUN
chmod +x "$dir/AppRun"

if ! command -v appimagetool >/dev/null; then
    curl -fsSL -o "${TMPDIR:-/tmp}/appimagetool" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
    chmod +x "${TMPDIR:-/tmp}/appimagetool"
    export PATH="${TMPDIR:-/tmp}:$PATH"
fi
mkdir -p dist
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 appimagetool "$dir" "dist/$package-$version-x86_64.AppImage"
