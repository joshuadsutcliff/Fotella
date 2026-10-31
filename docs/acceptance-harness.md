# Phase 1 acceptance harness and licence policy

[claude-code 2026-10-31]

Two files: `scripts/platform-ci-acceptance.sh` (the per-OS acceptance command) and `deny.toml`
(the cargo-deny licence policy). Neither is wired into `.github/workflows/ci.yml`; the lane that
owns that file adds the step.

## Running it

```sh
bash scripts/platform-ci-acceptance.sh                 # required checks, opt-ins SKIP
bash scripts/platform-ci-acceptance.sh --corpus        # plus RAW corpus rows (needs FOTELLA_RAW_CORPUS)
bash scripts/platform-ci-acceptance.sh --display-e2e   # plus live-display e2e (needs a GUI session)
bash scripts/platform-ci-acceptance.sh --thumb-bench   # plus the thumbnail benchmark (release)
```

The same switches exist as `FOTELLA_ACCEPT_CORPUS=1`, `FOTELLA_ACCEPT_DISPLAY_E2E=1` and
`FOTELLA_ACCEPT_THUMB_BENCH=1`. Setting `FOTELLA_RAW_CORPUS` also switches the corpus check on.
Logs go to `target/acceptance-logs/<check>.log` (override with `FOTELLA_ACCEPT_LOG_DIR`). On
Windows run it under Git Bash.

Each check prints one line, `PASS`, `FAIL`, `SKIP` (with the reason) or `ADVISORY-FAIL`, and the
run never stops at the first failure. A failing check also prints the tail of its log. The script
exits 1 if any required check failed and 0 only when every required check passed. `SKIP` lines are
not proven by that run.

## Checks

| Check | Required | Command |
|---|---|---|
| build-binaries | yes | `bash scripts/build-app.sh` (app plus `fotella-raw-worker` beside it) |
| workspace-suite | yes | `cargo test --workspace --no-fail-fast` (ignored tests stay ignored) |
| panic-log | yes | `cargo test -p fotella-core --test panic_log --test edit_path_panic_log` |
| clippy | yes | `cargo clippy --workspace --all-targets -- -D warnings` (book/src/building.md) |
| fmt-check | no, advisory | `cargo fmt --all -- --check`; known pre-existing drift (docs/reviews/2026-10-30-phase0-render.md) |
| licences | yes | `cargo deny --locked check licenses` |
| licence-scope | yes | `cargo tree -p fotella-app -e normal --prefix none --target all` must not list `rawler` |
| raw-worker-budget | yes | `cargo test -p fotella-image --test raw_worker -- --exact worker_memory_ceiling_is_enforced` (macOS, Linux; FAIL on Windows, where no such test is compiled) |
| capability-probes | yes | `cargo test -p fotella-app --bin fotella -- --exact --nocapture --test-threads=1 capabilities::tests::the_aggregated_set_leaves_nothing_not_probed` |
| display-e2e | opt-in | `cargo test -p fotella-app --test display_e2e -- --exact --ignored display_patch_set_matches_monitor_transform` |
| thumb-bench | opt-in | `cargo test -p fotella-app --release --bin fotella -- --exact --ignored thumb_bench::thumb_bench` |
| raw-corpus | opt-in | `scripts/raw-corpus.py verify` against `ci/raw-corpus/manifest.json`, then the four `row_0_4_*` rows and the family inventory row, each by exact name |

Single-test checks pass only when the log shows `test result: ok. 1 passed`, so a filter that
matches nothing cannot pass as "0 passed".

The corpus check is not required by default, matching the separate fixture job in CI. Once switched
on, an unset or missing `FOTELLA_RAW_CORPUS` is a `FAIL` with a loud reason and the run exits 1.

`scripts/verify-decoder-rss.sh` (peak RSS of the worker over real RAW files) is not called: it
needs a corpus at a machine-specific path and runs `git` internally. Run it by hand when measuring.

## Capability summary

The app has no headless flag that prints its capability report and exits: `main.rs` prints the
`ci_lines()` and then opens the gallery window. The harness therefore drives the app's own
aggregation, `crates/fotella-app/src/capabilities.rs` `probe_all`, through its test, which prints
every capability line and fails if any is left `not_probed`. The summary groups the lines as
display (`display_icc`, `display_bounds`), graphics (`gpu_adapter`, with `class=hardware`,
`software`, `paravirtual` or `unknown`), desktop (`trash`, `open`, `reveal`), print
(`print_spool`), worker memory (`worker_rss`), cache (`thumbnail_cache`) and disk (`free_disk`).
Unavailable lines carry `reason=unsupported|denied|failed|not_probed`. A software or paravirtual
adapter is reported as such and never counts as a real-hardware GPU result.

## Licence policy

Tool: **cargo-deny 0.20.2**, installed with `cargo install cargo-deny --locked` on 2026-10-31.

Licence read: **MIT OR Apache-2.0**. Source: the crates.io archive `cargo-deny-0.20.2.crate`,
fetched from `https://static.crates.io/crates/cargo-deny/cargo-deny-0.20.2.crate`, sha256
`e528dfcbe739af7ce37a77d3d6df1b29dd6887b1c701d888820c0f16b864f737`, equal to the `cksum` the
crates.io index lists for 0.20.2 (the checksum cargo verifies when it installs). Read from the
extracted archive: `Cargo.toml` line 45 `license = "MIT OR Apache-2.0"`, `LICENSE-MIT` (Copyright
(c) 2019 Embark Studios, MIT text) and `LICENSE-APACHE` (Apache License 2.0). The registry copy under
`~/.cargo/registry` was not readable from the agent sandbox, which is why the archive was fetched and
compared by checksum.

Policy (`deny.toml`): in cargo-deny 0.20 any licence not in `allow` is an error, and a crate with no
licence cannot satisfy the list, so unlicensed, GPL, AGPL and LGPL-3.0 crates fail the check. The
allow list holds only licences that appear in the resolved graph. There is no `exceptions` and no
`clarify` entry. Removing the `LGPL-2.1` line makes the check fail with `error[rejected]` on
`rawler 0.8.0` and exit 4, which shows the gate bites.

Known scope gap: the ratified plan (section 16.5 item 2) accepts LGPL-2.1 for `rawler` inside
`fotella-raw-worker` only. cargo-deny scopes a licence to one crate only through
`[[licenses.exceptions]]`, which this pass did not add, so LGPL-2.1 is allowed globally and the
`licence-scope` check proves `rawler` stays out of the `fotella` app binary instead. Narrowing it
to a per-crate exception is an owner decision.
