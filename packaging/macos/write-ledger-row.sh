#!/usr/bin/env bash
# Print the macOS Table 1 artifact-inventory row (layout note section 7.2) for
# a built dmg, as one markdown table row on stdout. Edits no file.
#
# Usage: write-ledger-row.sh <dmg> [--root <repo-root>]
#
# Refuses (exit 2) when `git status --porcelain` is non-empty. Column order:
# artifact_id | artifact_filename | target_triple | git_commit | cargo_lock_sha256
# | rustc_version | os_abi_floor | artifact_bytes | artifact_sha256
# | signing_posture | bundled_notices_verified

set -euo pipefail

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
dmg=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root) repo_root="${2:?}"; shift 2 ;;
        -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
        -*) echo "error: unknown option: $1" >&2; exit 2 ;;
        *) dmg="$1"; shift ;;
    esac
done
[ -n "$dmg" ] && [ -f "$dmg" ] || { echo "usage: $0 <dmg> [--root <repo-root>]" >&2; exit 2; }

dirty="$(git -C "$repo_root" status --porcelain)"
if [ -n "$dirty" ]; then
    echo "error: refusing: working tree is not clean (git status --porcelain is non-empty)" >&2
    exit 2
fi

# shellcheck disable=SC1091
. "$(dirname "$0")/load-identity.sh"
load_identity "$repo_root/packaging/bundle-identity.env"

commit="$(git -C "$repo_root" rev-parse --short HEAD)"
lock_sha="$(shasum -a 256 "$repo_root/Cargo.lock" | awk '{print $1}')"
rustc_v="$(rustc --version)"
bytes="$(wc -c < "$dmg" | tr -d ' ')"
sha="$(shasum -a 256 "$dmg" | awk '{print $1}')"

mnt="$(mktemp -d "${TMPDIR:-/tmp}/fotella-ledger.XXXXXX")"
attached=0
cleanup() {
    if [ "$attached" -eq 1 ]; then hdiutil detach "$mnt" -quiet || hdiutil detach -force "$mnt" -quiet || true; fi
    rmdir "$mnt" 2>/dev/null || true
}
trap cleanup EXIT
hdiutil attach -readonly -nobrowse -noverify -mountpoint "$mnt" "$dmg" -quiet
attached=1

bin="$mnt/Fotella.app/Contents/MacOS/$FOTELLA_BIN_NAME"
minos="$(otool -l "$bin" | awk '/LC_BUILD_VERSION/{found=1} found && $1=="minos"{print $2; exit}')"
[ -n "$minos" ] || { echo "error: cannot read minos from $bin" >&2; exit 2; }

spctl_out="$(spctl --assess --type execute -vv "$mnt/Fotella.app" 2>&1 || true)"
spctl_verdict="$(printf '%s\n' "$spctl_out" | grep -o -m1 -E 'accepted|rejected' || true)"
[ -n "$spctl_verdict" ] || spctl_verdict="unknown"

printf '| %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s |\n' \
    "macos-dmg" "$(basename "$dmg")" "$FOTELLA_MACOS_TARGET_TRIPLE" "$commit" "$lock_sha" \
    "$rustc_v" "macOS minos $minos" "$bytes" "$sha" \
    "adhoc-unnotarised (spctl: $spctl_verdict)" "<S02 result>"
