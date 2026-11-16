#!/usr/bin/env bash
# Phase 1 platform acceptance harness. [claude-code 2026-10-31]
#
# One command per OS (macOS, Linux, Windows under Git Bash) that checks the
# build, the suite, the lints, the licence policy (licences, bans, the hypher GPL gate), the RAW worker budget and
# the capability probes, prints one result line per check, never stops at the
# first failure, and exits non-zero if any REQUIRED check fails.
#
# Usage: bash scripts/platform-ci-acceptance.sh [--corpus] [--display-e2e] [--thumb-bench]
#
# Opt-in switches (each runs only its own named tests, never blanket --ignored):
#   --display-e2e  or FOTELLA_ACCEPT_DISPLAY_E2E=1  live-display end-to-end test
#                  (needs a window server, a display and permission to open a window)
#   --thumb-bench  or FOTELLA_ACCEPT_THUMB_BENCH=1  thumbnail benchmark (release build)
#   --corpus       or FOTELLA_ACCEPT_CORPUS=1       RAW corpus rows. Also switched on
#                  whenever FOTELLA_RAW_CORPUS is set. Once on, a missing corpus or a
#                  manifest mismatch is a FAIL, never a quiet pass.
# A switched-on opt-in check is REQUIRED for that run. A switched-off one prints SKIP
# with the reason and proves nothing.
#
# Other environment:
#   FOTELLA_ACCEPT_LOG_DIR  per-check logs (default target/acceptance-logs)
#   FOTELLA_RAW_CORPUS      corpus directory, verified against ci/raw-corpus/manifest.json
#
# Results: PASS, FAIL, SKIP (with reason), ADVISORY-FAIL (reported, not required).
# No `set -e`: every check runs and records its own status.

set -u

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root" || exit 2
log_dir="${FOTELLA_ACCEPT_LOG_DIR:-$root/target/acceptance-logs}"
mkdir -p "$log_dir"

want_display="${FOTELLA_ACCEPT_DISPLAY_E2E:-0}"
want_bench="${FOTELLA_ACCEPT_THUMB_BENCH:-0}"
want_corpus="${FOTELLA_ACCEPT_CORPUS:-0}"
for arg in "$@"; do
    case "$arg" in
        --display-e2e) want_display=1 ;;
        --thumb-bench) want_bench=1 ;;
        --corpus) want_corpus=1 ;;
        -h|--help) sed -n '2,26p' "$0"; exit 0 ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done
if [ -n "${FOTELLA_RAW_CORPUS:-}" ]; then want_corpus=1; fi

os="$(uname -s)"
exe=""
case "$os" in MINGW*|MSYS*|CYGWIN*) exe=".exe" ;; esac

results=()      # "RESULT|name|seconds|detail"
required_fail=0

record() { # result name seconds detail
    local line
    line="$(printf '%-13s %-22s %5ss  %s' "$1" "$2" "$3" "$4")"
    echo "$line"
    results+=("$line")
    if [ "$1" = "FAIL" ]; then required_fail=1; fi
}

show_tail() { # log
    echo "      ---- last 25 lines of $1 ----"
    tail -n 25 "$1" | sed 's/^/      | /'
    echo "      ---- end ----"
}

# run_check NAME KIND COMMAND...   KIND = required | advisory
# PASS when the command exits 0. Output goes to $log_dir/NAME.log.
run_check() {
    local name="$1" kind="$2"; shift 2
    local log="$log_dir/$name.log" t0=$SECONDS st
    echo "==> $name: $*"
    "$@" > "$log" 2>&1
    st=$?
    local dt=$((SECONDS - t0))
    if [ "$st" -eq 0 ]; then
        record PASS "$name" "$dt" "exit 0 ($log)"
    elif [ "$kind" = advisory ]; then
        record ADVISORY-FAIL "$name" "$dt" "exit $st, not required ($log)"
    else
        record FAIL "$name" "$dt" "exit $st ($log)"
        show_tail "$log"
    fi
}

# run_one_test NAME COMMAND...  PASS only if exit 0 AND the log shows exactly
# "1 passed", so a filter that matched nothing cannot pass as "0 passed".
run_one_test() {
    local name="$1"; shift
    local log="$log_dir/$name.log" t0=$SECONDS st
    echo "==> $name: $*"
    "$@" > "$log" 2>&1
    st=$?
    local dt=$((SECONDS - t0))
    if [ "$st" -eq 0 ] && grep -q "test result: ok. 1 passed" "$log"; then
        record PASS "$name" "$dt" "exit 0, 1 passed ($log)"
    elif [ "$st" -eq 0 ]; then
        record FAIL "$name" "$dt" "exit 0 but the named test did not run and pass ($log)"
        show_tail "$log"
    else
        record FAIL "$name" "$dt" "exit $st ($log)"
        show_tail "$log"
    fi
}

