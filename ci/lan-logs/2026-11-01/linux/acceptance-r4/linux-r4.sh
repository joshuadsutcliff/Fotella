#!/bin/bash
# LAN Linux leg round 4: the tree at c12b269, clippy -D warnings and the fmt check. Working dir ~/fotella-ci/lan/r5.
set -u
. ~/.cargo/env
export RUSTUP_TOOLCHAIN=1.95
R=$HOME/fotella-ci/lan/r5
cd "$R" || exit 1
mkdir src && tar -xzf fotella-c12b269.tgz -C src; echo "untar_exit=$?"
echo "extracted_files=$(find src -type f | wc -l) ls_tree_rows=$(wc -l < ls-tree.txt)"
cut -d' ' -f2- ls-tree.txt > paths.txt
cut -d' ' -f1 ls-tree.txt > want.txt
(cd src && git hash-object --no-filters --stdin-paths < ../paths.txt > ../got.txt)
if cmp -s want.txt got.txt; then echo "INTEGRITY: all $(wc -l < want.txt) blob ids match"; else echo "INTEGRITY: MISMATCH"; diff want.txt got.txt | head; fi
cd src
rustc -V
rustup component list --toolchain 1.95 --installed
export CARGO_TARGET_DIR=$HOME/fotella-ci/lan/target-r4
nice -n 10 timeout 1500 cargo clippy --workspace --all-targets -- -D warnings > ../clippy.log 2>&1; echo "clippy_exit=$?"
tail -3 ../clippy.log
timeout 300 cargo fmt --all -- --check > ../fmt-check.log 2>&1; echo "fmt_exit=$?"
echo "fmt_diff_hunks=$(grep -c '^Diff in' ../fmt-check.log)"
