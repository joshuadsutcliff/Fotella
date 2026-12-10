#!/usr/bin/env bash
# Build Fotella-1.0.0-macos-arm64.dmg from the staged Fotella.app.
#
# Stages the dmg root (Fotella.app, the Applications symlink, FIRST-RUN-UNSIGNED.txt or, with --signed, FIRST-RUN.txt)
# and builds a UDZO compressed disk image with hdiutil (layout note section 3.1),
# then runs hdiutil verify and prints sha256 and byte size.
#
# Calls packaging/macos/build-app.sh first unless --app-dir points at an already
# staged bundle. --skip-build is passed through to build-app.sh. Runs no git and
# no cargo directly. Output defaults to ${CARGO_TARGET_DIR:-<repo>/target}/release-artifacts/macos.
#
# Usage:
#   bash packaging/macos/build-dmg.sh [--root <repo-root>] [--out <dir>] [--app-dir <Fotella.app>] [--skip-build] [--signed]
#   --signed ships FIRST-RUN.txt instead of FIRST-RUN-UNSIGNED.txt (Developer ID signed and notarized app).

set -euo pipefail

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
out_dir=""
app_dir=""
skip_build=0
signed=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root)    repo_root="${2:?}"; shift 2 ;;
        --out)     out_dir="${2:?}"; shift 2 ;;
        --app-dir) app_dir="${2:?}"; shift 2 ;;
        --skip-build) skip_build=1; shift ;;
        --signed)  signed=1; shift ;;
        -h|--help) sed -n '2,14p' "$0"; exit 0 ;;
        *) echo "error: unknown option: $1" >&2; exit 2 ;;
    esac
done

id_env="$repo_root/packaging/bundle-identity.env"
[ -f "$id_env" ] || { echo "error: $id_env not found" >&2; exit 2; }
# shellcheck disable=SC1091
. "$(dirname "$0")/load-identity.sh"
load_identity "$id_env"

target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
: "${out_dir:=$target_dir/release-artifacts/macos}"

if [ -z "$app_dir" ]; then
    args=(--root "$repo_root" --out "$out_dir")
    [ "$skip_build" -eq 1 ] && args+=(--skip-build)
    [ "$signed" -eq 1 ] && args+=(--signed)
    bash "$repo_root/packaging/macos/build-app.sh" "${args[@]}"
    app_dir="$out_dir/Fotella.app"
fi
[ -d "$app_dir" ] || { echo "error: $app_dir not found" >&2; exit 2; }

# The bundle's first-run notice must match the dmg variant (build-app.sh --signed).
lic="$app_dir/Contents/Resources/Licenses"
if [ "$signed" -eq 1 ]; then
    want="FIRST-RUN.txt"; other="FIRST-RUN-UNSIGNED.txt"
else
    want="FIRST-RUN-UNSIGNED.txt"; other="FIRST-RUN.txt"
fi
[ -f "$lic/$want" ] || { echo "error: $lic/$want missing; stage the app with the matching build-app.sh variant" >&2; exit 2; }
[ ! -e "$lic/$other" ] || { echo "error: $lic/$other must not ship in this variant" >&2; exit 2; }