# run_n_tests NAME N COMMAND...  run_one_test for a group: PASS only if exit 0
# AND the log shows exactly "N passed".
run_n_tests() {
    local name="$1" want="$2"; shift 2
    local log="$log_dir/$name.log" t0=$SECONDS st
    echo "==> $name: $*"
    "$@" > "$log" 2>&1
    st=$?
    local dt=$((SECONDS - t0))
    if [ "$st" -eq 0 ] && grep -q "test result: ok. $want passed" "$log"; then
        record PASS "$name" "$dt" "exit 0, $want passed ($log)"
    elif [ "$st" -eq 0 ]; then
        record FAIL "$name" "$dt" "exit 0 but not exactly $want tests ran and passed ($log)"
        show_tail "$log"
    else
        record FAIL "$name" "$dt" "exit $st ($log)"
        show_tail "$log"
    fi
}

echo "# fotella platform acceptance, $(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "# host $(uname -srm), repo $root"
echo "# $(cargo --version 2>&1), $(rustc --version 2>&1)"
echo "# logs $log_dir"
echo "# switches: display_e2e=$want_display thumb_bench=$want_bench corpus=$want_corpus"
echo

# 1. Build both binaries, the supported way (app plus worker beside it).
run_check build-binaries required bash scripts/build-app.sh

# 2. Workspace suite. Ignored tests stay ignored here.
run_check workspace-suite required cargo test --workspace --no-fail-fast

# 3. Panic log: the hook test and the scripted work-path run must leave an
#    empty panic log (also in the suite; listed separately so it is visible).
run_check panic-log required cargo test -p fotella-core --test panic_log --test edit_path_panic_log

# 4. Lints. Clippy is the repo convention (book/src/building.md). rustfmt is
#    advisory: the tree has known pre-existing drift
#    (docs/reviews/2026-10-30-phase0-render.md).
run_check clippy required cargo clippy --workspace --all-targets -- -D warnings
run_check fmt-check advisory cargo fmt --all -- --check

# 5. Licence policy (deny.toml). Not-allowed or unlicensed crates are errors.
if cargo deny --version > /dev/null 2>&1; then
    echo "# $(cargo deny --version)"
    run_check licences required cargo deny --locked check licenses
else
    record FAIL licences 0 "cargo-deny not installed; install with: cargo install cargo-deny --locked --version 0.20.2"
fi

# 5b. Licence scope: deny.toml has to allow LGPL-2.1 globally (no per-crate
#     exceptions), so prove rawler stays out of the app binary's normal graph.
scope_log="$log_dir/licence-scope.log"
t0=$SECONDS
echo "==> licence-scope: cargo tree -p fotella-app -e normal --prefix none --target all"
if cargo tree -p fotella-app -e normal --prefix none --target all > "$scope_log" 2>&1; then
    if grep -q '^rawler ' "$scope_log"; then
        record FAIL licence-scope $((SECONDS - t0)) "rawler (LGPL-2.1) is in the fotella app graph ($scope_log)"
    else
        record PASS licence-scope $((SECONDS - t0)) "rawler absent from fotella-app normal deps ($scope_log)"
    fi
else
    record FAIL licence-scope $((SECONDS - t0)) "cargo tree failed ($scope_log)"
    show_tail "$scope_log"
fi

# 5c. Licence bans (deny.toml [bans]): a cargo-deny feature ban on hypher/slovak,
#     which is GPL-2.0-or-later data that `check licenses` cannot see because
#     hypher's crate licence is permissive (docs/licence-gates.md, gate 1).
if cargo deny --version > /dev/null 2>&1; then
    run_check licence-bans required cargo deny --locked check bans
else
    record FAIL licence-bans 0 "cargo-deny not installed; install with: cargo install cargo-deny --locked --version 0.20.2"
fi

# 5e. Crate status (plan WI-21): every shipped crate in docs/crate-status.toml
#     is in the fotella-app closure, and no reserved crate is.
run_check crate-reachability required bash scripts/check-crate-reachability.sh

# 5d. RustSec advisory database check. Exceptions require an advisory id and
#     a reason in deny.toml [advisories].
if cargo deny --version > /dev/null 2>&1; then
    run_check advisories required cargo deny --locked check advisories
