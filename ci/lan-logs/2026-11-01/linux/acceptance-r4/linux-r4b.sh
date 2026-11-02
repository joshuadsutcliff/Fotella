#!/bin/bash
# LAN Linux leg round 4b: c12b269 plus crates/fotella-app/src/main.rs at 209c876 (1e7c241's build inputs).
set -u
. ~/.cargo/env
export RUSTUP_TOOLCHAIN=1.95
export CARGO_TARGET_DIR=$HOME/fotella-ci/lan/target-r4
cd ~/fotella-ci/lan/r5/src || exit 1
echo "main_rs_blob=$(git hash-object --no-filters crates/fotella-app/src/main.rs)"
nice -n 10 timeout 900 cargo clippy --workspace --all-targets -- -D warnings > ../clippy-r4b.log 2>&1; echo "clippy_exit=$?"
tail -1 ../clippy-r4b.log
timeout 300 cargo fmt --all -- --check > ../fmt-check-r4b.log 2>&1; echo "fmt_exit=$?"
echo "fmt_diff_hunks=$(grep -c '^Diff in' ../fmt-check-r4b.log)"
