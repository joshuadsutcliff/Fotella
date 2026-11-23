#!/usr/bin/env bash
# Stage Fotella.app for macOS (Apple silicon, aarch64-apple-darwin).
#
# Responsibilities:
#   1. Build the release binaries via scripts/build-app.sh --release, unless
#      --skip-build is given (then already-built binaries are consumed and the
#      script fails closed if they are missing).
#   2. Assemble Fotella.app/Contents/{MacOS,Resources,Info.plist}.
#   3. Read the LC_BUILD_VERSION minos from BOTH binaries (higher wins, both are
#      printed) and substitute it with @APP_ID@ and @VERSION@ into Info.plist.
#   4. Sign inside-out with plain ad-hoc signatures (codesign --force --sign -,
#      NO --options runtime in the shipped recipe; Fable/Astra ruling 22).
#   5. Verify the signature in the ship-gate form (--strict) and the layout form
#      (--deep --strict); both must pass.
#
# --signed stages the bundle for a Developer ID signed and notarized release:
# Contents/Resources/Licenses carries FIRST-RUN.txt in place of
# FIRST-RUN-UNSIGNED.txt. The script still signs ad-hoc; the release job
# re-signs with the Developer ID identity afterwards, and build-dmg.sh --signed
# refuses a bundle without a Developer ID Application authority and the runtime flag.
#
# The hardened-runtime probe is a separate script: probe-hardened-runtime.sh.
# Binaries come from ${CARGO_TARGET_DIR:-<repo>/target}/release. Default output
# is <that target dir>/release-artifacts/macos. Runs no git, no direct cargo.
#
# Usage:
#   bash packaging/macos/build-app.sh [--root <repo-root>] [--out <dir>] [--skip-build] [--signed]

set -euo pipefail

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
out_dir=""
skip_build=0
signed=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root) repo_root="${2:?}"; shift 2 ;;
        --out)  out_dir="${2:?}"; shift 2 ;;
        --skip-build) skip_build=1; shift ;;
        --signed) signed=1; shift ;;
        -h|--help) sed -n '2,28p' "$0"; exit 0 ;;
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
app_dir="$out_dir/Fotella.app"
contents="$app_dir/Contents"
macos_dir="$contents/MacOS"
res_dir="$contents/Resources"
lic_dir="$res_dir/Licenses"

# --- 1. Build (delegated) or consume. -----------------------------------------
if [ "$skip_build" -eq 0 ]; then
    echo "==> building release binaries via scripts/build-app.sh --release"
    bash "$repo_root/scripts/build-app.sh" --release
else
    echo "==> --skip-build: consuming binaries from $target_dir/release"
fi

bin_src="$target_dir/release/$FOTELLA_BIN_NAME"
worker_src="$target_dir/release/$FOTELLA_WORKER_NAME"
for f in "$bin_src" "$worker_src"; do
    [ -f "$f" ] || { echo "error: built binary missing: $f" >&2; exit 2; }
done

# --- Architecture assertion: arm64 only. --------------------------------------
for f in "$bin_src" "$worker_src"; do
    archs="$(lipo -archs "$f")"
    if [ "$archs" != "arm64" ]; then
        echo "error: $f archs are '$archs', expected exactly 'arm64'" >&2
        exit 2
    fi
done
echo "==> both binaries are arm64-only"

read_minos() {
    otool -l "$1" | awk '/LC_BUILD_VERSION/{found=1} found && $1=="minos"{print $2; exit}'
}
minos_app="$(read_minos "$bin_src")"
minos_worker="$(read_minos "$worker_src")"
if [ -z "$minos_app" ] || [ -z "$minos_worker" ]; then
    echo "error: could not read LC_BUILD_VERSION minos (fotella='$minos_app' worker='$minos_worker')" >&2
    exit 2
fi
echo "==> minos: fotella=$minos_app fotella-raw-worker=$minos_worker"
minos="$(printf '%s\n%s\n' "$minos_app" "$minos_worker" | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)"
echo "==> emitted macOS minos floor (higher of the two): $minos"

