#!/usr/bin/env bash
# Build Fotella-1.0.0-macos-arm64.dmg from the staged Fotella.app.
#
# Stages the dmg root (Fotella.app, the Applications symlink, FIRST-RUN-UNSIGNED.txt)
# and builds a UDZO compressed disk image reproducibly with hdiutil.
#
# Calls packaging/macos/build-app.sh first unless --app-dir points at an already
# staged bundle. Runs no git and no cargo directly. Safe to read without running.
#
# Usage:
#   bash packaging/macos/build-dmg.sh [--root <repo-root>] [--out <dir>] [--app-dir <Fotella.app>]

set -u

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
out_dir=""
app_dir=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root)    repo_root="${2:?}"; shift 2 ;;
        --out)     out_dir="${2:?}"; shift 2 ;;
        --app-dir) app_dir="${2:?}"; shift 2 ;;
        -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
        *) echo "error: unknown option: $1" >&2; exit 2 ;;
    esac
done

id_env="$repo_root/packaging/bundle-identity.env"
[ -f "$id_env" ] || { echo "error: $id_env not found" >&2; exit 2; }
# shellcheck disable=SC1090
. "$id_env"

: "${out_dir:=$repo_root/target/release-artifacts/macos}"

# Stage the app if a prebuilt bundle was not supplied.
if [ -z "$app_dir" ]; then
    bash "$repo_root/packaging/macos/build-app.sh" --root "$repo_root" --out "$out_dir"
    app_dir="$out_dir/Fotella.app"
fi
[ -d "$app_dir" ] || { echo "error: $app_dir not found" >&2; exit 2; }

# --- Stage the dmg root. ------------------------------------------------------
dmg_root="$out_dir/dmg-root"
echo "==> staging dmg root at $dmg_root"
rm -rf "$dmg_root"
mkdir -p "$dmg_root"
cp -R "$app_dir" "$dmg_root/Fotella.app"
ln -s /Applications "$dmg_root/Applications"
cp "$repo_root/packaging/FIRST-RUN-UNSIGNED.txt" "$dmg_root/FIRST-RUN-UNSIGNED.txt"

# --- Build the disk image. ----------------------------------------------------
vol_name="Fotella $FOTELLA_VERSION"
dmg_path="$out_dir/${FOTELLA_ARTIFACT_BASE}-macos-arm64.dmg"
echo "==> building $dmg_path (volume: $vol_name)"
rm -f "$dmg_path"
hdiutil create \
    -volname "$vol_name" \
    -srcfolder "$dmg_root" \
    -ov \
    -format UDZO \
    "$dmg_path"

echo "==> built $dmg_path"
