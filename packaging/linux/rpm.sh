#!/usr/bin/env bash
# Build dist/<package>-<version>-1.x86_64.rpm from dist/stage/<network>/root (run
# packaging/linux/stage.sh <network> first). Needs rpmbuild.
# Usage: packaging/linux/rpm.sh [mainnet|mutinynet]
set -euo pipefail
cd "$(dirname "$0")/../.."
network="${1:-mutinynet}"
# shellcheck source=packaging/linux/flavor.sh
source packaging/linux/flavor.sh "$network"
version="${VERSION:-$(git describe --tags --abbrev=0 | sed 's/^v//')}"
[ -d "dist/stage/$network/root" ] || packaging/linux/stage.sh "$network"

top=$(mktemp -d)
root=$(realpath "dist/stage/$network/root")
cat > "$top/$package.spec" <<SPEC
Name: $package
Version: $version
Release: 1
Summary: Bitcoin wallet for Ark and Cassis ($display)
License: MIT OR Apache-2.0
URL: https://github.com/andunieee/caskade
Requires: libxkbcommon
Requires: (openssl-libs or libopenssl3)
%define _build_id_links none
%define __strip /bin/true
%description
Caskade is an Arkade wallet for desktop and Android that also pays with Cassis.
%install
cp -a $root/. %{buildroot}/
%post
command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/share/applications || true
%postun
command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/share/applications || true
%files
/opt/$package
/usr/bin/$package
/usr/share/applications/$app_id.desktop
/usr/share/metainfo/$app_id.metainfo.xml
/usr/share/icons/hicolor/*/apps/$app_id.png
SPEC
rpmbuild --define "_topdir $top" -bb "$top/$package.spec"
mkdir -p dist
cp "$top"/RPMS/x86_64/*.rpm dist/
