#!/usr/bin/env bash
# LAN Linux leg run, 2026-11-01. Detached: nohup nice -n 10 bash linux-run.sh > logs/run.log 2>&1 &
set -u
. ~/.cargo/env
export RUSTUP_TOOLCHAIN=1.95
L=~/fotella-ci/lan/logs
cd ~/fotella-ci/lan/src || exit 2
{ rustc -Vv; cargo -V; cc --version | head -1; python3 --version; } > "$L/toolchain.log" 2>&1
echo "== cargo-deny install $(date -u +%FT%TZ)"
if ! cargo deny --version > /dev/null 2>&1; then
    cargo install cargo-deny --locked --version 0.20.2 > "$L/cargo-deny-install.log" 2>&1
    echo "cargo_deny_install_exit=$?"
fi
cargo deny --version
echo "== build $(date -u +%FT%TZ)"
{ rustc -V; cargo build --workspace --all-targets; echo "build_exit=$?"; } > "$L/build.log" 2>&1
tail -1 "$L/build.log"
echo "== waiting for corpus $(date -u +%FT%TZ)"
while [ ! -f ~/fotella-ci/lan/corpus/.done ]; do sleep 20; done
echo "== acceptance $(date -u +%FT%TZ)"
FOTELLA_RAW_CORPUS=$HOME/fotella-ci/lan/corpus/raw FOTELLA_ACCEPT_LOG_DIR="$L/acceptance" \
    bash scripts/platform-ci-acceptance.sh --corpus > "$L/acceptance.log" 2>&1
echo "acceptance_exit=$?"
echo "== tester shortcut $(date -u +%FT%TZ)"
timeout 90 ./run-fotella.sh "$HOME/fotella-ci/lan/corpus/raw" > "$L/run-fotella.log" 2>&1
echo "run_fotella_exit=$?" | tee -a "$L/run-fotella.log"
echo "== done $(date -u +%FT%TZ)"