else
    record FAIL advisories 0 "cargo-deny not installed; install with: cargo install cargo-deny --locked --version 0.20.2"
fi

# 5e. Hyphenation GPL gate: independent feature walk, so the ban above is not the
#     only line of defence. hyphenation_verdict LOGFILE EXIT_CODE echoes
#     "PASS <detail>" or "FAIL <detail>".
#       exit 0 with a line containing: hypher feature "slovak"  -> FAIL
#       exit 0 without it                                        -> PASS (slovak off)
#       non-zero, log has "did not match any packages" or
#         "nothing to print"                                     -> PASS (hypher absent)
#       any other non-zero                                       -> FAIL
hyphenation_verdict() {
    local logf="$1" st="$2"
    if [ "$st" -eq 0 ]; then
        if grep -q 'hypher feature "slovak"' "$logf"; then
            echo "FAIL hypher feature \"slovak\" is enabled (GPL-2.0-or-later hyphenation data)"
        else
            echo "PASS hypher present, slovak off"
        fi
    elif grep -q -e 'did not match any packages' -e 'nothing to print' "$logf"; then
        echo "PASS hypher absent from the graph"
    else
        echo "FAIL cargo tree failed with exit $st"
    fi
}
hyph_log="$log_dir/hyphenation-gpl.log"
t0=$SECONDS
echo "==> hyphenation-gpl: cargo tree --workspace -e features -i hypher --target all"
cargo tree --workspace -e features -i hypher --target all > "$hyph_log" 2>&1
hyph_st=$?
hyph_verdict="$(hyphenation_verdict "$hyph_log" "$hyph_st")"
hyph_result="${hyph_verdict%% *}"
hyph_detail="${hyph_verdict#* }"
record "$hyph_result" hyphenation-gpl $((SECONDS - t0)) "$hyph_detail ($hyph_log)"
if [ "$hyph_result" = FAIL ]; then show_tail "$hyph_log"; fi

# 6. RAW worker budget: the supervisor kills a worker that crosses its memory
#    ceiling. The test exists for macOS and Linux; Windows has no such test yet.
case "$os" in
    Darwin|Linux)
        run_one_test raw-worker-budget cargo test -p fotella-image --test raw_worker -- \
            --exact worker_memory_ceiling_is_enforced ;;
    *)
        record SKIP raw-worker-budget 0 "worker_memory_ceiling_is_enforced is compiled only on macos and linux (cfg in crates/fotella-image/tests/raw_worker.rs); not applicable on $os" ;;
esac

# 7. Capability probes through the app's own entry point,
#    crates/fotella-app/src/capabilities.rs probe_all. The binary has no
#    headless flag that prints the report and exits (main.rs prints the lines
#    and then opens the gallery window), so the probe runs through the app's
#    own aggregation test, which prints every ci line and fails on not_probed.
run_one_test capability-probes cargo test -p fotella-app --bin fotella -- --exact --nocapture \
    --test-threads=1 capabilities::tests::the_aggregated_set_leaves_nothing_not_probed

# 8. Opt-in: live-display end-to-end.
if [ "$want_display" = 1 ]; then
    run_one_test display-e2e cargo test -p fotella-app --test display_e2e -- --exact --ignored \
        --nocapture display_patch_set_matches_monitor_transform
else
    record SKIP display-e2e 0 "not requested (--display-e2e or FOTELLA_ACCEPT_DISPLAY_E2E=1); needs a window server and a display, so it is not run headless"
fi

# 9. Opt-in: thumbnail benchmark.
if [ "$want_bench" = 1 ]; then
    run_one_test thumb-bench cargo test -p fotella-app --release --bin fotella -- --exact --ignored \
        --nocapture thumb_bench::thumb_bench
else
    record SKIP thumb-bench 0 "not requested (--thumb-bench or FOTELLA_ACCEPT_THUMB_BENCH=1)"
fi

