#!/usr/bin/env bash
# Build and launch Fotella detached for manual or agent testing, then verify
# that a real on-screen window (layer 0) exists for the launched pid.
#
# Usage: scripts/launch-for-test.sh [-h|--help]
#   FOTELLA_TEST_LIBRARY=<folder>  overrides the generated sample library
#                                  (used read-only; never written into).
#   FOTELLA_TEST_ROOT=<dir>        scratch root (default ~/.cache/fotella-test)
# State (index, thumbs, settings, prefs, log, pidfile) always lives in the
# scratch root, never inside the photo library. Refuses to start a second
# instance while the pidfile's process is alive. Leaves the app running.
set -euo pipefail

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
    echo "Usage: scripts/launch-for-test.sh   (FOTELLA_TEST_LIBRARY=<folder> overrides the generated sample library; FOTELLA_TEST_ROOT=<dir> moves the scratch root)"
    exit 0
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
BIN="$target/debug/fotella"
ROOT="${FOTELLA_TEST_ROOT:-$HOME/.cache/fotella-test}"
LOG="$ROOT/fotella.log"
PIDFILE="$ROOT/fotella.pid"
PROBE=/Users/josh/.hermes/skills/software-development/desktop-app-launch-and-verify/scripts/cg-window-list.py

mkdir -p "$ROOT"

# Second-instance guard (pgrep -f is unreliable here; use the pidfile).
if [[ -f "$PIDFILE" ]]; then
    old="$(cat "$PIDFILE" 2>/dev/null || true)"
    if [[ "$old" =~ ^[0-9]+$ ]]; then
        comm="$(ps -o comm= -p "$old" 2>/dev/null || true)"
        if [[ -n "$comm" && "$comm" == *fotella* && "$comm" != *fotella-raw-worker* ]]; then
            echo "REFUSED: Fotella is already running for testing (pid $old, $comm)." >&2
            echo "Stop it with: kill $old   then rerun scripts/launch-for-test.sh" >&2
            exit 3
        fi
    fi
    rm -f "$PIDFILE"
fi

"$root/scripts/build-app.sh" || { echo "BUILD FAILED" >&2; exit 1; }

# Library: user-supplied (read-only use) or a generated sample.
if [[ -n "${FOTELLA_TEST_LIBRARY:-}" ]]; then
    LIB="$FOTELLA_TEST_LIBRARY"
    [[ -d "$LIB" ]] || { echo "error: FOTELLA_TEST_LIBRARY=$LIB does not exist" >&2; exit 1; }
else
    LIB="$ROOT/photos"
    if [[ ! -d "$LIB" ]]; then
        python3 - "$root/scripts/menu-hover-proof.py" "$LIB" <<'PY'
import importlib.util, os, sys
spec = importlib.util.spec_from_file_location("hover", sys.argv[1])
hover = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hover)
lib = sys.argv[2]
sizes = [(96, 64), (48, 80), (64, 64), (160, 48), (72, 54), (40, 90)]
for folder in ("alpha", "beta"):
    os.makedirs(os.path.join(lib, folder), exist_ok=True)
    for i, (w, h) in enumerate(sizes):
        hover.write_png(os.path.join(lib, folder, f"{folder}{i:02}.png"), w, h)
PY
        echo "generated sample library: $LIB"
    fi
fi

nohup "$BIN" "$LIB" --index "$ROOT/idx.sqlite" --thumbs "$ROOT/thumbs" \
    --settings "$ROOT/settings.json" --prefs "$ROOT/prefs.json" \
    --window 1200x800 >"$LOG" 2>&1 </dev/null &
PID=$!
disown
echo "$PID" >"$PIDFILE"
echo "launched pid $PID"
echo "log: $LOG"
echo "library: $LIB"

# Probe: owner filter "fotella" first, then unfiltered; match on pid + layer 0.
probe_match() {
    local owner out
    for owner in fotella ""; do
        out="$(python3 "$PROBE" "$owner" 2>/dev/null || true)"
        python3 - "$PID" "$out" <<'PY' && return 0
import json, sys
pid, text = int(sys.argv[1]), sys.argv[2]
try:
    arr = json.loads(text[: text.rindex("]") + 1])
except ValueError:
    sys.exit(1)
for e in arr:
    if e.get("pid") == pid and e.get("layer") == 0:
        print(json.dumps(e))
        sys.exit(0)
sys.exit(1)
PY
    done
    return 1
}

found=""
for _ in $(seq 1 60); do
    if ! kill -0 "$PID" 2>/dev/null; then
        echo "LAUNCH FAILED: process $PID died during startup" >&2
        tail -n 30 "$LOG" >&2 || true
        exit 1
    fi
    if found="$(probe_match)"; then break; fi
    found=""
    sleep 0.5
done
if [[ -z "$found" ]]; then
    echo "LAUNCH FAILED: no on-screen layer-0 window for pid $PID" >&2
    tail -n 30 "$LOG" >&2 || true
    exit 1
fi
echo "window probe match: $found"

# Startup log: refusals / fallbacks / failures (strings from crates/fotella-app).
echo "== startup log refusals/fallbacks =="
pattern='RAW support unavailable|performance settings:|using the defaults|thumbnail cache (insert|flush) failed|refus|fallback|skipp|failed|cannot|panicked'
if hits="$(grep -n -i -E "$pattern" "$LOG")"; then
    echo "$hits"
else
    echo "none"
fi
if grep -q "RAW support unavailable" "$LOG"; then
    echo "HARD FAILURE: RAW support unavailable (fotella-raw-worker not found beside the app)" >&2
    exit 1
fi

echo "relaunch: kill $PID; scripts/launch-for-test.sh"
