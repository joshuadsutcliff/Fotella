#!/usr/bin/env bash
# WI-07 real-printer smoke test for CUPS hosts (macOS and Linux).
#
# Prints a generated sample photo and a two-photo collage through Fotella's
# production print path to the queue named by FOTELLA_SMOKE_PRINTER, then
# reads the queue's own record of each job. It passes only when every job is
# completed successfully on a queue whose device is a real printer: not
# loopback, not a PDF or file writer, not a null device.
#
# Usage:
#   FOTELLA_SMOKE_PRINTER=<queue> bash scripts/print-smoke.sh
#
# Discovery first, when no queue is known yet:
#   ippfind; lpinfo -v; lpstat -p -v
#
# Optional:
#   FOTELLA_SMOKE_TIMEOUT  seconds to wait for each job to complete (default 600)
#   FOTELLA_SMOKE_EVIDENCE file the evidence lines are appended to
#
# Last line of output, one of:
#   PRINT-SMOKE: PASS
#   PRINT-SMOKE: FAIL <reason>       exit 1
#   PRINT-SMOKE: NOT RUN <reason>    exit 2 (no real printer on this host)

set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
QUEUE="${FOTELLA_SMOKE_PRINTER:-}"
TIMEOUT="${FOTELLA_SMOKE_TIMEOUT:-600}"
EVIDENCE="${FOTELLA_SMOKE_EVIDENCE:-}"

say() {
    printf '%s\n' "$*"
    if [ -n "$EVIDENCE" ]; then printf '%s\n' "$*" >>"$EVIDENCE"; fi
}
not_run() { say "PRINT-SMOKE: NOT RUN $*"; exit 2; }
fail() { say "PRINT-SMOKE: FAIL $*"; exit 1; }

command -v lpstat >/dev/null 2>&1 || not_run "lpstat is not installed, so there is no CUPS client"
[ -n "$QUEUE" ] || not_run "FOTELLA_SMOKE_PRINTER is not set. Discover a queue with: ippfind; lpinfo -v; lpstat -p -v"
case "$QUEUE" in
    *[!A-Za-z0-9_.-]*) fail "queue name '$QUEUE' has characters CUPS does not allow" ;;
esac

say "host=$(hostname) date_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ) queue=$QUEUE"
say "head=$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"

# The device behind the queue. `lpstat -v q` prints "device for q: <uri>".
DEVICE_LINE="$(lpstat -v "$QUEUE" 2>&1)" || not_run "lpstat -v $QUEUE failed: $DEVICE_LINE"
URI="${DEVICE_LINE#*: }"
say "device_uri=$URI"
[ -n "$URI" ] && [ "$URI" != "$DEVICE_LINE" ] || not_run "no device URI for $QUEUE: $DEVICE_LINE"

# The host part of a network URI, without user info or port.
uri_host() {
    local rest="${1#*://}"
    rest="${rest%%/*}"
    rest="${rest##*@}"
    case "$rest" in
        \[*\]*) rest="${rest%%]*}"; rest="${rest#[}" ;;
        *) rest="${rest%%:*}" ;;
    esac
    printf '%s' "$rest"
}

LOWER_URI="$(printf '%s' "$URI" | tr '[:upper:]' '[:lower:]')"
case "$LOWER_URI" in
    file:*|/dev/null*|*/dev/null*) not_run "the device of $QUEUE is a file or null device ($URI)" ;;
    cups-pdf:*|*pdf*|*xps*) not_run "the device of $QUEUE is a PDF or XPS writer ($URI)" ;;
esac
case "$LOWER_URI" in
    *://*)
        HOST="$(uri_host "$LOWER_URI")"
        case "$HOST" in
            localhost|localhost.*|127.*|::1|0:0:0:0:0:0:0:1|"")
                not_run "the device of $QUEUE is loopback ($URI)" ;;
        esac
        ;;
esac

ACCEPTING="$(lpstat -a "$QUEUE" 2>&1)"
say "accepting=$ACCEPTING"
ENABLED="$(lpstat -p "$QUEUE" 2>&1)"
say "printer_state=$ENABLED"

# Submit through Fotella's production output worker.
cd "$ROOT" || fail "cannot enter $ROOT"
OUT="$(mktemp -t fotella-print-smoke.XXXXXX)"
trap 'rm -f "$OUT"' EXIT
FOTELLA_SMOKE_PRINTER="$QUEUE" cargo test -p fotella-app --test print_smoke -- \
    --ignored --nocapture --test-threads=1 >"$OUT" 2>&1
DRIVER=$?
grep '^PRINT_SMOKE ' "$OUT" | while IFS= read -r line; do say "$line"; done
if [ "$DRIVER" -ne 0 ]; then
    tail -n 30 "$OUT"
    fail "the print driver exited $DRIVER"
fi

JOBS="$(grep '^PRINT_SMOKE ' "$OUT" | sed -n 's/.* job=\([^ ]*\) .*/\1/p')"
COUNT="$(printf '%s\n' "$JOBS" | grep -c . || true)"
[ "$COUNT" -eq 2 ] || fail "expected 2 job ids from the driver, got $COUNT"

# Each job must reach the completed list with job-completed-successfully.
for JOB in $JOBS; do
    DEADLINE=$(( $(date +%s) + TIMEOUT ))
    while :; do
        DONE="$(lpstat -l -W completed -o "$QUEUE" 2>/dev/null | awk -v id="$JOB" '
            $1 == id { found = 1; print; next }
            found && /^[^[:space:]]/ { exit }
            found { print }')"
        if [ -n "$DONE" ]; then
            say "completed $JOB:"
            printf '%s\n' "$DONE" | while IFS= read -r line; do say "  $line"; done
            if printf '%s\n' "$DONE" | grep -q 'job-completed-successfully'; then
                say "job=$JOB result=job-completed-successfully"
                break
            fi
            fail "job $JOB completed without job-completed-successfully"
        fi
        if [ "$(date +%s)" -ge "$DEADLINE" ]; then
            ACTIVE="$(lpstat -l -o "$QUEUE" 2>&1 | head -n 20)"
            say "still active: $ACTIVE"
            fail "job $JOB did not complete within ${TIMEOUT}s"
        fi
        sleep 5
    done
done

say "PRINT-SMOKE: PASS"
