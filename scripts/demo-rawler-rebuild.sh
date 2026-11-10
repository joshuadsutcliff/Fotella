#!/usr/bin/env bash
# Demonstrates the LGPL-2.1 section 6(d) rebuild route (WI-30 step 2).
#
# A recipient can change rawler, rebuild fotella-raw-worker against the change,
# swap the new worker into an installed bundle, and decode a RAW file with it.
# This script does exactly that on a scratch copy of the repository, so the
# working tree, Cargo.toml and Cargo.lock stay untouched.
#
# Steps:
#   1. Export the committed tree (git archive HEAD) to a scratch directory.
#   2. Build the stock worker with the build line from scripts/build-app.sh.
#   3. Copy the published rawler 0.8.0 source and change one line (the
#      ISSUE_HINT string gains a marker).
#   4. Add the [patch.crates-io] table from RAWLER-SOURCE-OFFER.txt to the
#      scratch Cargo.toml and rebuild the worker with the same build line.
#   5. Lay out a bundle directory, drop the patched worker into it, and decode
#      the committed RAW fixture through the bundled worker.
#
# Pass conditions (the script exits 0 only when all hold):
#   - the stock worker does not contain the marker and the patched worker does
#   - the stock worker decodes the fixture (exit 0, non-empty frame)
#   - the bundled patched worker decodes the fixture (exit 0, non-empty frame)
#   - both frames are byte-identical (the one-line change does not alter pixels)
#
# Usage: bash scripts/demo-rawler-rebuild.sh
# Honours CARGO_TARGET_DIR (reused between the two builds) and KEEP_SCRATCH=1.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
marker="FOTELLA-REBUILD-DEMO-MARKER"
fixture_rel="crates/fotella-app/tests/fixtures/raw/eos20d-raw.cr2"

scratch="$(mktemp -d "${TMPDIR:-/tmp}/fotella-rawler-demo.XXXXXX")"
cleanup() {
    if [[ "${KEEP_SCRATCH:-0}" == "1" ]]; then
        echo "kept scratch: $scratch"
    else
        rm -rf "$scratch"
    fi
}
trap cleanup EXIT

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

suffix=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) suffix=".exe" ;; esac

echo "==> 1. export committed tree to $scratch/src"
mkdir -p "$scratch/src"
git -C "$root" archive HEAD | tar -x -C "$scratch/src"
[[ -f "$scratch/src/$fixture_rel" ]] || fail "fixture missing from export: $fixture_rel"

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$scratch/target}"
build_line=(cargo build --release -p fotella-image --features rawler --bin fotella-raw-worker)
worker="$CARGO_TARGET_DIR/release/fotella-raw-worker$suffix"

echo "==> 2. build the stock worker"
(cd "$scratch/src" && "${build_line[@]}")
[[ -f "$worker" ]] || fail "stock worker not built: $worker"
cp "$worker" "$scratch/worker-stock$suffix"

echo "==> 3. copy the published rawler 0.8.0 source and change one line"
(cd "$scratch/src" && cargo fetch --locked)
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rawler_src=""
for d in "$cargo_home"/registry/src/*/rawler-0.8.0; do
    [[ -d "$d" ]] && rawler_src="$d" && break
done
[[ -n "$rawler_src" ]] || fail "rawler-0.8.0 source not found under $cargo_home/registry/src"
cp -R "$rawler_src" "$scratch/rawler"
chmod -R u+w "$scratch/rawler"
python3 - "$scratch/rawler/src/lib.rs" "$marker" <<'PY'
import sys
path, marker = sys.argv[1], sys.argv[2]
text = open(path, encoding="utf-8").read()
old = 'pub(crate) const ISSUE_HINT: &str = "Please open an issue'
new = 'pub(crate) const ISSUE_HINT: &str = "' + marker + ' Please open an issue'
if text.count(old) != 1:
    sys.exit("expected exactly one ISSUE_HINT definition, found %d" % text.count(old))
open(path, "w", encoding="utf-8").write(text.replace(old, new))
PY
diff -u "$rawler_src/src/lib.rs" "$scratch/rawler/src/lib.rs" | sed -n '1,12p' || true

echo "==> 4. patch crates-io and rebuild the worker"
printf '\n[patch.crates-io]\nrawler = { path = "%s" }\n' "$scratch/rawler" >> "$scratch/src/Cargo.toml"
(cd "$scratch/src" && "${build_line[@]}")
cp "$worker" "$scratch/worker-patched$suffix"

if grep -aq "$marker" "$scratch/worker-stock$suffix"; then
    fail "stock worker already contains the marker"
fi
grep -aq "$marker" "$scratch/worker-patched$suffix" || fail "patched worker lacks the marker"
echo "marker absent from stock worker, present in patched worker"
shasum -a 256 "$scratch/worker-stock$suffix" "$scratch/worker-patched$suffix"

echo "==> 5. install the patched worker into a bundle layout and decode"
bundle="$scratch/bundle/Fotella.app/Contents/MacOS"
mkdir -p "$bundle"
cp "$scratch/worker-patched$suffix" "$bundle/fotella-raw-worker$suffix"
fixture="$scratch/src/$fixture_rel"

"$scratch/worker-stock$suffix" decode "$fixture" "$scratch/frame-stock.bin" 200000000 \
    || fail "stock worker failed to decode the fixture"
"$bundle/fotella-raw-worker$suffix" decode "$fixture" "$scratch/frame-patched.bin" 200000000 \
    || fail "bundled patched worker failed to decode the fixture"

stock_size="$(wc -c < "$scratch/frame-stock.bin" | tr -d ' ')"
patched_size="$(wc -c < "$scratch/frame-patched.bin" | tr -d ' ')"
[[ "$stock_size" -gt 0 && "$patched_size" -gt 0 ]] || fail "empty frame"
cmp "$scratch/frame-stock.bin" "$scratch/frame-patched.bin" || fail "frames differ"
echo "frame bytes: stock $stock_size, patched $patched_size, cmp identical"
shasum -a 256 "$scratch/frame-patched.bin"

echo "REBUILD-DEMO: PASS"
