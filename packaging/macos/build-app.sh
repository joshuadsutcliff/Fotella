#!/usr/bin/env bash
# Stage Fotella.app for macOS (Apple silicon, aarch64-apple-darwin).
#
# Responsibilities:
#   1. Build the release binaries via scripts/build-app.sh --release (does NOT
#      re-implement the cargo build lines; the existing entry owns that).
#   2. Assemble Fotella.app/Contents/{MacOS,Resources,Info.plist}.
#   3. Read the emitted LC_BUILD_VERSION minos from the built fotella binary and
#      substitute it (with @APP_ID@ and @VERSION@) into Info.plist.
#   4. Sign inside-out with plain ad-hoc signatures (codesign --force --sign -,
#      NO --options runtime in the shipped recipe; Fable/Astra ruling 22).
#   5. Run the hardened-runtime variant as a SEPARATE recorded probe on a copy.
#      The probe is recorded either way and is never a ship gate.
#
# This script does not run git and does not invoke cargo directly (it delegates the
# build to scripts/build-app.sh). It is safe to read without running.
#
# Usage:
#   bash packaging/macos/build-app.sh [--root <repo-root>] [--out <staging-dir>]

set -u

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
out_dir=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root) repo_root="${2:?}"; shift 2 ;;
        --out)  out_dir="${2:?}"; shift 2 ;;
        -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
        *) echo "error: unknown option: $1" >&2; exit 2 ;;
    esac
done

id_env="$repo_root/packaging/bundle-identity.env"
[ -f "$id_env" ] || { echo "error: $id_env not found" >&2; exit 2; }
# shellcheck disable=SC1090
. "$id_env"

: "${out_dir:=$repo_root/target/release-artifacts/macos}"
app_dir="$out_dir/Fotella.app"
contents="$app_dir/Contents"
macos_dir="$contents/MacOS"
res_dir="$contents/Resources"
lic_dir="$res_dir/Licenses"

# --- 1. Build the release binaries (delegated). -------------------------------
echo "==> building release binaries via scripts/build-app.sh --release"
bash "$repo_root/scripts/build-app.sh" --release

bin_src="$repo_root/target/release/$FOTELLA_BIN_NAME"
worker_src="$repo_root/target/release/$FOTELLA_WORKER_NAME"
for f in "$bin_src" "$worker_src"; do
    [ -f "$f" ] || { echo "error: built binary missing: $f" >&2; exit 2; }
done

# --- 2. Assemble the bundle tree. ---------------------------------------------
echo "==> staging $app_dir"
rm -rf "$app_dir"
mkdir -p "$macos_dir" "$res_dir" "$lic_dir"
cp "$bin_src" "$macos_dir/fotella"
cp "$worker_src" "$macos_dir/fotella-raw-worker"
cp "$repo_root/assets/icon/fotella.icns" "$res_dir/fotella.icns"

# Notice files. Each must exist; they are produced by P7-I1 (rights assembly).
# FIRST-RUN-UNSIGNED.txt lives at packaging/FIRST-RUN-UNSIGNED.txt; the licence
# texts live under packaging/licenses/. Copy all eight into Resources/Licenses,
# and the first-run file also sits beside the .app on the dmg (see build-dmg.sh).
notice_src="$repo_root/packaging/licenses"
cp "$repo_root/LICENSE-MIT"    "$lic_dir/LICENSE-MIT"
cp "$repo_root/LICENSE-APACHE" "$lic_dir/LICENSE-APACHE"
cp "$repo_root/THIRD-PARTY-NOTICES.md" "$lic_dir/THIRD-PARTY-NOTICES.md"
cp "$notice_src/THIRD-PARTY-CRATE-NOTICES.txt"   "$lic_dir/THIRD-PARTY-CRATE-NOTICES.txt"
cp "$notice_src/LICENSE-LGPL-2.1.txt"            "$lic_dir/LICENSE-LGPL-2.1.txt"
cp "$notice_src/RAWLER-SOURCE-OFFER.txt"         "$lic_dir/RAWLER-SOURCE-OFFER.txt"
cp "$notice_src/LICENSE-Liberation-OFL-1.1.txt"  "$lic_dir/LICENSE-Liberation-OFL-1.1.txt"
cp "$repo_root/packaging/FIRST-RUN-UNSIGNED.txt" "$lic_dir/FIRST-RUN-UNSIGNED.txt"

# --- 3. Read minos and render Info.plist. -------------------------------------
# otool -l emits an LC_BUILD_VERSION load command with a "minos <version>" line.
# The emitted minos is the floor, with no override (ruling 20).
minos="$(otool -l "$macos_dir/fotella" \
    | awk '/LC_BUILD_VERSION/{found=1} found && /minos/{print $2; exit}')"
if [ -z "$minos" ]; then
    echo "error: could not read LC_BUILD_VERSION minos from $macos_dir/fotella" >&2
    exit 2
fi
echo "==> emitted macOS minos floor: $minos"

plist_in="$repo_root/packaging/macos/Info.plist.in"
sed -e "s|@APP_ID@|$FOTELLA_APP_ID|g" \
    -e "s|@VERSION@|$FOTELLA_VERSION|g" \
    -e "s|@MACOS_MIN_VERSION@|$minos|g" \
    "$plist_in" > "$contents/Info.plist"

# --- 4. Shipped recipe: inside-out plain ad-hoc signing, NO --options runtime. -
echo "==> ad-hoc signing (shipped recipe: codesign --force --sign -, no runtime)"
codesign --force --sign - "$macos_dir/fotella-raw-worker"
codesign --force --sign - "$macos_dir/fotella"
codesign --force --sign - "$app_dir"
codesign --verify --deep --strict --verbose=2 "$app_dir"

# --- 5. Hardened-runtime PROBE on a copy (recorded, never a ship gate). --------
# This step signs a throwaway copy with --options runtime and records the result.
# It must not alter the shipped Fotella.app and must not fail the build.
probe_dir="$out_dir/hardened-runtime-probe"
probe_log="$out_dir/hardened-runtime-probe.log"
rm -rf "$probe_dir"
mkdir -p "$probe_dir"
cp -R "$app_dir" "$probe_dir/Fotella.app"
{
    echo "hardened-runtime probe (separate from shipped recipe, ruling 22)"
    echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "note: shipped app is plain ad-hoc; this probe signs a COPY with --options runtime"
    if codesign --force --options runtime --sign - "$probe_dir/Fotella.app/Contents/MacOS/fotella-raw-worker" \
        && codesign --force --options runtime --sign - "$probe_dir/Fotella.app/Contents/MacOS/fotella" \
        && codesign --force --options runtime --sign - "$probe_dir/Fotella.app"; then
        echo "probe-sign: ok"
        codesign --verify --deep --strict --verbose=2 "$probe_dir/Fotella.app" 2>&1 \
            && echo "probe-verify: ok" || echo "probe-verify: failed"
    else
        echo "probe-sign: failed"
    fi
} > "$probe_log" 2>&1
echo "==> hardened-runtime probe recorded at $probe_log (not a ship gate)"

echo "==> staged $app_dir"
