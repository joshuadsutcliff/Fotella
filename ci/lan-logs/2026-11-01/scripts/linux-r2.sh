#!/usr/bin/env bash
# Linux round 2: clippy and rustfmt components, fixed files, clippy, fmt-check, build of the committed tree.
set -u
. ~/.cargo/env
export RUSTUP_TOOLCHAIN=1.95
L=~/fotella-ci/lan/logs/acceptance-r2
mkdir -p "$L"
cd ~/fotella-ci/lan/src || exit 2
git hash-object --no-filters Cargo.lock crates/fotella-edit/Cargo.toml
rustup component add clippy rustfmt --toolchain 1.95 > "$L/rustup-components.log" 2>&1; echo "components_exit=$?"
rustup component list --toolchain 1.95 --installed
{ rustc -V; cargo build --workspace --all-targets; echo "build_exit=$?"; } > "$L/build.log" 2>&1; tail -1 "$L/build.log"
{ cargo clippy --version; cargo clippy --workspace --all-targets -- -D warnings; echo "clippy_exit=$?"; } > "$L/clippy.log" 2>&1; tail -1 "$L/clippy.log"
{ cargo fmt --all -- --check; echo "fmt_exit=$?"; } > "$L/fmt-check.log" 2>&1; tail -1 "$L/fmt-check.log"
echo "fmt-check diff hunks: $(grep -c '^Diff in' "$L/fmt-check.log")"