# --- 2. Assemble the bundle tree. ---------------------------------------------
echo "==> staging $app_dir"
rm -rf "$app_dir"
mkdir -p "$macos_dir" "$res_dir" "$lic_dir"
cp "$bin_src" "$macos_dir/fotella"
cp "$worker_src" "$macos_dir/fotella-raw-worker"
cp "$repo_root/assets/icon/fotella.icns" "$res_dir/fotella.icns"

# The eight canonical notices (layout note section 3, KL-7): "<source>|<name>".
# The first-run notice follows the build variant: the unsigned text for an
# ad-hoc build, FIRST-RUN.txt for a Developer ID signed build (--signed).
notice_src="$repo_root/packaging/licenses"
if [ "$signed" -eq 1 ]; then
    first_run="FIRST-RUN.txt"
else
    first_run="FIRST-RUN-UNSIGNED.txt"
fi
notices=(
    "$repo_root/LICENSE-MIT|LICENSE-MIT"
    "$repo_root/LICENSE-APACHE|LICENSE-APACHE"
    "$repo_root/THIRD-PARTY-NOTICES.md|THIRD-PARTY-NOTICES.md"
    "$notice_src/THIRD-PARTY-CRATE-NOTICES.txt|THIRD-PARTY-CRATE-NOTICES.txt"
    "$notice_src/LICENSE-LGPL-2.1.txt|LICENSE-LGPL-2.1.txt"
    "$notice_src/RAWLER-SOURCE-OFFER.txt|RAWLER-SOURCE-OFFER.txt"
    "$notice_src/LICENSE-Liberation-OFL-1.1.txt|LICENSE-Liberation-OFL-1.1.txt"
    "$repo_root/packaging/$first_run|$first_run"
)
for entry in "${notices[@]}"; do
    src="${entry%%|*}"; name="${entry##*|}"
    [ -f "$src" ] || { echo "error: notice source missing: $src" >&2; exit 2; }
    cp "$src" "$lic_dir/$name"
    cmp -s "$src" "$lic_dir/$name" || { echo "error: notice not byte-identical: $name" >&2; exit 2; }
done
count="$(find "$lic_dir" -type f | wc -l | tr -d ' ')"
[ "$count" = "8" ] || { echo "error: expected exactly 8 notices in $lic_dir, found $count" >&2; exit 2; }
echo "==> 8/8 notices copied and byte-identical (first-run notice: $first_run)"

# --- 3. Render Info.plist. ----------------------------------------------------
sed -e "s|@APP_ID@|$FOTELLA_APP_ID|g" \
    -e "s|@VERSION@|$FOTELLA_VERSION|g" \
    -e "s|@MACOS_MIN_VERSION@|$minos|g" \
    "$repo_root/packaging/macos/Info.plist.in" > "$contents/Info.plist"
if grep -q '@[A-Z_]*@' "$contents/Info.plist"; then
    echo "error: unsubstituted token left in Info.plist" >&2; exit 2
fi
if grep -q CFBundleDocumentTypes "$contents/Info.plist"; then
    echo "error: CFBundleDocumentTypes must not be present" >&2; exit 2
fi
plutil -lint "$contents/Info.plist"

# --- 4. Shipped recipe: inside-out plain ad-hoc signing, NO --options runtime. -
echo "==> ad-hoc signing (shipped recipe: codesign --force --sign -, no runtime)"
codesign --force --sign - "$macos_dir/fotella-raw-worker"
codesign --force --sign - "$macos_dir/fotella"
codesign --force --sign - "$app_dir"

# --- 5. Verification: ship-gate form and layout form; both must pass. ---------
codesign --verify --strict --verbose=2 "$app_dir"
codesign --verify --deep --strict --verbose=2 "$app_dir"
echo "==> codesign verify (strict) and (deep strict) passed"

echo "==> staged $app_dir"
