#!/usr/bin/env bash
# Lane H corrective step, 2026-11-11, head 3cb2977. The leg's named step used --lib and matched zero tests.
# The three WI-05 tests live in the fotella bin target. Waits for the leg's DONE marker, at most 7200 s.
set -u
. "$HOME/.cargo/env"
unset FOTELLA_RAW_CORPUS FOTELLA_RAW_FULLFRAME
export RUSTUP_TOOLCHAIN=1.99.1
export CARGO_TARGET_DIR="$HOME/fotella-ci/target-3cb2977"
L="$HOME/fotella-ci/logs/2026-11-11-3cb2977"
cd "$HOME/fotella-ci/src-3cb2977" || exit 2
timeout 7200 bash -c "while [ ! -f '$L/DONE' ]; do sleep 20; done"
{ echo "host: $(hostname)  head: 3cb2977"; rustc --version; echo "+ cargo test -p fotella-app --bin fotella -- read_optional_refuses_oversized_without_reading read_optional_catches_growth_after_stat oversized_sidecar_surfaces_library_error_and_is_untouched"; } > "$L/named-bin.log"
timeout 1800 cargo test -p fotella-app --bin fotella -- read_optional_refuses_oversized_without_reading read_optional_catches_growth_after_stat oversized_sidecar_surfaces_library_error_and_is_untouched >> "$L/named-bin.log" 2>&1
echo "named-bin_exit=$?" >> "$L/named-bin.log"
touch "$L/DONE-named-bin"
