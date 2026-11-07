#!/usr/bin/env bash
# Phase 7 release identity lint (P7-I2 skeleton). [kiro 2026-11-06]
#
# Lints shipped metadata, packaging files, scripts and workflows for the canonical
# bundle identity and against leftover upstream identity strings. Decisions it
# enforces come from the open-decision rulings (Fable 18, Astra 18, 19):
#
#   bundle id      com.joshuasutcliff.fotella   (NOT org.fotella.Fotella, NOT
#                                                 com.joshsutcliff.fotella: the
#                                                 surname keeps its "ua")
#   display name   Fotella
#   vendor         Joshua Sutcliff
#
# Brand-removal checks are exempt for required third-party attribution: a licence
# or notice file legitimately names upstream projects (rawler, iced, Liberation,
# craft-libs and so on), so THIRD-PARTY-NOTICES.md and anything under a licence
# directory is not scanned for banned upstream identity strings (ruling 18, the
# identity-lint exemption; framework 5.1 identity row).
#
# Usage:
#   bash scripts/check-release-identity.sh [--root <dir>]
#
# Scope today: this is the skeleton. packaging/** does not exist yet (it lands in
# P7-I3 to I6). The lint therefore scans the identity source file and packaging
# tree when present, and the script and workflow set, and passes cleanly when the
# packaging tree is still absent, so I2's gate is runnable before I3.

set -u

root="."
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root) root="${2:-.}"; shift 2 ;;
        -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done

cd "$root" || { echo "error: cannot cd to $root" >&2; exit 2; }

# Canonical identity values (rulings 18).
CANONICAL_APP_ID="com.joshuasutcliff.fotella"
CANONICAL_DISPLAY="Fotella"
CANONICAL_VENDOR="Joshua Sutcliff"

# Wrong app-id spellings that must never appear in a shipped or packaging file.
WRONG_APP_IDS=(
    "org.fotella.Fotella"
    "com.joshsutcliff.fotella"
)

# Upstream identity strings that must not ship (framework 5.1, LG gate 14).
# Attribution files are exempt (see is_attribution below).
BANNED_IDENTITY=(
    "lightcraft"
    "Learning Machines"
    "ai.storyteller"
    "storytold"
    "ArtCraft"
)

fail=0
note() { echo "  $*"; }

# A path that legitimately carries third-party attribution, exempt from the
# banned-identity scan.
is_attribution() {
    case "$1" in
        *THIRD-PARTY-NOTICES.md) return 0 ;;
        *THIRD-PARTY-CRATE-NOTICES.txt) return 0 ;;
        */Licenses/*) return 0 ;;
        */licenses/*) return 0 ;;
        */doc/fotella/*) return 0 ;;
        *LICENSE-*) return 0 ;;
        *RAWLER-SOURCE-OFFER.txt) return 0 ;;
        # The identity and rights checkers name the banned strings to define the
        # checks; they do not ship. Exempt them from their own scan.
        */check-release-identity.sh) return 0 ;;
        */check-release-rights.sh) return 0 ;;
        *) return 1 ;;
    esac
}

# --- Check 1: the single identity source file, if present. ----------------
id_env="packaging/bundle-identity.env"
if [ -f "$id_env" ]; then
    echo "==> identity source: $id_env"
    if ! grep -q "$CANONICAL_APP_ID" "$id_env"; then
        echo "FAIL identity-source: $id_env does not carry $CANONICAL_APP_ID"
        fail=1
    fi
    for wrong in "${WRONG_APP_IDS[@]}"; do
        if grep -q "$wrong" "$id_env"; then
            echo "FAIL identity-source: $id_env carries wrong app id $wrong"
            fail=1
        fi
    done
else
    echo "==> identity source: $id_env absent (lands in P7-I3); skipping its checks"
fi

# --- Check 2: wrong app-id spellings anywhere under packaging/. ------------
if [ -d packaging ]; then
    echo "==> packaging tree: scanning for wrong app-id spellings"
    for wrong in "${WRONG_APP_IDS[@]}"; do
        hits="$(grep -rl --fixed-strings "$wrong" packaging 2>/dev/null || true)"
        if [ -n "$hits" ]; then
            echo "FAIL wrong-app-id: '$wrong' appears in:"
            note "$hits"
            fail=1
        fi
    done
else
    echo "==> packaging tree: absent (lands in P7-I3 to I6); skipping its checks"
fi

# --- Check 3: banned upstream identity strings in shippable files. ---------
# Scans packaging/**, scripts/release-*.sh, scripts/release-smoke/** and the
# release workflow. Attribution files are exempt.
echo "==> banned upstream identity strings in shippable files"
scan_paths=""
[ -d packaging ] && scan_paths="$scan_paths packaging"
[ -d scripts/release-smoke ] && scan_paths="$scan_paths scripts/release-smoke"
for f in scripts/release-artifact-smoke.sh scripts/release-artifact-smoke.ps1 \
         scripts/check-release-identity.sh scripts/check-release-rights.sh \
         .github/workflows/release.yml; do
    [ -f "$f" ] && scan_paths="$scan_paths $f"
done

if [ -n "$scan_paths" ]; then
    for banned in "${BANNED_IDENTITY[@]}"; do
        # shellcheck disable=SC2086
        while IFS= read -r hit; do
            [ -z "$hit" ] && continue
            if is_attribution "$hit"; then continue; fi
            echo "FAIL banned-identity: '$banned' appears in $hit"
            fail=1
        done <<EOF
$(grep -rl --fixed-strings "$banned" $scan_paths 2>/dev/null || true)
EOF
    done
else
    note "no shippable files to scan yet"
fi

echo "----"
echo "identity lint: canonical app id = $CANONICAL_APP_ID, display = $CANONICAL_DISPLAY, vendor = $CANONICAL_VENDOR"
if [ "$fail" -eq 0 ]; then
    echo "IDENTITY-LINT: PASS"
    exit 0
fi
echo "IDENTITY-LINT: FAIL"
exit 1
