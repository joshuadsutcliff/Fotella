#!/usr/bin/env bash
# The supported build of the Fotella application: builds `fotella-app` (the
# `fotella` executable) and the
# isolated RAW decoder `fotella-raw-worker` (the only binary that links the
# LGPL rawler engine), places the worker beside the app executable where
# `raw::worker_path` looks for it, and fails unless both files exist.
#
# Usage: scripts/build-app.sh [--release]
# Honours CARGO_TARGET_DIR. A plain `cargo build -p fotella-app` builds the
# app alone, which starts with a "RAW support unavailable" warning.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
profile=debug
flags=()
if [[ "${1:-}" == "--release" ]]; then
    profile=release
    flags+=(--release)
fi
target="${CARGO_TARGET_DIR:-$root/target}"
out="$target/$profile"

# Static C runtime on the Windows MSVC target only (F2, WI-31). Without it both
# executables import VCRUNTIME140.dll, which the MSI does not ship, and the release
# smoke fails S02. Cargo reads this variable as the rustflags of the
# x86_64-pc-windows-msvc target alone, so macOS and Linux builds get no flag from it.
# A RUSTFLAGS variable in the environment replaces it, so leave RUSTFLAGS unset for
# a release build. A bare `cargo build` outside this script stays dynamic.
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C target-feature=+crt-static"

# Guard (WI-42 route C). Cargo reads CARGO_ENCODED_RUSTFLAGS, then RUSTFLAGS, then
# target.<triple>.rustflags. Either variable, even empty, replaces the static runtime
# flag above and brings back the VCRUNTIME140.dll import. On a Windows build, fail
# before any cargo run. Other hosts are not affected. A Windows build is a Git Bash
# host (MINGW, MSYS or CYGWIN) or a cross build whose CARGO_BUILD_TARGET is the MSVC triple.
windows_build=0
host_os="$(uname -s)"
if [[ "$host_os" == MINGW* || "$host_os" == MSYS* || "$host_os" == CYGWIN* ]]
then
    windows_build=1
fi
if [[ "${CARGO_BUILD_TARGET:-}" == *windows-msvc* ]]
then
    windows_build=1
fi
if [[ $windows_build -eq 1 ]]
then
    for var in CARGO_ENCODED_RUSTFLAGS RUSTFLAGS
    do
        if [[ -n "${!var+x}" ]]
        then
            echo "error: $var is set. Cargo reads it before the target rustflags, so it replaces the static C runtime flag and the binaries import VCRUNTIME140.dll. Unset $var and run again." >&2
            exit 1
        fi
    done
fi

cargo build --manifest-path "$root/Cargo.toml" ${flags[@]+"${flags[@]}"} -p fotella-app
cargo build --manifest-path "$root/Cargo.toml" ${flags[@]+"${flags[@]}"} \
    -p fotella-image --features rawler --bin fotella-raw-worker

suffix=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) suffix=".exe" ;; esac
app="$out/fotella$suffix"
worker="$out/fotella-raw-worker$suffix"

# Cargo writes both into the same profile directory, which is the directory
# the app's executable lives in; worker_path checks beside the executable.
status=0
for f in "$app" "$worker"; do
    if [[ -f "$f" ]]; then
        echo "built: $f"
    else
        echo "error: missing $f" >&2
        status=1
    fi
done
exit $status
