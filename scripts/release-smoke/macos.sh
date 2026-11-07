#!/usr/bin/env bash
# Phase 7 release smoke: macOS leg (P7-I2 skeleton). [kiro 2026-11-06]
#
# Sourced by scripts/release-artifact-smoke.sh. Every check is a stub and reports
# NOT-IMPLEMENTED. P7-I4 replaces each stub with the real macOS check against the
# .dmg and Fotella.app, following Argon layout note sections 3.1 and 6.2.
#
# This leg never runs standalone; it relies on the dispatcher's record/stub helpers
# and the SMOKE_* environment variables.

# Guard: refuse to run without the dispatcher's shared helpers.
if [ "${SMOKE_SHARED:-0}" != "1" ]; then
    echo "error: macos.sh must be sourced by scripts/release-artifact-smoke.sh" >&2
    exit 2
fi

run_leg() {
    # macOS covers the full S01-S12 checklist against the .dmg artifact.
    # S03 records signing_posture=adhoc-unnotarised (no --options runtime in 1.0;
    # the hardened-runtime run is a separate probe, not a ship gate: AL-2, Fable 22).
    local entry
    for entry in "${CHECKS[@]}"; do
        stub "${entry%%|*}" "${entry#*|}"
    done
}
