#!/usr/bin/env bash
# Lane H Linux leg, 2026-11-11, head 3cb2977. Step 10 (WI-05) and G0 on plex.
# Detached: nohup nice -n 10 bash linux-leg.sh > run.log 2>&1 &
set -u
. "$HOME/.cargo/env"
unset FOTELLA_RAW_CORPUS FOTELLA_RAW_FULLFRAME
export RUSTUP_TOOLCHAIN=1.99.1
export CARGO_TARGET_DIR="$HOME/fotella-ci/target-3cb2977"
L="$HOME/fotella-ci/logs/2026-11-11-3cb2977"
cd "$HOME/fotella-ci/src-3cb2977" || exit 2
stamp() { echo "== $1 $(date -u +%FT%TZ)"; }
step() {
    local name=$1; shift
    stamp "$name"
    { echo "host: $(hostname)  head: 3cb2977"; rustc --version; echo "+ $*"; } > "$L/$name.log"
    timeout 1800 "$@" >> "$L/$name.log" 2>&1
    local rc=$?
    echo "${name}_exit=$rc" >> "$L/$name.log"
    echo "${name}_exit=$rc"
}
{ rustc -Vv; cargo -V; cargo deny --version; cc --version | head -1; python3 --version; } > "$L/toolchain.log" 2>&1
step clippy-install rustup component add clippy --toolchain 1.99.1
step sidecar cargo test -p fotella-app sidecar
step named cargo test -p fotella-app --lib -- read_optional_refuses_oversized_without_reading read_optional_catches_growth_after_stat oversized_sidecar_surfaces_library_error_and_is_untouched
step build cargo build --workspace
step test cargo test --workspace --no-fail-fast
step clippy cargo clippy --workspace --all-targets -- -D warnings
step deny cargo deny --locked check licenses bans
stamp done
touch "$L/DONE"
