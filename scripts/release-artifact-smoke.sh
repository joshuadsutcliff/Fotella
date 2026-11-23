#!/usr/bin/env bash
# Phase 7 release artifact smoke dispatcher. [kiro 2026-11-06]
#
# This is the P7-I2 harness skeleton (framework note section 3.4, AL-3). It owns
# the shared helpers, the --list flag, the clean-host PATH refusal and the final
# RELEASE-SMOKE line. Each OS leg lives in its own file under scripts/release-smoke/
# and is written by its own increment (I4 macOS, I5 Windows, I6 Linux). A check a leg
# does not implement (or a missing leg file) reports NOT-IMPLEMENTED, which the gate
# treats as FAIL. --list asks each leg's leg_implemented function which IDs it
# implements and prints IMPLEMENTED or NOT-IMPLEMENTED per check. The checklist S01
# to S12 is Argon's layout note section 6.2.
#
# Usage:
#   bash scripts/release-artifact-smoke.sh --list [--os <macos|linux-appimage|linux-deb>]
#     (--list and --os may come in either order; with no --os it lists macos and linux)
#   bash scripts/release-artifact-smoke.sh \
#     --os <macos|linux-appimage|linux-deb> \
#     --artifact <path-to-artifact> \
#     --expected-sha256 <64-hex-from-ledger-table-1> \
#     --raw-corpus <path-to-verified-raw-corpus> \
#     --out-dir target/release-smoke/<os>-<hostname> \
#     [--variant unsigned|signed]
#   --variant (macOS only, default unsigned): which [[macos.entries]] rows S02
#   expects. Pass "signed" for a Developer ID signed and notarized dmg.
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

# print_list LEGFILE: list every check as IMPLEMENTED when the leg's leg_implemented
# function names it, else NOT-IMPLEMENTED (also when the leg file is missing or defines
# no leg_implemented). Runs in a subshell so sourcing the leg leaks nothing; runs no check.
print_list() {
    local legfile="$1"
    local list_os="${2:-}"
    (
        # The leg reads SMOKE_OS to tell which artifact type is being listed.
        if [ -n "$list_os" ]; then SMOKE_OS="$list_os"; fi
        implemented=""
        if [ -f "$legfile" ]; then
            # shellcheck source=/dev/null
            . "$legfile"
            if command -v leg_implemented >/dev/null 2>&1; then
                implemented="$(leg_implemented)"
            fi
        fi
        for entry in "${CHECKS[@]}"; do
            id="${entry%%|*}"
            name="${entry#*|}"
            state="NOT-IMPLEMENTED"
            if printf '%s\n' "$implemented" | grep -qx -- "$id"; then state="IMPLEMENTED"; fi
            printf '%-5s %-34s %s\n' "$id" "$name" "$state"
        done
    )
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
list_only=0
variant="unsigned"

while [ "$#" -gt 0 ]; do
    case "$1" in
        --list) list_only=1; shift ;;
        --os) os="${2:-}"; shift 2 ;;
        --artifact) artifact="${2:-}"; shift 2 ;;
        --expected-sha256) expected_sha256="${2:-}"; shift 2 ;;
        --raw-corpus) raw_corpus="${2:-}"; shift 2 ;;
        --out-dir) out_dir="${2:-}"; shift 2 ;;
        --variant) variant="${2:-}"; shift 2 ;;
        -h|--help) sed -n '2,34p' "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done

root="$(cd "$(dirname "$0")/.." && pwd)"
leg_dir="$root/scripts/release-smoke"

# --list: no PATH sanitise, no check runs. With --os it lists that leg; without --os it
# lists each bash leg (macos, linux) under a header, so one call shows the whole picture.
if [ "$list_only" -eq 1 ]; then
    case "$os" in
        "")
            # Both linux artifact types get a section: their implemented sets differ.
            echo "== macos =="; print_list "$leg_dir/macos.sh" macos
            echo "== linux-deb =="; print_list "$leg_dir/linux.sh" linux-deb
            echo "== linux-appimage =="; print_list "$leg_dir/linux.sh" linux-appimage
            ;;
        macos) print_list "$leg_dir/macos.sh" macos ;;
        linux-appimage|linux-deb|linux) print_list "$leg_dir/linux.sh" "$os" ;;
        windows) echo "error: run scripts/release-artifact-smoke.ps1 -List on Windows" >&2; exit 2 ;;
        *) echo "error: unknown --os value '$os'" >&2; exit 2 ;;
    esac
    exit 0
fi

if [ -z "$os" ]; then
    echo "error: --os is required (one of macos, linux-appimage, linux-deb). Use --list to see the checks." >&2
    exit 2
fi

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
export SMOKE_VARIANT="$variant"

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
