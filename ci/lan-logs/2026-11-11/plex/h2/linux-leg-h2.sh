#!/usr/bin/env bash
# Lane H2 Linux leg, 2026-11-11. Clippy gate, then G0 on plex at the staged head.
# Usage: nohup nice -n 10 bash linux-leg-h2.sh HEAD > run.log 2>&1 &
# Flags as r2 (disk): CARGO_INCREMENTAL=0, CARGO_PROFILE_DEV_DEBUG=0, CARGO_PROFILE_TEST_DEBUG=0.
# The brief keeps 50 GiB free on /. A watchdog kills a step below that.
# Suite bound 3600 s. The split runs only when the single run hits its bound.
set -u
H=$1
. "$HOME/.cargo/env"
unset FOTELLA_RAW_CORPUS FOTELLA_RAW_FULLFRAME
export RUSTUP_TOOLCHAIN=1.99.1
export CARGO_TARGET_DIR="$HOME/fotella-ci/target-h2"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
L="$HOME/fotella-ci/logs/2026-11-11-$H-h2"
MINKB=$((50 * 1024 * 1024))
mkdir -p "$L"
cd "$HOME/fotella-ci/src-$H" || exit 2
stamp() { echo "== $1 $(date -u +%FT%TZ) free_kb=$(df -Pk / | awk 'NR==2{print $4}')"; }
step() {
    local name=$1 bound=$2; shift 2
    stamp "$name"
    { echo "host: $(hostname)  head: $H"; rustc --version
      echo "env: RUSTUP_TOOLCHAIN=$RUSTUP_TOOLCHAIN CARGO_INCREMENTAL=$CARGO_INCREMENTAL CARGO_PROFILE_DEV_DEBUG=$CARGO_PROFILE_DEV_DEBUG CARGO_PROFILE_TEST_DEBUG=$CARGO_PROFILE_TEST_DEBUG"
      echo "+ timeout $bound $*"; } > "$L/$name.log"
    local t0; t0=$(date +%s)
    setsid timeout "$bound" "$@" >> "$L/$name.log" 2>&1 &
    local pid=$! low=0
    while kill -0 "$pid" 2>/dev/null; do
        if [ "$(df -Pk / | awk 'NR==2{print $4}')" -lt "$MINKB" ]; then
            low=1; kill -TERM -- "-$pid" 2>/dev/null; sleep 5; kill -KILL -- "-$pid" 2>/dev/null; break
        fi
        sleep 10
    done
    wait "$pid"; local rc=$?
    [ "$low" = 1 ] && { rc=125; echo "watchdog: killed, free space under 50 GiB" >> "$L/$name.log"; }
    echo "elapsed_s=$(( $(date +%s) - t0 ))" >> "$L/$name.log"
    echo "${name}_exit=$rc" >> "$L/$name.log"
    echo "${name}_exit=$rc"
    return $rc
}
{ rustc -Vv; cargo -V; cargo deny --version; } > "$L/toolchain.log" 2>&1
step clippy-keep-going 1800 cargo clippy --workspace --all-targets --keep-going -- -D warnings
step targeted 1800 bash -c 'cargo test -p fotella-app --test index_recovery --test instance_guard --test sidecar_concurrency --test state_relocation --test watcher_wiring --no-fail-fast; a=$?; cargo test -p fotella-app --bin fotella -- capture_order; b=$?; cargo test -p fotella-catalog --lib -- immutable_probe uri_drops; c=$?; echo "parts: $a $b $c"; [ $a$b$c = 000 ]'
step build 1800 cargo build --workspace
step test 3600 cargo test --workspace --no-fail-fast
if [ "$(tail -1 "$L/test.log")" = "test_exit=124" ]; then
    step test-rest 3600 cargo test --workspace --no-fail-fast -- --skip hundred_megapixel_image_stays_within_budget
    step test-hundred-mp 3600 cargo test -p fotella-edit --test increment7_budget -- hundred_megapixel_image_stays_within_budget
fi
step clippy 1800 cargo clippy --workspace --all-targets -- -D warnings
step deny 300 cargo deny --locked check licenses bans
stamp done
du -sh "$CARGO_TARGET_DIR"
touch "$L/DONE"
