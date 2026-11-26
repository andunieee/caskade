#!/usr/bin/env bash
# Regenerate every committed icon from the master artwork, packaging/icon.png.
# The artwork's own blue is too close to the brand purple to read against it, so the house and the
# cliff are recoloured deep indigo and the water brand purple, on a light paper background.
# The outputs are committed, so this only needs to run when the artwork changes. Needs ImageMagick 7.
# Usage: packaging/icons.sh
set -euo pipefail
cd "$(dirname "$0")/.."
art=packaging/icon.png
paper="#F7F4EF"
deep="#2E1B6B"
accent="#6D4EE9"
out=packaging/icons
res=android/app/src/main/res
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

mkdir -p "$out" packaging/windows packaging/macos
for density in mdpi hdpi xhdpi xxhdpi xxxhdpi; do mkdir -p "$res/mipmap-$density"; done

# Where the artwork is water rather than house or cliff. Its blue has more blue over red; the mask is
# feathered over the edge so the recoloured bands keep their antialiasing.
mark="$tmp/mark.png"
magick "$art" -alpha off -fx 'max(0, min(1, ((b-r)-0.09)/0.20))' "$tmp/water.png"
magick "$art" -channel RGB -fill "$deep" -colorize 100 +channel "$tmp/deep.png"
magick "$art" -channel RGB -fill "$accent" -colorize 100 +channel "$tmp/accent.png"
magick "$art" -alpha extract "$tmp/alpha.png"
magick "$tmp/water.png" "$tmp/alpha.png" -compose Multiply -composite "$tmp/water-alpha.png"
magick "$tmp/accent.png" "$tmp/water-alpha.png" -alpha off -compose CopyOpacity -composite "$tmp/accent-alpha.png"
magick "$tmp/deep.png" "$tmp/accent-alpha.png" -compose Over -composite -strip "$mark"

# The recoloured artwork, trimmed and centred on the paper colour at 82% of the square, opaque.
flat="$tmp/flat.png"
magick "$mark" -trim +repage -resize '820x820' -background "$paper" -gravity center -extent 1000x1000 -strip "$flat"

# the master at $1 px with a rounded-square alpha mask (about the radius of a desktop launcher icon)
rounded() {
    local s=$1 r=$(( $1 * 22 / 100 ))
    magick "$flat" -resize "${s}x${s}" \( +clone -alpha extract -fill black -colorize 100 -fill white \
        -draw "roundrectangle 0,0,$((s-1)),$((s-1)),$r,$r" \) -alpha off -compose CopyOpacity -composite -strip "$2"
}

# the master at $1 px with a circular alpha mask
circle() {
    local s=$1
    magick "$flat" -resize "${s}x${s}" \( +clone -alpha extract -fill black -colorize 100 -fill white \
        -draw "circle $((s / 2)),$((s / 2)) $((s / 2)),0" \) -alpha off -compose CopyOpacity -composite -strip "$2"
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

# Android launcher icons: legacy (pre-8.0) rounded and round icons, the adaptive icon's foreground
# layers (the background colour is drawable/ic_launcher_background.xml), and the Play Store listing.
sed -i "s|android:fillColor=\"#[0-9A-Fa-f]*\"|android:fillColor=\"$paper\"|" \
    "$res/drawable/ic_launcher_background.xml"
legacy=(48 72 96 144 192)
adaptive=(108 162 216 324 432)
densities=(mdpi hdpi xhdpi xxhdpi xxxhdpi)
for i in "${!densities[@]}"; do
    density=${densities[$i]}
    rounded "${legacy[$i]}" "$tmp/launcher.png"
    magick "$tmp/launcher.png" -quality 90 "$res/mipmap-$density/ic_launcher.webp"
    circle "${legacy[$i]}" "$tmp/launcher.png"
    magick "$tmp/launcher.png" -quality 90 "$res/mipmap-$density/ic_launcher_round.webp"

    # The foreground is drawn on all 108dp of the adaptive icon; keep it inside the mask.
    s=${adaptive[$i]}
    content=$(( s * 62 / 100 ))
    magick "$mark" -trim +repage -resize "${content}x${content}" -background none -gravity center -extent "${s}x${s}" -strip \
        "$res/mipmap-$density/ic_launcher_foreground.png"
done

# The Play Store shows the icon as a plain 512px square and applies its own mask.
magick "$flat" -resize 512x512 -strip android/app/src/main/ic_launcher-playstore.png
