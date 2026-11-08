#!/usr/bin/env bash
# Hardened-runtime PROBE on a COPY of Fotella.app (ruling 22: recorded either
# way, never a ship gate). The shipped app is not modified.
#
# Usage: probe-hardened-runtime.sh <path-to-Fotella.app> <path-to-a-RAW-file> <log-path>
#
# Signs the copy inside-out with `codesign --force --options runtime --sign -`,
# records `codesign -dv --verbose=4`, then runs a real decode with
# FOTELLA_RAW_WORKER unset: (a) the bundled worker directly, (b) the copied
# app's fotella --smoke on a folder holding the RAW (HOME is a temp dir, so the
# app resolves the sibling worker itself). Final line:
#   HARDENED-RUNTIME-PROBE: decode-ok|decode-failed
# Exits 0 on any probe outcome; exits 2 only for invalid arguments.

set -uo pipefail

if [ "$#" -ne 3 ] || [ ! -d "$1" ] || [ ! -f "$2" ]; then
    echo "usage: $0 <path-to-Fotella.app> <path-to-a-RAW-file> <log-path>" >&2
    exit 2
fi
app_src="$1"; raw="$2"; log="$3"
mkdir -p "$(dirname "$log")" || exit 2
: > "$log" || exit 2

tmp="$(mktemp -d "${TMPDIR:-/tmp}/fotella-hr-probe.XXXXXX")" || exit 2
trap 'rm -rf "$tmp"' EXIT

{
    echo "hardened-runtime probe (separate from shipped recipe, ruling 22)"
    echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "source app: $app_src"
    echo "raw: $raw"
    echo "note: signs a COPY with --options runtime; never a ship gate"

    app="$tmp/Fotella.app"
    ditto "$app_src" "$app"
    m="$app/Contents/MacOS"
    sign_ok=1
    codesign --force --options runtime --sign - "$m/fotella-raw-worker" 2>&1 || sign_ok=0
    codesign --force --options runtime --sign - "$m/fotella" 2>&1 || sign_ok=0
    codesign --force --options runtime --sign - "$app" 2>&1 || sign_ok=0
    if [ "$sign_ok" -eq 1 ]; then echo "probe-sign: ok"; else echo "probe-sign: failed"; fi
    if codesign --verify --deep --strict --verbose=2 "$app" 2>&1; then
        echo "probe-verify: ok"
    else
        echo "probe-verify: failed"
    fi
    echo "--- codesign -dv --verbose=4"
    codesign -dv --verbose=4 "$app" 2>&1
    echo "--- flags line"
    codesign -dv --verbose=4 "$app" 2>&1 | grep -i 'flags' || echo "(no flags line)"

    # (a) bundled worker directly. decode-managed prints a probe line, then needs
    # AUTHORIZE on stdin before it writes the frame.
    echo "--- (a) worker decode-managed"
    env -u FOTELLA_RAW_WORKER sh -c \
        'printf "AUTHORIZE\n" | "$1" decode-managed "$2" "$3" 1000000000' \
        sh "$m/fotella-raw-worker" "$raw" "$tmp/worker-out.bin" \
        >"$tmp/a.out" 2>"$tmp/a.err"
    a_rc=$?
    a_bytes=0
    [ -f "$tmp/worker-out.bin" ] && a_bytes="$(wc -c < "$tmp/worker-out.bin" | tr -d ' ')"
    echo "(a) exit=$a_rc out_bytes=$a_bytes"
    echo "(a) stdout head: $(head -c 300 "$tmp/a.out")"
    echo "(a) stderr tail:"; tail -n 8 "$tmp/a.err"

    # (b) app --smoke on a folder holding the RAW plus small PNGs (a RAW-only
    # folder makes the app open the lightbox and never reach all_thumbs).
    mkdir -p "$tmp/raws"
    cp "$raw" "$tmp/raws/"
    python3 -I - "$tmp/raws" <<'PY'
import os, struct, sys, zlib
out = sys.argv[1]
def png(path, w, h, f):
    raw = b"".join(b"\x00" + bytes(c for x in range(w) for c in f(x, y)) for y in range(h))
    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    with open(path, "wb") as fh:
        fh.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                 + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))
png(os.path.join(out, "sample-1.png"), 96, 64, lambda x, y: (x * 2 % 256, y * 3 % 256, 128))
png(os.path.join(out, "sample-2.png"), 96, 64, lambda x, y: (200, (x + y) % 256, x % 256))
png(os.path.join(out, "sample-3.png"), 64, 96, lambda x, y: ((x * y) % 256, 90, y * 2 % 256))
PY

    # run_smoke <tag> <app-bundle>: sets smoke_ok=1 only on exit 0 and an
    # all_thumbs line with failed=0 and ready equal to items. Bounded by
    # PROBE_TIMEOUT seconds (default 180).
    run_smoke() {
        local tag="$1" bin="$2/Contents/MacOS/fotella" d="$tmp/run-$1" pid wd rc line items ready
        mkdir -p "$d/home"
        env -u FOTELLA_RAW_WORKER HOME="$d/home" \
            "$bin" "$tmp/raws" --smoke --log-file "$d/smoke.log" >"$d/out" 2>"$d/err" &
        pid=$!
        ( sleep "${PROBE_TIMEOUT:-180}"; pkill -P "$pid" 2>/dev/null; kill "$pid" 2>/dev/null ) &
        wd=$!
        wait "$pid"; rc=$?
        kill "$wd" 2>/dev/null; wait "$wd" 2>/dev/null
        [ "$rc" -ge 128 ] && echo "($tag) terminated by signal or timeout (rc=$rc)"
        echo "($tag) exit=$rc"
        line="$(grep -h 'SMOKE all_thumbs' "$d/smoke.log" "$d/out" "$d/err" 2>/dev/null | head -n 1)"
        echo "($tag) SMOKE all_thumbs: $line"
        echo "($tag) SMOKE first_screen: $(grep -h 'SMOKE first_screen' "$d/smoke.log" 2>/dev/null | head -n 1)"
        echo "($tag) stderr tail:"; tail -n 8 "$d/err"
        echo "($tag) log tail:"; tail -n 8 "$d/smoke.log" 2>/dev/null
        items="$(printf '%s' "$line" | sed -n 's/.*items=\([0-9]*\).*/\1/p')"
        ready="$(printf '%s' "$line" | sed -n 's/.*ready=\([0-9]*\).*/\1/p')"
        smoke_ok=0
        if [ "$rc" -eq 0 ] && [ -n "$items" ] && [ "$items" = "$ready" ] && [ "$items" -gt 0 ] \
            && printf '%s' "$line" | grep -q 'failed=0'; then
            smoke_ok=1
        fi
    }

    echo "--- (b) hardened copy: app --smoke"
    run_smoke b "$app"
    b_ok=$smoke_ok

    echo "--- (c) control: unhardened plain ad-hoc copy: app --smoke"
    ditto "$app_src" "$tmp/control.app"
    run_smoke c "$tmp/control.app"
    c_ok=$smoke_ok
    if [ "$c_ok" -eq 1 ]; then echo "CONTROL-UNHARDENED: ok"; else echo "CONTROL-UNHARDENED: failed"; fi

    verdict=decode-failed
    if [ "$a_rc" -eq 0 ] && [ "$a_bytes" -gt 0 ] && [ "$b_ok" -eq 1 ]; then
        verdict=decode-ok
    fi
    echo "HARDENED-RUNTIME-PROBE: $verdict"
} >>"$log" 2>&1

tail -n 1 "$log"
exit 0
