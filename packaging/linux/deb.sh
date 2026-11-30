#!/usr/bin/env bash
# Build dist/<package>_<version>_amd64.deb from dist/stage/<network>/root (run
# packaging/linux/stage.sh <network> first). Needs dpkg-deb.
# Usage: packaging/linux/deb.sh [mainnet|mutinynet]
set -euo pipefail
cd "$(dirname "$0")/../.."
network="${1:-mutinynet}"
# shellcheck source=packaging/linux/flavor.sh
source packaging/linux/flavor.sh "$network"
version="${VERSION:-$(git describe --tags --abbrev=0 | sed 's/^v//')}"
[ -d "dist/stage/$network/root" ] || packaging/linux/stage.sh "$network"

dir=$(mktemp -d)/$package
cp -a "dist/stage/$network/root" "$dir"
mkdir -p "$dir/DEBIAN"
cat > "$dir/DEBIAN/control" <<CONTROL
Package: $package
Version: $version
Architecture: amd64
Maintainer: andunie <andunie@cassis.cash>
Installed-Size: $(du -sk "$dir" | cut -f1)
Depends: libc6 (>= 2.35), libstdc++6, libgcc-s1, libssl3, libfontconfig1, libfreetype6, libegl1, libgl1, libxkbcommon0
Recommends: libwayland-client0, libwayland-egl1, libx11-xcb1, libxcursor1, libxi6, libxrandr2
Section: net
Priority: optional
Homepage: https://github.com/andunieee/caskade
Description: Bitcoin wallet for Ark and Cassis ($display)
CONTROL
cat > "$dir/DEBIAN/postinst" <<'SCRIPT'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/share/applications || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t /usr/share/icons/hicolor || true
SCRIPT
chmod 755 "$dir/DEBIAN/postinst"
cp "$dir/DEBIAN/postinst" "$dir/DEBIAN/postrm"
mkdir -p dist
dpkg-deb --root-owner-group --build "$dir" "dist/${package}_${version}_amd64.deb"
