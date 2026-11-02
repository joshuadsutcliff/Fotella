#!/usr/bin/env bash
# Build (if needed) and run Fotella in the foreground, for testers. Checks the
# Rust toolchain, builds through scripts/build-app.sh (the supported build,
# which also places the RAW worker beside the app), then opens the folder.
# Works from any directory; the script locates the repo from its own path.
#
# Usage: ./run-fotella.sh [--release] [folder]
#   --release  optimised build (slower first build)
#   folder     photo folder to open (default: ~/Pictures)
# Honours CARGO_TARGET_DIR. Nothing is deleted or cleaned. The index and
# thumbnails live in the user cache directory; edits write a sidecar beside
# the photo.
set -euo pipefail

# Must match `rust-version` in Cargo.toml.
MIN_RUST="1.95"

usage() {
    echo "Usage: ./run-fotella.sh [--release] [folder]   (default folder: \$HOME/Pictures)"
}

release=0
folder=""
for arg in "$@"; do
    case "$arg" in
        -h|--help) usage; exit 0 ;;
        --release) release=1 ;;
        *)
            if [[ -n "$folder" ]]; then
                echo "error: more than one folder given" >&2
                usage >&2
                exit 1
            fi
            folder="$arg"
            ;;
    esac
done

# Resolve the folder against the caller's cwd before any cd.
if [[ -z "$folder" ]]; then
    if [[ -d "$HOME/Pictures" ]]; then
        folder="$HOME/Pictures"
    else
        echo "error: no folder given and \$HOME/Pictures does not exist" >&2
        usage >&2
        exit 1
    fi
fi
if [[ ! -d "$folder" ]]; then
    echo "error: not a directory: $folder" >&2
    exit 1
fi
folder="$(cd "$folder" && pwd)"

root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

uname_s="$(uname -s)"
suffix=""
case "$uname_s" in
    Darwin) os="macOS"; quit_hint="Cmd+Q" ;;
    Linux) os="Linux"; quit_hint="the window close control" ;;
    MINGW*|MSYS*|CYGWIN*) os="Windows (Git Bash)"; quit_hint="Alt+F4"; suffix=".exe" ;;
    *) os="$uname_s"; quit_hint="the window close control" ;;
esac
echo "Detected OS: $os"

# Rust toolchain check, run from the repo root so rust-toolchain.toml applies.
if ! command -v rustc >/dev/null 2>&1; then
    echo "error: rustc not found. Install Rust from https://rustup.rs" >&2
    exit 1
fi
rust_line="$(cd "$root" && rustc --version)"
found="$(printf '%s\n' "$rust_line" | sed -n 's/^rustc \([0-9][0-9]*\.[0-9][0-9]*\).*/\1/p')"
if [[ -z "$found" ]]; then
    echo "error: could not parse the Rust version from: $rust_line" >&2
    exit 1
fi
found_major="${found%%.*}"; found_minor="${found#*.}"
min_major="${MIN_RUST%%.*}"; min_minor="${MIN_RUST#*.}"
if (( found_major < min_major || (found_major == min_major && found_minor < min_minor) )); then
    echo "error: Rust $found is older than the required $MIN_RUST. Update with: rustup update stable" >&2
    exit 1
fi
echo "Rust $found (need $MIN_RUST or later)"

build_args=()
profile=debug
if (( release )); then
    build_args+=(--release)
    profile=release
fi
"$root/scripts/build-app.sh" ${build_args[@]+"${build_args[@]}"} || { echo "error: build failed" >&2; exit 1; }

target="${CARGO_TARGET_DIR:-$root/target}"
bin="$target/$profile/fotella$suffix"
if [[ ! -f "$bin" ]]; then
    echo "error: built binary not found: $bin" >&2
    exit 1
fi

echo "Launching: $bin $folder"
echo "To quit: close the window ($quit_hint), or press Ctrl+C in this terminal."
exec "$bin" "$folder"
