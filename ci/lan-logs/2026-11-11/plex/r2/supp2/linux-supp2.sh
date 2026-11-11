#!/usr/bin/env bash
# Lane H Linux leg r2 supplementary 2, corrected package fotella-edit, 2026-11-11, head 3cb2977. Step 10 (WI-05) and G0 on plex.
# Attempt 1 filled / (ENOSPC at 11:24Z, target dir 52 GiB with full debuginfo).
# r2 ruling: CARGO_INCREMENTAL=0, CARGO_PROFILE_DEV_DEBUG=0, CARGO_PROFILE_TEST_DEBUG=0.
# The gate commands are unchanged. A watchdog kills a step when free space on / drops below 8 GiB.
# Detached: nohup nice -n 10 bash linux-leg-r2.sh > run.log 2>&1 &
set -u
. "$HOME/.cargo/env"
unset FOTELLA_RAW_CORPUS FOTELLA_RAW_FULLFRAME
export RUSTUP_TOOLCHAIN=1.99.1
export CARGO_TARGET_DIR="$HOME/fotella-ci/target-3cb2977-r2"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
L="$HOME/fotella-ci/logs/2026-11-11-3cb2977-r2/supp2"
MINKB=$((8 * 1024 * 1024))
cd "$HOME/fotella-ci/src-3cb2977" || exit 2
stamp() { echo "== $1 $(date -u +%FT%TZ) free_kb=$(df -Pk / | awk 'NR==2{print $4}')"; }
step() {
    local name=$1; shift
    stamp "$name"
    { echo "host: $(hostname)  head: 3cb2977"; rustc --version
      echo "env: RUSTUP_TOOLCHAIN=$RUSTUP_TOOLCHAIN CARGO_INCREMENTAL=$CARGO_INCREMENTAL CARGO_PROFILE_DEV_DEBUG=$CARGO_PROFILE_DEV_DEBUG CARGO_PROFILE_TEST_DEBUG=$CARGO_PROFILE_TEST_DEBUG"
      echo "+ $*"; } > "$L/$name.log"
    setsid timeout 1800 "$@" >> "$L/$name.log" 2>&1 &
    local pid=$! low=0
    while kill -0 "$pid" 2>/dev/null; do
        if [ "$(df -Pk / | awk 'NR==2{print $4}')" -lt "$MINKB" ]; then
            low=1; kill -TERM -- "-$pid" 2>/dev/null; sleep 5; kill -KILL -- "-$pid" 2>/dev/null; break
        fi
        sleep 10
    done
    wait "$pid"; local rc=$?
    [ "$low" = 1 ] && { rc=125; echo "watchdog: killed, free space under 8 GiB" >> "$L/$name.log"; }
    echo "${name}_exit=$rc" >> "$L/$name.log"
    echo "${name}_exit=$rc"
}
# The r2 test step hit the 1800 s bound inside hundred_megapixel_image_stays_within_budget.
# The split below covers the same test set in two bounded runs.
mkdir -p "$L"
timeout 3600 bash -c 'while [ ! -f "$HOME/fotella-ci/logs/2026-11-11-3cb2977-r2/supp/DONE" ]; do sleep 20; done'
step test-hundred-mp cargo test -p fotella-edit --test increment7_budget -- hundred_megapixel_image_stays_within_budget
stamp done
touch "$L/DONE"
