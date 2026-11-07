#!/usr/bin/env bash
# Phase 7 release artifact smoke dispatcher. [kiro 2026-11-06]
#
# This is the P7-I2 harness skeleton (framework note section 3.4, AL-3). It owns
# the shared helpers, the --list flag, the clean-host PATH refusal and the final
# RELEASE-SMOKE line. Each OS leg lives in its own file under scripts/release-smoke/
# and is written by its own increment (I4 macOS, I5 Windows, I6 Linux). Every check
# in every leg is a stub today and reports NOT-IMPLEMENTED, which the gate treats as
# FAIL. The checklist S01 to S12 is Argon's layout note section 6.2.
#
# Usage:
#   bash scripts/release-artifact-smoke.sh --list
#   bash scripts/release-artifact-smoke.sh \
#     --os <macos|linux-appimage|linux-deb> \
#     --artifact <path-to-artifact> \
#     --expected-sha256 <64-hex-from-ledger-table-1> \
#     --raw-corpus <path-to-verified-raw-corpus> \
#     --out-dir target/release-smoke/<os>-<hostname>
#
# Windows runs scripts/release-smoke/windows.ps1 through the PowerShell wrapper
# scripts/release-artifact-smoke.ps1; this bash dispatcher resolves the leg for
# macos and linux only.
#
# Grammar follows scripts/platform-ci-acceptance.sh: set -u, no set -e, one
# record line per check, results PASS FAIL SKIP ADVISORY-FAIL NOT-IMPLEMENTED,
# a final RELEASE-SMOKE: PASS|FAIL line, non-zero exit if any required check fails.
# A SKIP of a required check counts as FAIL. A NOT-IMPLEMENTED check counts as FAIL.

set -u

# ---------------------------------------------------------------------------
# The ordered checklist. Keep in sync with Argon layout note section 6.2 (S01-S12).
# Each entry is "ID|name".
# ---------------------------------------------------------------------------
CHECKS=(
    "S01|clean-host-and-digest-precheck"
    "S02|artifact-layout-and-notices"
    "S03|unsigned-posture-record"
    "S04|clean-install"
    "S05|zero-arg-and-capability-launch"
    "S06|bundled-raw-worker-decode"
    "S07a|utf8-persistence-script"
    "S07b|live-ime-and-keyboard-attestation"
    "S08|import-edit-export-print-reopen"
    "S09|upgrade-and-failed-replacement"
    "S10|uninstall-data-retention"
    "S11|panic-log-clean"
    "S12|attestation-bundle"
)

# ---------------------------------------------------------------------------
# Shared helpers (sourced by every leg via SMOKE_SHARED=1).
# ---------------------------------------------------------------------------
results=()        # "RESULT|id|name|seconds|detail"
required_fail=0

record() { # result id name seconds detail
    local line
    line="$(printf '%-16s %-5s %-34s %5ss  %s' "$1" "$2" "$3" "$4" "$5")"
    echo "$line"
    results+=("$line")
    case "$1" in
        FAIL|NOT-IMPLEMENTED) required_fail=1 ;;
        SKIP) required_fail=1 ;;  # a SKIP of a required check is a FAIL (3.4)
    esac
}

# stub ID NAME: a leg that has not been written yet reports every check this way.
stub() { # id name
    record "NOT-IMPLEMENTED" "$1" "$2" "0" "leg not implemented (P7-I2 skeleton)"
}

check_name() { # id -> name
    local entry
    for entry in "${CHECKS[@]}"; do
        if [ "${entry%%|*}" = "$1" ]; then echo "${entry#*|}"; return 0; fi
    done
    echo "unknown"
}

print_list() {
    local entry id name
    for entry in "${CHECKS[@]}"; do
        id="${entry%%|*}"
        name="${entry#*|}"
        printf '%-5s %-34s %s\n' "$id" "$name" "NOT-IMPLEMENTED"
    done
}

sanitise_path_or_refuse() {
    # Clean-host refusal (KL-1, framework 3.4): a development toolchain on PATH aborts.
    export PATH="/usr/bin:/bin:/usr/sbin:/sbin"
    unset FOTELLA_RAW_WORKER
    echo "sanitised PATH=$PATH"
    if command -v cargo rustc rustup >/dev/null 2>&1; then
        echo "RELEASE-SMOKE: FAIL (dev tool on PATH)"
        exit 2
    fi
}

finish() {
    echo "----"
    if [ "$required_fail" -eq 0 ]; then
        echo "RELEASE-SMOKE: PASS"
        exit 0
    fi
    echo "RELEASE-SMOKE: FAIL"
    exit 1
}

# Export helper names so a sourced leg can use them.
export SMOKE_SHARED=1

# ---------------------------------------------------------------------------
# Argument parsing.
# ---------------------------------------------------------------------------
os=""
artifact=""
expected_sha256=""
raw_corpus=""
out_dir=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --list) print_list; exit 0 ;;
        --os) os="${2:-}"; shift 2 ;;
        --artifact) artifact="${2:-}"; shift 2 ;;
        --expected-sha256) expected_sha256="${2:-}"; shift 2 ;;
        --raw-corpus) raw_corpus="${2:-}"; shift 2 ;;
        --out-dir) out_dir="${2:-}"; shift 2 ;;
        -h|--help) sed -n '2,33p' "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done

if [ -z "$os" ]; then
    echo "error: --os is required (one of macos, linux-appimage, linux-deb). Use --list to see the checks." >&2
    exit 2
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
leg_dir="$root/scripts/release-smoke"

sanitise_path_or_refuse

# Resolve the OS leg. On Windows the PowerShell wrapper runs windows.ps1 directly.
leg=""
case "$os" in
    macos) leg="$leg_dir/macos.sh" ;;
    linux-appimage|linux-deb|linux) leg="$leg_dir/linux.sh" ;;
    windows) echo "error: run scripts/release-artifact-smoke.ps1 on Windows" >&2; exit 2 ;;
    *) echo "error: unknown --os value '$os'" >&2; exit 2 ;;
esac

# Export the run inputs for the leg.
export SMOKE_OS="$os"
export SMOKE_ARTIFACT="$artifact"
export SMOKE_EXPECTED_SHA256="$expected_sha256"
export SMOKE_RAW_CORPUS="$raw_corpus"
export SMOKE_OUT_DIR="${out_dir:-$root/target/release-smoke/$os}"

if [ -f "$leg" ]; then
    # shellcheck source=/dev/null
    . "$leg"
    if command -v run_leg >/dev/null 2>&1; then
        run_leg
    else
        # Leg exists but defines no run_leg: treat as not implemented.
        for entry in "${CHECKS[@]}"; do
            stub "${entry%%|*}" "${entry#*|}"
        done
    fi
else
    # No leg file yet: every check is NOT-IMPLEMENTED.
    for entry in "${CHECKS[@]}"; do
        stub "${entry%%|*}" "${entry#*|}"
    done
fi

finish
