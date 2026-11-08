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

    # (b) app --smoke, sibling worker resolved by the app.
    echo "--- (b) app --smoke"
    mkdir -p "$tmp/home" "$tmp/raws"
    cp "$raw" "$tmp/raws/"
    # The smoke run opens a window; bound it (PROBE_TIMEOUT seconds, default 180)
    # so a hang is recorded as a failure instead of blocking forever.
    env -u FOTELLA_RAW_WORKER HOME="$tmp/home" \
        "$m/fotella" "$tmp/raws" --smoke --log-file "$tmp/smoke.log" \
        >"$tmp/b.out" 2>"$tmp/b.err" &
    b_pid=$!
    ( sleep "${PROBE_TIMEOUT:-180}"; pkill -P "$b_pid" 2>/dev/null; kill "$b_pid" 2>/dev/null ) &
    wd_pid=$!
    wait "$b_pid"; b_rc=$?
    kill "$wd_pid" 2>/dev/null; wait "$wd_pid" 2>/dev/null
    [ "$b_rc" -ge 128 ] && echo "(b) terminated by signal or timeout (rc=$b_rc)"
    echo "(b) exit=$b_rc"
    echo "(b) SMOKE all_thumbs: $(grep -h 'SMOKE all_thumbs' "$tmp/smoke.log" "$tmp/b.out" "$tmp/b.err" 2>/dev/null | head -n 1)"
    echo "(b) SMOKE first_screen: $(grep -h 'SMOKE first_screen' "$tmp/smoke.log" 2>/dev/null | head -n 1)"
    echo "(b) stderr tail:"; tail -n 8 "$tmp/b.err"
    echo "(b) log tail:"; tail -n 8 "$tmp/smoke.log" 2>/dev/null

    verdict=decode-failed
    if [ "$a_rc" -eq 0 ] && [ "$a_bytes" -gt 0 ] && [ "$b_rc" -eq 0 ] \
        && grep -h 'SMOKE all_thumbs' "$tmp/smoke.log" "$tmp/b.out" "$tmp/b.err" 2>/dev/null \
            | grep -q 'failed=0' \
        && ! grep -h 'SMOKE all_thumbs' "$tmp/smoke.log" "$tmp/b.out" "$tmp/b.err" 2>/dev/null \
            | grep -q 'ready=0 '; then
        verdict=decode-ok
    fi
    echo "HARDENED-RUNTIME-PROBE: $verdict"
} >>"$log" 2>&1

tail -n 1 "$log"
exit 0
