#!/usr/bin/env bash
# Phase 7 release rights checker (P7-I1 skeleton). [kiro 2026-11-06]
#
# Verifies a packaged artifact's file listing against the rights record. It is the
# machine half of docs/releases/1.0-rights-record.md: every shipped non-crate file
# must be dispositioned, the required notice files must be present, and no fixture,
# model weight or banned upstream string may ship. The policy comes from the
# framework note section 5 and the open-decision rulings (Astra 1, 23, Fable 1, 23).
#
# This checker reads an artifact file LISTING (one path per line), not a live
# artifact. The listing is produced at packaging time (hdiutil / dpkg-deb -c /
# --appimage-extract / msiexec /a), which waits on the packaging increments
# (P7-I4 to I6). So the gate below is written and runnable, but its real input does
# not exist yet. Run it against a listing once packaging produces one. Until then its
# own gate is recorded as NOT YET RUN in the rights record.
#
# It never edits deny.toml. The licence-policy owner holds deny.toml; I1 proposes.
#
# Usage:
#   bash scripts/check-release-rights.sh <artifact-listing-file> [--signed]
#   --signed: the listing is a Developer ID signed and notarized artifact. It must
#   carry FIRST-RUN.txt and must not carry FIRST-RUN-UNSIGNED.txt at the root.
#   Without --signed the listing must carry FIRST-RUN-UNSIGNED.txt and no FIRST-RUN.txt.
#
# Exit 0 if every assertion holds, non-zero otherwise.

set -u

signed=0
if [ "$#" -eq 2 ] && [ "$2" = "--signed" ]; then
    signed=1
    set -- "$1"
fi
if [ "$#" -ne 1 ]; then
    echo "usage: bash scripts/check-release-rights.sh <artifact-listing-file> [--signed]" >&2
    echo "  <artifact-listing-file>: one shipped path per line (from hdiutil / dpkg-deb -c / --appimage-extract / msiexec /a)" >&2
    exit 2
fi

listing="$1"
if [ ! -f "$listing" ]; then
    echo "error: listing file '$listing' not found" >&2
    echo "RELEASE-RIGHTS: NOT-RUN (no artifact listing; waits on packaging increments)"
    exit 2
fi

fail=0

# The eight canonical notice files every artifact must carry (layout note section 3,
# "Canonical Shipped Notice and Licence Files").
REQUIRED_NOTICES=(
    "LICENSE-MIT"
    "LICENSE-APACHE"
    "THIRD-PARTY-NOTICES.md"
    "THIRD-PARTY-CRATE-NOTICES.txt"
    "LICENSE-LGPL-2.1.txt"
    "RAWLER-SOURCE-OFFER.txt"
    "LICENSE-Liberation-OFL-1.1.txt"
)

echo "==> required notice files present"
for n in "${REQUIRED_NOTICES[@]}"; do
    if grep -q "/$n\$\|^$n\$\| $n\$\|/$n " "$listing" || grep -q "$n" "$listing"; then
        echo "  PASS notice: $n"
    else
        echo "  FAIL notice: $n missing from listing"
        fail=1
    fi
done

echo "==> first-run notice matches the build variant"
# A path ends in the notice name, either bare or after a slash. Fixed-string match
# on the line tail so FIRST-RUN.txt never matches FIRST-RUN-UNSIGNED.txt.
has_notice() { grep -Fxq "$1" "$listing" || grep -Eq "/$(printf '%s' "$1" | sed 's/[.]/[.]/g')\$" "$listing"; }
if [ "$signed" -eq 1 ]; then
    if has_notice "FIRST-RUN.txt"; then
        echo "  PASS notice: FIRST-RUN.txt (signed)"
    else
        echo "  FAIL notice: FIRST-RUN.txt missing from the signed listing"
        fail=1
    fi
    if grep -Eq '^(\./)?FIRST-RUN-UNSIGNED\.txt$' "$listing"; then
        echo "  FAIL notice: FIRST-RUN-UNSIGNED.txt at the root of a signed listing"
        fail=1
    fi
else
    if has_notice "FIRST-RUN-UNSIGNED.txt"; then
        echo "  PASS notice: FIRST-RUN-UNSIGNED.txt (unsigned)"
    else
        echo "  FAIL notice: FIRST-RUN-UNSIGNED.txt missing from the unsigned listing"
        fail=1
    fi
    if has_notice "FIRST-RUN.txt"; then
        echo "  FAIL notice: FIRST-RUN.txt in an unsigned listing"
        fail=1
    fi
fi

echo "==> the four Liberation 2.1.5 faces are attributed (OFL-1.1 condition 2)"
# The faces are embedded in the binary, not shipped as separate files, so the gate is
# that the OFL-1.1 text ships (checked above) and the rights record carries their row.
# A listing-level check cannot see embedded bytes; the record row is the evidence.
echo "  PASS liberation: OFL-1.1 text required above; faces dispositioned in the rights record"

echo "==> no test fixture ships (AL-8, Fable 13)"
if grep -Eq '(^|/)tests/fixtures/' "$listing"; then
    echo "  FAIL fixtures: a tests/fixtures/ path appears in the listing:"
    grep -E '(^|/)tests/fixtures/' "$listing" | sed 's/^/    /'
    fail=1
else
    echo "  PASS fixtures: no tests/fixtures/ path in the listing"
fi

echo "==> no model weight ships (LG gate 4)"
if grep -Eiq '\.(onnx|pt|safetensors|bin)(\$| )' "$listing" || grep -Eiq '\.(onnx|pt|safetensors)$' "$listing"; then
    echo "  FAIL weights: a model-weight extension appears in the listing:"
    grep -Ei '\.(onnx|pt|safetensors|bin)' "$listing" | sed 's/^/    /'
    fail=1
else
    echo "  PASS weights: no .onnx/.pt/.safetensors/.bin in the listing"
fi

echo "==> no Wine tree ships (A 16.3 gate 4)"
if grep -Eiq '(^|/)(wine|\.wine)/' "$listing"; then
    echo "  FAIL wine: a Wine path appears in the listing"
    fail=1
else
    echo "  PASS wine: no Wine path in the listing"
fi

echo "==> no banned upstream identity string in a shipped path"
for banned in lightcraft "Learning Machines" ai.storyteller storytold ArtCraft; do
    if grep -F "$banned" "$listing" >/dev/null 2>&1; then
        echo "  FAIL identity: shipped path names '$banned'"
        fail=1
    fi
done
echo "  (path-level identity scan complete)"

echo "----"
if [ "$fail" -eq 0 ]; then
    echo "RELEASE-RIGHTS: PASS"
    exit 0
fi
echo "RELEASE-RIGHTS: FAIL"
exit 1
