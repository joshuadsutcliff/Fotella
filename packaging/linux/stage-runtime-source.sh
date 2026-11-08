#!/usr/bin/env bash
# Stage the corresponding-source release assets for the pinned AppImage runtime.
#
# Downloads (HTTPS, curl), verifies each against a hardcoded SHA-256 (exit 2 on
# mismatch), and writes to --out <dir>:
#   type2-runtime-fedfad51.tar.gz   type2-runtime source at the pinned commit
#   fuse-3.15.0.tar.xz              libfuse 3.15.0 (LGPL-2.1 lib/)
#   squashfuse-0.5.2.tar.gz         squashfuse 0.5.2
#   RUNTIME-SOURCE-AND-RELINK.txt   copy of packaging/licenses/ file
#   SHA256SUMS
# These files are attached to the GitHub release next to the AppImage.
#
# NOTE: GitHub codeload/archive tarballs are NOT guaranteed byte-stable. On a
# mismatch for those two assets this script says so; the staged copy that was
# actually published with a release is then the canonical one, and the SHAs in
# RUNTIME-SOURCE-AND-RELINK.txt must be updated to the staged copy.
#
# Usage: bash packaging/linux/stage-runtime-source.sh --out <dir>

set -u

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
out_dir=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --out) out_dir="${2:?}"; shift 2 ;;
        -h|--help) sed -n '2,19p' "$0"; exit 0 ;;
        *) echo "error: unknown option: $1" >&2; exit 2 ;;
    esac
done
[ -n "$out_dir" ] || { echo "error: --out <dir> is required" >&2; exit 2; }

notice="$repo_root/packaging/licenses/RUNTIME-SOURCE-AND-RELINK.txt"
[ -f "$notice" ] || { echo "error: $notice not found" >&2; exit 2; }
mkdir -p "$out_dir" || exit 2

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
    else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

# name|url|sha256|byte-stable (yes/no)
assets='type2-runtime-fedfad51.tar.gz|https://codeload.github.com/AppImage/type2-runtime/tar.gz/fedfad51acc2860b2916a1eef32ba4a500ff31ef|e27ea3c837e9c660e1a9a2993b673ae93bbb53077330efba8654031e302d4e8e|no
fuse-3.15.0.tar.xz|https://github.com/libfuse/libfuse/releases/download/fuse-3.15.0/fuse-3.15.0.tar.xz|70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0|yes
squashfuse-0.5.2.tar.gz|https://github.com/vasi/squashfuse/archive/0.5.2.tar.gz|db0238c5981dabbd80ee09ae15387f390091668ca060a7bc38047912491443d3|no'

fail=0
while IFS='|' read -r name url want stable; do
    dest="$out_dir/$name"
    echo "==> fetching $name"
    if ! curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$dest" "$url"; then
        echo "error: download failed: $url" >&2; fail=1; continue
    fi
    got="$(sha256_of "$dest")"
    if [ "$got" != "$want" ]; then
        echo "error: SHA-256 mismatch for $name: got $got, expected $want" >&2
        if [ "$stable" = "no" ]; then
            echo "note: GitHub-generated tarballs are not guaranteed byte-stable. The staged release asset is the canonical copy; update the SHA here and in RUNTIME-SOURCE-AND-RELINK.txt only after confirming the contents match the pinned source." >&2
        fi
        rm -f "$dest"; fail=1; continue
    fi
    echo "    ok $got"
done <<< "$assets"
[ "$fail" -eq 0 ] || exit 2

cp "$notice" "$out_dir/RUNTIME-SOURCE-AND-RELINK.txt" || exit 2
( cd "$out_dir" && for f in type2-runtime-fedfad51.tar.gz fuse-3.15.0.tar.xz squashfuse-0.5.2.tar.gz RUNTIME-SOURCE-AND-RELINK.txt; do
      printf '%s  %s\n' "$(sha256_of "$f")" "$f"; done > SHA256SUMS ) || exit 2
echo "==> staged to $out_dir"
cat "$out_dir/SHA256SUMS"
