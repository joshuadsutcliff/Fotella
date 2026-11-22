#!/usr/bin/env bash
# Build and sign the Fotella update feed on the LAN build host. Uploads nothing.
# Usage: make-update-feed.sh <assets-dir> <version> <notes-file> <secret-key-path> <out-dir>
set -euo pipefail

[ "$#" -eq 5 ] || { echo "usage: $0 <assets-dir> <version> <notes-file> <secret-key-path> <out-dir>" >&2; exit 2; }
assets_dir="$1"; version="$2"; notes_file="$3"; key_file="$4"; out_dir="$5"

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
base_url="https://github.com/joshuadsutcliff/fotella-releases/releases/download/v${version}"

cargo build --release -p update-feed --manifest-path "$repo_root/Cargo.toml"
target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"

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
