#!/bin/bash
# Rebuild every icon form from the master. The master is only read.
# Run from the repo root: bash scripts/make-icons.sh
set -euo pipefail

M=assets/icon/fotella-master-1254.png
D=assets/icon
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT

# macOS icns (iconset is a temp dir, not kept).
S=$T/fotella.iconset
mkdir -p "$S"
for n in 16 32 128 256 512; do
  sips -z "$n" "$n" "$M" --out "$S/icon_${n}x${n}.png" >/dev/null
  sips -z $((n * 2)) $((n * 2)) "$M" --out "$S/icon_${n}x${n}@2x.png" >/dev/null
done
iconutil -c icns "$S" -o "$D/fotella.icns"

# Windows ico.
args=()
for n in 16 24 32 48 64 128 256; do
  sips -z "$n" "$n" "$M" --out "$T/ico-$n.png" >/dev/null
  args+=("$T/ico-$n.png")
done
python3 -I scripts/make-ico.py "$D/fotella.ico" "${args[@]}"

# Linux hicolor.
for n in 16 22 24 32 48 64 128 256 512; do
  mkdir -p "$D/hicolor/${n}x${n}/apps"
  sips -z "$n" "$n" "$M" --out "$D/hicolor/${n}x${n}/apps/fotella.png" >/dev/null
done
