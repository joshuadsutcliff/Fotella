#!/usr/bin/env bash
# Build and sign the Fotella update feed on the LAN build host. Uploads nothing.
# Usage: make-update-feed.sh <assets-dir> <version> <notes-file> <secret-key-path> <out-dir>
# With FOTELLA_FEED_SKIP_BUILD=1 the script does not run cargo: it needs a prebuilt
# update-feed binary, so a CI step that holds the signing key never compiles code.
set -euo pipefail

[ "$#" -eq 5 ] || { echo "usage: $0 <assets-dir> <version> <notes-file> <secret-key-path> <out-dir>" >&2; exit 2; }
assets_dir="$1"; version="$2"; notes_file="$3"; key_file="$4"; out_dir="$5"

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
base_url="https://github.com/joshuadsutcliff/fotella-releases/releases/download/v${version}"

target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
if [ "${FOTELLA_FEED_SKIP_BUILD:-0}" = 1 ]; then
    [ -x "$target_dir/release/update-feed" ] || { echo "error: FOTELLA_FEED_SKIP_BUILD=1 but $target_dir/release/update-feed is missing" >&2; exit 2; }
else
    cargo build --release -p update-feed --manifest-path "$repo_root/Cargo.toml"
fi

"$target_dir/release/update-feed" \
    --assets-dir "$assets_dir" \
    --version "$version" \
    --notes-file "$notes_file" \
    --base-url "$base_url" \
    --secret-key-file "$key_file" \
    --out-dir "$out_dir"

echo "Upload these files to the fotella-releases release v${version}:"
for f in latest.json latest.json.minisig; do echo "  $out_dir/$f"; done
for f in "$out_dir"/*.minisig; do
    case "$f" in */latest.json.minisig) ;; *) echo "  $f" ;; esac
done