# The signed variant ships only a Developer ID signed bundle with the hardened runtime.
# build-app.sh signs ad-hoc; the release job re-signs before it calls this script.
if [ "$signed" -eq 1 ]; then
    dv="$(codesign -dv --verbose=4 "$app_dir" 2>&1)" || { echo "error: codesign -dv failed on $app_dir" >&2; exit 2; }
    printf '%s\n' "$dv" | grep -q '^Authority=Developer ID Application:' \
        || { echo "error: --signed needs a Developer ID Application signature on $app_dir (found ad-hoc or none)" >&2; exit 2; }
    printf '%s\n' "$dv" | grep -q '^Signature=adhoc$' \
        && { echo "error: --signed refuses an ad-hoc signature on $app_dir" >&2; exit 2; }
    dv_flags="$(printf '%s\n' "$dv" | awk '/^CodeDirectory/{for(i=1;i<=NF;i++) if($i ~ /^flags=/) print $i}')"
    case "$dv_flags" in *runtime*) ;; *) echo "error: --signed needs the hardened runtime flag on $app_dir (flags: ${dv_flags:-none})" >&2; exit 2 ;; esac
    # A self-signed cert can carry the Developer ID name. Require Apple's Developer ID chain:
    # leaf has the Developer ID Application OID (1.2.840.113635.100.6.1.13), the issuer is the
    # Developer ID CA (1.2.840.113635.100.6.2.6), and the chain anchors in Apple's root.
    # Requirement text: Apple's Code Signing Requirement Language (Code Signing Guide) with the
    # Developer ID OIDs Apple documents in "Technical Note TN2206: macOS Code Signing In Depth".
    dev_id_req='anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate 1[field.1.2.840.113635.100.6.2.6] exists'
    codesign --verify --strict --deep -R="$dev_id_req" "$app_dir" \
        || { echo "error: --signed needs a certificate chained to Apple's Developer ID CA on $app_dir" >&2; exit 2; }
    [ -n "${APPLE_TEAM_ID:-}" ] \
        || { echo "error: --signed needs APPLE_TEAM_ID set to the expected Developer ID Team ID (it is unset or empty)" >&2; exit 2; }
    team="$(printf '%s\n' "$dv" | sed -n 's/^TeamIdentifier=//p' | head -1)"
    [ "$team" = "$APPLE_TEAM_ID" ] \
        || { echo "error: --signed needs Team ID $APPLE_TEAM_ID on $app_dir (found ${team:-none})" >&2; exit 2; }
fi

# --- Stage the dmg root. ------------------------------------------------------
dmg_root="$out_dir/dmg-root"
echo "==> staging dmg root at $dmg_root"
rm -rf "$dmg_root"
mkdir -p "$dmg_root"
ditto "$app_dir" "$dmg_root/Fotella.app"
ln -s /Applications "$dmg_root/Applications"
if [ "$signed" -eq 1 ]; then
    cp "$repo_root/packaging/FIRST-RUN.txt" "$dmg_root/FIRST-RUN.txt"
else
    cp "$repo_root/packaging/FIRST-RUN-UNSIGNED.txt" "$dmg_root/FIRST-RUN-UNSIGNED.txt"
fi
codesign --verify --strict --verbose=2 "$dmg_root/Fotella.app"

# --- Build the disk image. ----------------------------------------------------
vol_name="$FOTELLA_DISPLAY_NAME $FOTELLA_VERSION"
dmg_path="$out_dir/${FOTELLA_DISPLAY_NAME}-Mac-Apple-Silicon-${FOTELLA_VERSION}.dmg"
echo "==> building $dmg_path (volume: $vol_name)"
rm -f "$dmg_path"
hdiutil create \
    -volname "$vol_name" \
    -srcfolder "$dmg_root" \
    -ov \
    -format UDZO \
    "$dmg_path"

hdiutil verify "$dmg_path"
echo "dmg: $dmg_path"
echo "sha256: $(shasum -a 256 "$dmg_path" | awk '{print $1}')"
echo "bytes: $(wc -c < "$dmg_path" | tr -d ' ')"
echo "==> built $dmg_path"

# --- In-app update payload: tar.gz holding the top-level Fotella.app. ---------
tgz_path="$out_dir/${FOTELLA_DISPLAY_NAME}-Mac-Apple-Silicon-Portable-${FOTELLA_VERSION}.tar.gz"
echo "==> building $tgz_path"
rm -f "$tgz_path"
COPYFILE_DISABLE=1 tar -czf "$tgz_path" -C "$dmg_root" Fotella.app
echo "tar.gz: $tgz_path"
