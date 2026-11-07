#!/usr/bin/env bash
# Phase 7 release smoke: Linux leg (P7-I2 skeleton). [kiro 2026-11-06]
#
# Sourced by scripts/release-artifact-smoke.sh for both --os linux-appimage and
# --os linux-deb. Every check is a stub and reports NOT-IMPLEMENTED. P7-I6 replaces
# each stub with the real check against the AppImage and the .deb, following Argon
# layout note sections 3.3, 3.4 and 6.2.
#
# S07b records ADVISORY-SKIP on a headless host with no input-method daemon if the
# council rules it so (C7); until the leg is written this is still NOT-IMPLEMENTED.
#
# This leg never runs standalone; it relies on the dispatcher's record/stub helpers
# and the SMOKE_* environment variables.

if [ "${SMOKE_SHARED:-0}" != "1" ]; then
    echo "error: linux.sh must be sourced by scripts/release-artifact-smoke.sh" >&2
    exit 2
fi

run_leg() {
    local entry
    for entry in "${CHECKS[@]}"; do
        stub "${entry%%|*}" "${entry#*|}"
    done
}
