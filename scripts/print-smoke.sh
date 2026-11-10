#!/usr/bin/env bash
# WI-07 print-path smoke test for CUPS hosts (macOS and Linux).
#
# Prints a generated sample photo and a two-photo collage through Fotella's
# production print path to the queue named by FOTELLA_SMOKE_PRINTER, then
# finds each job again with `lpstat -W all`. The evidence rule (plan version
# 4, decision D18) asks for a job accepted by CUPS on a queue that needs no
# device, with the job id recorded and the job found again by lookup. No
# physical printer is driven and no paper is needed. The queue `fotella-hold`
# qualifies. Where the queue finishes a job without a device, the completed
# state is recorded as well. Every job the script submits is cancelled on exit.
#
# Usage:
#   FOTELLA_SMOKE_PRINTER=<queue> bash scripts/print-smoke.sh
#
# Discovery first, when no queue is known yet:
#   ippfind, lpinfo -v, lpstat -p -v
#
# Optional:
#   FOTELLA_SMOKE_EVIDENCE file the evidence lines are appended to
#
# Last line of output, one of:
#   PRINT-SMOKE: PASS
#   PRINT-SMOKE: FAIL <reason>       exit 1
#   PRINT-SMOKE: NOT RUN <reason>    exit 2 (no CUPS client or no such queue)

set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
QUEUE="${FOTELLA_SMOKE_PRINTER:-}"
EVIDENCE="${FOTELLA_SMOKE_EVIDENCE:-}"

say() {
    printf '%s\n' "$*"
    if [ -n "$EVIDENCE" ]; then printf '%s\n' "$*" >>"$EVIDENCE"; fi
}
not_run() { say "PRINT-SMOKE: NOT RUN $*"; exit 2; }
fail() { say "PRINT-SMOKE: FAIL $*"; exit 1; }

command -v lpstat >/dev/null 2>&1 || not_run "lpstat is not installed, so there is no CUPS client"
[ -n "$QUEUE" ] || not_run "FOTELLA_SMOKE_PRINTER is not set. Discover a queue with: ippfind, lpinfo -v, lpstat -p -v"
case "$QUEUE" in
    *[!A-Za-z0-9_.-]*) fail "queue name '$QUEUE' has characters CUPS does not allow" ;;
esac

say "host=$(hostname) date_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ) queue=$QUEUE"
say "head=$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"

# The queue must exist. Its device is recorded, and is not judged.
DEVICE_LINE="$(lpstat -v "$QUEUE" 2>&1)" || not_run "lpstat -v $QUEUE failed: $DEVICE_LINE"
say "device_uri=${DEVICE_LINE#*: }"

ACCEPTING="$(lpstat -a "$QUEUE" 2>&1)"
say "accepting=$ACCEPTING"
ENABLED="$(lpstat -p "$QUEUE" 2>&1)"
say "printer_state=$ENABLED"

# Submit through Fotella's production output worker.
cd "$ROOT" || fail "cannot enter $ROOT"
OUT="$(mktemp -t fotella-print-smoke.XXXXXX)"
JOBS=""
cleanup() {
    rm -f "$OUT" "$OUT.lines"
    for J in $JOBS; do
        if cancel "$J" >/dev/null 2>&1; then say "cancelled $J"; else say "cancel $J: nothing to cancel"; fi
    done
}
trap cleanup EXIT
FOTELLA_SMOKE_PRINTER="$QUEUE" cargo test -p fotella-app --test print_smoke -- \
    --ignored --nocapture --test-threads=1 >"$OUT" 2>&1
DRIVER=$?
sed -n 's/.*\(PRINT_SMOKE .*\)$/\1/p' "$OUT" >"$OUT.lines"
while IFS= read -r line; do say "$line"; done <"$OUT.lines"
JOBS="$(cat "$OUT.lines" | sed -n 's/.* job=\([^ ]*\) .*/\1/p' | grep -v '^none$')"
if [ "$DRIVER" -ne 0 ]; then
    tail -n 30 "$OUT"
    fail "the print driver exited $DRIVER"
fi
COUNT="$(printf '%s\n' "$JOBS" | grep -c . || true)"
[ "$COUNT" -eq 2 ] || fail "expected 2 job ids from the driver, got $COUNT"

# Lookup: each job must be listed by the queue, active or completed.
for JOB in $JOBS; do
    FOUND=""
    for _ in 1 2 3 4 5; do
        FOUND="$(lpstat -W all -o "$QUEUE" 2>/dev/null | awk -v id="$JOB" '$1 == id { print; exit }')"
        [ -n "$FOUND" ] && break
        sleep 1
    done
    [ -n "$FOUND" ] || fail "job $JOB was accepted but lookup (lpstat -W all) did not find it"
    say "lookup job=$JOB found: $FOUND"
    DONE="$(lpstat -l -W completed -o "$QUEUE" 2>/dev/null | awk -v id="$JOB" '
        $1 == id { found = 1; print; next }
        found && /^[^[:space:]]/ { exit }
        found { print }')"
    if printf '%s\n' "$DONE" | grep -q 'job-completed-successfully'; then
        say "completed job=$JOB result=job-completed-successfully"
    else
        say "completed job=$JOB not recorded (the queue holds jobs without a device)"
    fi
done

say "PRINT-SMOKE: PASS"