# 10. Opt-in: RAW corpus rows. Once requested, an absent corpus is a FAIL.
if [ "$want_corpus" = 1 ]; then
    corpus="${FOTELLA_RAW_CORPUS:-}"
    if [ -z "$corpus" ]; then
        record FAIL raw-corpus 0 "CORPUS REQUESTED BUT FOTELLA_RAW_CORPUS IS NOT SET; no corpus rows ran"
    elif [ ! -d "$corpus" ]; then
        record FAIL raw-corpus 0 "CORPUS REQUESTED BUT $corpus IS NOT A DIRECTORY; no corpus rows ran"
    else
        py=""
        for c in python3 python; do
            if "$c" -c 'import sys' > /dev/null 2>&1; then py="$c"; break; fi
        done
        if [ -z "$py" ]; then
            record FAIL raw-corpus-manifest 0 "no usable Python to run scripts/raw-corpus.py verify"
        else
            run_check raw-corpus-manifest required "$py" scripts/raw-corpus.py verify \
                --corpus "$corpus" --manifest ci/raw-corpus/manifest.json
        fi
        export FOTELLA_RAW_CORPUS="$corpus"
        for row in row_0_4_dng_edit_restart_reopen_v2_editable_and_export \
                   row_0_4_raf_edit_restart_reopen_v2_editable_and_export \
                   row_0_4_preview_to_export_pixel_check_dng \
                   row_0_4_preview_to_export_pixel_check_raf; do
            run_one_test "corpus-${row#row_0_4_}" cargo test -p fotella-app --test phase0_integrity_e2e \
                --no-fail-fast -- --exact --include-ignored "$row"
        done
        run_one_test corpus-family-inventory cargo test -p fotella-app --bin fotella --no-fail-fast -- \
            --exact --include-ignored raw::tests::corpus_raw_families_map_to_the_isolated_worker
        run_n_tests corpus-cr3-bodies 16 cargo test -p fotella-image --test raw_corpus_rows \
            --no-fail-fast -- --test-threads=1 --include-ignored
        run_n_tests corpus-vendor-inventory 9 cargo test -p fotella-app --bin fotella --no-fail-fast -- \
            --include-ignored raw::tests::corpus_vendor_
    fi
else
    record SKIP raw-corpus 0 "not requested (--corpus, FOTELLA_ACCEPT_CORPUS=1 or FOTELLA_RAW_CORPUS); corpus rows are NOT proven by this run"
fi

# Capability summary, from the probe run's own lines.
cap_log="$log_dir/capability-probes.log"
cap() { # key -> the ci line for it, or a not-reported marker
    local l
    # The first println can share a line with libtest's "test NAME ... ".
    l="$(grep -oE "capability=$1 .*" "$cap_log" 2>/dev/null | head -n 1)"
    if [ -n "$l" ]; then echo "${l#capability=$1 }"; else echo "NOT REPORTED (probe run produced no line)"; fi
}
detail() { # key -> the typed detail line the probe test prints, if any
    grep -oE "(^| )$1: .*" "$cap_log" 2>/dev/null | head -n 1 | sed -E "s/^ ?$1: //"
}
echo
echo "== capability summary (from crates/fotella-app/src/capabilities.rs probe_all) =="
for k in display_icc display_bounds gpu_adapter trash open reveal print_spool worker_rss thumbnail_cache free_disk; do
    case "$k" in
        display_icc|display_bounds) group=display ;;
        gpu_adapter) group=graphics ;;
        trash|open|reveal) group=desktop ;;
        print_spool) group=print ;;
        worker_rss) group=worker-mem ;;
        thumbnail_cache) group=cache ;;
        free_disk) group=disk ;;
    esac
    printf '%-10s %-16s %s\n' "$group" "$k" "$(cap "$k")"
    d="$(detail "$k")"
    if [ -n "$d" ] && [ "${d#available}" = "$d" ]; then printf '%-10s %-16s   detail: %s\n' "" "" "$d"; fi
done
gpu_line="$(cap gpu_adapter)"
gpu_class="${gpu_line#*class=}"; gpu_class="${gpu_class%% *}"
case "$gpu_line" in
    *"class=hardware"*) echo "graphics adapter class: hardware (counts toward real-hardware GPU checks)" ;;
    *"class=software"*|*"class=paravirtual"*)
        echo "graphics adapter class: $gpu_class -> software/paravirtual coverage only, NOT a real-hardware GPU result" ;;
    *"class=unknown"*) echo "graphics adapter class: unknown -> not counted as real hardware" ;;
    *) echo "graphics adapter class: none reported" ;;
esac
echo "note: unavailable lines carry reason=<unsupported|denied|failed|not_probed>; the app has no headless --capabilities flag, so this summary comes from the probe test's output."

echo
echo "== results =="
for r in "${results[@]}"; do echo "$r"; done
echo
if [ "$required_fail" -ne 0 ]; then
    echo "ACCEPTANCE: FAIL (one or more required checks failed)"
    exit 1
fi
echo "ACCEPTANCE: PASS (every required check passed; SKIP lines are not proven)"
exit 0
