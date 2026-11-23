#!/usr/bin/env bash
# Regenerate every committed icon from the master artwork, packaging/icon.png.
# The outputs are committed, so this only needs to run when the artwork changes. Needs ImageMagick 7.
# Usage: packaging/icons.sh
set -euo pipefail
cd "$(dirname "$0")/.."
art=packaging/icon.png
out=packaging/icons
mkdir -p "$out" packaging/windows packaging/macos

# the artwork at $1 px with a rounded-square alpha mask (about the radius of a desktop launcher icon)
rounded() {
    local s=$1 r=$(( $1 * 22 / 100 ))
    magick "$art" -resize "${s}x${s}" \( +clone -alpha extract -fill black -colorize 100 -fill white \
        -draw "roundrectangle 0,0,$((s-1)),$((s-1)),$r,$r" \) -alpha off -compose CopyOpacity -composite -strip "$2"
}

# Linux hicolor theme (the packages and the menu entries use these)
for s in 16 24 32 48 64 128 256 512 1024; do rounded $s "$out/$s.png"; done

# Windows .ico (installer, exe, shortcuts)
magick "$out/16.png" "$out/24.png" "$out/32.png" "$out/48.png" "$out/64.png" "$out/128.png" "$out/256.png" packaging/windows/caskade.ico

# macOS .icns: PNGs, each behind its type and length (ImageMagick keeps only the first; iconutil is macOS-only)
python3 - "$out" packaging/macos/caskade.icns <<'PY'
import struct, sys
out, icns = sys.argv[1], sys.argv[2]
types = [("ic04", 16), ("ic05", 32), ("ic11", 32), ("ic12", 64), ("ic07", 128), ("ic13", 256),
         ("ic08", 256), ("ic14", 512), ("ic09", 512), ("ic10", 1024)]
body = b""
for kind, size in types:
    png = open(f"{out}/{size}.png", "rb").read()
    body += kind.encode() + struct.pack(">I", len(png) + 8) + png
open(icns, "wb").write(b"icns" + struct.pack(">I", len(body) + 8) + body)
PY
