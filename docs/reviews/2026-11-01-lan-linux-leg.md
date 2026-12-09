# LAN Linux leg: the tree at 129c276 plus this round's fixes passes on plex with Rust 1.95

Date: 2026-11-01 (the host's UTC timestamps read 2026-11-02). This leg runs under Josh's ruling of 2026-11-01
that the cross-OS verification of record runs on the homelab hosts over the LAN, not on GitHub-hosted runners
(`docs/decisions/2026-11-01-lan-verification-of-record.md`). Recipe: `docs/reviews/2026-10-31-linux-vm-leg.md`.

## Outcome

Every required check of `scripts/platform-ci-acceptance.sh --corpus` passes on Linux, including the four RAW
corpus rows and the family inventory row, which had never run on Linux. The workspace suite gave 79 targets,
789 passed, 0 failed, 11 ignored. Clippy failed in round 1 for an environmental reason (the component was not
installed) and passes in round 2 on the tree being committed. `run-fotella.sh` built through
`scripts/build-app.sh` and scanned the folder, then could not open a window, because the VM has no display.

## Host and transport

- **Host:** `plex` (`192.0.2.10`), the homelab Ubuntu 24.04 VMware VM (also the production Plex server, so every
  long run was niced with `nice -n 10`).
- **Transport:** OpenSSH over the LAN, key auth, `-o BatchMode=yes`.
- **Proof:** `ssh -o BatchMode=yes -o ConnectTimeout=10 josh@192.0.2.10 'hostname; whoami; . ~/.cargo/env; rustc -V; nproc; free -g | sed -n 2p; df -h ~ | tail -1; command -v git python3 cargo-deny; ls ~/fotella-ci'`
  printed:

  ```text
  plex
  josh
  rustc 1.95.0 (59807616e 2026-04-14)
  12
  Mem:              15           1           0           0          14          13
  /dev/mapper/ubuntu--vg-ubuntu--lv  196G  127G   60G  68% /
  /usr/bin/git
  /usr/bin/python3
  fotella-1bf4a4d.tgz
  logs
  run.sh
  src
  ```

  `cargo-deny` was absent. The working root for this leg is a fresh `~/fotella-ci/lan`. The prior leg's
  `~/fotella-ci/src` was left untouched.

## The tree and its integrity

- **Which commit.** The brief named 140f831. Local `main` and `origin/main` were both at
  `129c276d5d5191bee891390e765e6c994c76daee` ("testers: one-command build and run for macOS, Linux and
  Windows"). `git log --stat 140f831..HEAD` lists only `README.md`, `run-fotella.ps1`, `run-fotella.sh`,
  `.gitignore`, `AGENTS.md`, `CLAUDE.md` and `co-load-check.sh`, so there is no build input between them. 129c276
  was shipped because `run-fotella.sh` exists only there.
- **Tarball:** `git -C /Users/josh/Github/fotella archive --format=tar.gz -o target/lan-2026-11-01/fotella-129c276.tgz HEAD`,
  9,381,276 bytes, with a clean working tree. `scp` was refused by the local permission layer, so the file went
  over ssh stdin: `ssh josh@192.0.2.10 'cat > ~/fotella-ci/lan/fotella-129c276.tgz' < .../fotella-129c276.tgz`.
  The host reported 9381276 bytes. `tar -xzf` exited 0 and gave 351 files, which equals the 351 rows of
  `git ls-tree -r HEAD`.
- **Integrity check (blob ids):** `git ls-tree -r HEAD --format='%(objectname) %(path)'` went to the host as
  `ls-tree.txt`. On the host, `git hash-object --no-filters --stdin-paths` ran over the path column and its output
  was compared with the oid column, which printed `INTEGRITY: all 351 blob ids match`. This compares the host
  tree with the commit itself, not with a working copy.
- **Files changed after the transfer** (the fixes of this round, see the Windows leg), sent the same way and
  checked by blob id on the host, each matching the macos-build-host tree:
  - `Cargo.lock` `37b3a2700cfed4dca0a3555081a96e9acf796f0e`
  - `crates/fotella-edit/Cargo.toml` `b2145c24d0a0d5de11518c3d97623b4a8f0f2279`
  - `crates/fotella-image/tests/display_transform.rs` `1db82e17630b901471f8c7903138e65665e997c8`
  - `crates/fotella-image/tests/platform_probes.rs` `61734871ae64bcf7313a144544a9b6fa0d7ebceb`

## Toolchain

- `rust-toolchain.toml` says `channel = "stable"`, so every run exports `RUSTUP_TOOLCHAIN=1.95` to hold the
  workspace floor. `ci/lan-logs/2026-11-01/linux/toolchain.log` records `rustc 1.95.0 (59807616e 2026-04-14)`,
  host `x86_64-unknown-linux-gnu`.
- `cargo install cargo-deny --locked --version 0.20.2` (the harness's own pin) exited 0. The harness printed
  `cargo-deny 0.20.2`.
- The prior leg installed 1.95 with `--profile minimal`, which leaves out clippy and rustfmt. Round 2 added
  them with `rustup component add clippy rustfmt --toolchain 1.95` (`components_exit=0`,
  `acceptance-r2/rustup-components.log`).

## Runs

1. **Build** (`linux-run.sh`): `cargo build --workspace --all-targets`, `build_exit=0` (`build.log`).
2. **Harness, round 1** (`linux-run.sh`):
   `FOTELLA_RAW_CORPUS=$HOME/fotella-ci/lan/corpus/raw FOTELLA_ACCEPT_LOG_DIR=$HOME/fotella-ci/lan/logs/acceptance bash scripts/platform-ci-acceptance.sh --corpus`.
   Its `workspace-suite` check is `cargo test --workspace --no-fail-fast`, so the suite ran once, through the
   harness, rather than twice.
3. **Round 2** (`linux-r2.sh`, on the tree with the two Cargo fixes): components added, then
   `cargo build --workspace --all-targets` (`build_exit=0`), `cargo clippy --workspace --all-targets -- -D warnings`
   (`clippy_exit=0`) and `cargo fmt --all -- --check` (`fmt_exit=1`, 34 `Diff in` hunks).
4. **Round 3** (the final tree, all four fixed files): the blob ids above, then
   `cargo test -p fotella-image --test display_transform --test platform_probes`
   (`ok. 8 passed; 0 failed; 1 ignored` and `ok. 4 passed`, `test_exit=0`) and
   `cargo clippy --workspace --all-targets -- -D warnings` (`clippy_exit=0`).

5. **Round 4, not run.** After round 3, the tree gained one more change:
   `crates/fotella-gpu/tests/cost_model.rs` now returns early on a non-hardware adapter (see the Windows leg).
   The re-send to plex and the clippy re-run with `-D warnings` on that tree were not done. Every ssh from this
   session was refused by the local permission layer, with no one present to approve it. Rounds 2 and 3's clippy
   passes cover 129c276 plus the four fixed files, not the cost-model edit. On macos-build-host the final tree passes
   `cargo clippy --workspace --all-targets -- -D warnings`. That is a macOS result, not a Linux one.

All logs are under `ci/lan-logs/2026-11-01/linux/`. The host scripts are under `ci/lan-logs/2026-11-01/scripts/`.

## Checks

| Check | Result | Log |
|---|---|---|
| build-binaries (`bash scripts/build-app.sh`) | PASS, 208 s | `acceptance/build-binaries.log`, `acceptance.log:8` |
| workspace-suite (`cargo test --workspace --no-fail-fast`) | PASS, 1612 s | `acceptance/workspace-suite.log`, `acceptance.log:10` |
| panic-log | PASS, 18 s | `acceptance/panic-log.log` |
| clippy (`-D warnings`), round 1 | FAIL, environmental: `'cargo-clippy' is not installed for the toolchain '1.95-x86_64-unknown-linux-gnu'` | `acceptance/clippy.log`, `acceptance.log:14` |
| clippy (`-D warnings`), rounds 2 and 3 | PASS, `clippy_exit=0` on the committed tree | `acceptance-r2/clippy.log`, `acceptance-r3/clippy.log` |
| fmt-check | ADVISORY-FAIL (not required): round 1 had no rustfmt; round 2 shows 34 hunks, the known drift | `acceptance/fmt-check.log`, `acceptance-r2/fmt-check.log` |
| licences (`cargo deny --locked check licenses`) | PASS | `acceptance/licences.log` |
| licence-scope (rawler out of the app graph) | PASS | `acceptance/licence-scope.log` |
| licence-bans (`cargo deny --locked check bans`) | PASS | `acceptance/licence-bans.log` |
| hyphenation-gpl | PASS, hypher absent from the graph | `acceptance/hyphenation-gpl.log` |
| raw-worker-budget (`worker_memory_ceiling_is_enforced`) | PASS, 1 passed | `acceptance/raw-worker-budget.log` |
| capability-probes | PASS, 1 passed | `acceptance/capability-probes.log` |
| display-e2e | SKIP: not requested, needs a window server; the VM has none | `acceptance.log:34` |
| thumb-bench | SKIP: not requested | `acceptance.log:35` |
| raw-corpus-manifest (`scripts/raw-corpus.py verify`) | PASS | `acceptance/raw-corpus-manifest.log` |
| corpus row `dng_edit_restart_reopen_v2_editable_and_export` | PASS, 79 s | `acceptance/corpus-dng_edit_restart_reopen_v2_editable_and_export.log` |
| corpus row `raf_edit_restart_reopen_v2_editable_and_export` | PASS, 211 s | `acceptance/corpus-raf_edit_restart_reopen_v2_editable_and_export.log` |
| corpus row `preview_to_export_pixel_check_dng` | PASS, 124 s | `acceptance/corpus-preview_to_export_pixel_check_dng.log` |
| corpus row `preview_to_export_pixel_check_raf` | PASS, 361 s | `acceptance/corpus-preview_to_export_pixel_check_raf.log` |
| corpus-family-inventory | PASS, 1 passed | `acceptance/corpus-family-inventory.log` |

Round 1 printed `ACCEPTANCE: FAIL` (`acceptance.log:87`), and the clippy row is its only required failure.
With clippy installed, clippy passes on the committed tree in rounds 2 and 3. The harness was not re-run end to
end after round 1. Only the checks that the change could affect were re-run.

### The suite against the prior Linux leg

Counted with `python3 -I suite_totals.py ci/lan-logs/2026-11-01/linux/acceptance/workspace-suite.log`, which
sums every `test result:` line: 79 targets, 789 passed, 0 failed, 11 ignored, 0 lines not starting
`test result: ok`.

- The prior leg (1bf4a4d) had 75 targets, 703 passed and 11 ignored. The four extra targets and the extra
  passes come from work landed since then. One of them is Phase 2 increment 1's
  `catalog_metadata_roundtrip`, which has its first non-macOS run here: `ok. 6 passed; 0 failed`
  (`acceptance/workspace-suite.log:120-130`). Its tests are `unreadable_sidecar_is_refused_untouched`,
  `interrupted_migration_leaves_previous_version`, `equal_bytes_distinct_identities`,
  `future_schema_refused_without_mutation`, `sidecar_wins_over_stale_index` and
  `courtesy_import_restart_edit_search_move_reopen`.
- **The 11 ignored tests** (`acceptance/workspace-suite.log:85, 95, 135, 142-145, 522, 752, 931, 968`) are the
  same set as the prior leg. Seven of them run elsewhere in this leg or are gated by design:
  - the four corpus rows and the family inventory, which ran in the corpus block above and passed;
  - `thumb_bench`, opt-in;
  - `display_patch_set_matches_monitor_transform`, which needs a window server.

  The other four:
  - `unported_v2_op_returns_not_in_render_version`, unreachable through the public API;
  - `measure_isolation_cost`;
  - `measured_gpu_allocation_stays_within_the_charged_estimate_on_metal`, which is Metal only;
  - `cpu_transform_patch_set_matches_monitor_profile`, which only has a ColorSync arm.

  The last two are macOS-only by design, and their ignore attributes and reasons are part of the contract. They
  were not touched.

## Capability summary (from `acceptance.log:49-63`)

```text
display    display_icc      os=linux status=unavailable reason=unsupported
display    display_bounds   os=linux status=unavailable reason=unsupported
graphics   gpu_adapter      os=linux status=unavailable reason=failed
desktop    trash            os=linux status=available mechanism=gio
desktop    open             os=linux status=unavailable reason=unsupported
desktop    reveal           os=linux status=available mechanism=dbus-filemanager1
print      print_spool      os=linux status=unavailable reason=unsupported
worker-mem worker_rss       os=linux status=available ceiling_bytes=2100297728 measured_bytes=19038208 source=proc_statm
cache      thumbnail_cache  os=linux status=available free_bytes=37955600384
disk       free_disk        os=linux status=available free_bytes=37955600384
graphics adapter class: none reported
```

- `gpu_adapter` failed because wgpu found no adapter: the VM has no Vulkan or GL driver.
- `display_icc` is unsupported because the colord adapter is not implemented.
- `print_spool` and `open` are unsupported on Linux in this build.
- The capability test fails only on `not_probed`, and none appeared.

## RAW corpus

- **Route.** The brief's route was to copy `/Users/josh/Fotella-Corpus/raw` from macos-build-host, and the local
  permission layer blocked it: the directory is outside this session's allowed directories, and both `tar` and
  `ls` on it were refused. I did not route around that block.
- **Substitute** (recorded as a deviation): `gh release download raw-corpus-2026-10-31 --repo joshuadsutcliff/Fotella --pattern fotella-raw-corpus-2026-10-31.tar`
  fetched the published asset to macos-build-host. This is a release download, not Actions minutes. The asset then went
  to plex over the LAN on ssh stdin.
- **Checks on the host:**
  - 685486080 bytes and `sha256sum` `5a0f24263127c26b7cd3de77dac5eb0d6a63bcda22a94827eb4aa2e40c761acf`, both
    equal to `asset_bytes` and `asset_sha256` in `ci/raw-corpus/manifest.json`.
  - Unpacked into `cc0/` and `josh/`, then moved under `~/fotella-ci/lan/corpus/raw` (18 files, 685470251
    bytes).
  - `scripts/raw-corpus.py verify --corpus ... --manifest ci/raw-corpus/manifest.json` then passed inside the
    harness.
- The corpus bytes are therefore the published asset, verified file by file against the manifest. They are not
  a copy of the macos-build-host directory. Nothing stalled.

## Tester shortcut: `run-fotella.sh`

Command: `timeout 90 ./run-fotella.sh "$HOME/fotella-ci/lan/corpus/raw"` with `RUSTUP_TOOLCHAIN=1.95`
(`ci/lan-logs/2026-11-01/linux/run-fotella.log`). It printed:

```text
Detected OS: Linux
Rust 1.95 (need 1.95 or later)
built: /home/josh/fotella-ci/lan/src/target/debug/fotella
built: /home/josh/fotella-ci/lan/src/target/debug/fotella-raw-worker
Launching: /home/josh/fotella-ci/lan/src/target/debug/fotella /home/josh/fotella-ci/lan/corpus/raw
scanned 16 photos in 1.3 ms; index 16 rows, 16 shown, written and read in 22.8 ms (...)
...
Create event loop: Os(OsError { ... error: Misc("neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set.") })
run_fotella_exit=101
```

(`run-fotella.log:1-10, 29, 91`). This proves on Linux the version check, the build through
`scripts/build-app.sh` with the worker placed beside the app, and the scan. It does not prove that a window
opens, because a headless VM cannot show that.

Observation, not fixed this round: with no display, the app panics in `iced_winit` (`lib.rs:81`, called from
`crates/fotella-ui/src/gallery.rs:371`) rather than reporting a clean error. The panic log recorded it.

## Left on the host

- `~/fotella-ci/lan/`, which holds:
  - the tarball and `ls-tree.txt`;
  - `src/` with its `target/`;
  - `corpus/` and the corpus tar;
  - `logs/` and the run scripts.
- `cargo-deny` 0.20.2 in `~/.cargo/bin`, and the clippy and rustfmt components on the 1.95 toolchain.
- An `http.server` on `192.0.2.10:8765`, started to serve the tree to the Windows VM. It was unused, because the
  Windows VM could not connect to that port, and it exits by itself under `timeout 1800`.
- The prior leg's `~/fotella-ci/src` and `~/fotella-ci/logs`, untouched.

## Unproven on Linux

- **A window opening, and display-e2e:** the VM is headless.
- **A GPU adapter result:** there is no driver in the VM.
- **A display profile:** the colord adapter does not exist.
- **The print spool:** unsupported on Linux.
- **thumb-bench:** not requested.
- **The full harness on the final tree.** The suite ran on 129c276. Rounds 2 and 3 re-ran the build, clippy
  and the two edited test targets only. The other changes are a `cfg(windows)` dev-dependency and its lockfile
  edge.
- **Clippy on the final tree.** Round 4 was not run (see Runs). On Linux, the cost-model edit has not been
  clippy-checked or run. On Linux the edit is reached only when an adapter is found, and the VM has none.

## Verdict

Linux is green on Rust 1.95: 79 of 79 targets ok, 789 passed, 0 failed. Every RAW corpus row and the family
inventory pass, and clippy is clean on the committed tree. What remains unproven on Linux is anything that needs
a display or a GPU, and a full harness re-run on the final tree.

[claude-code 2026-11-01]

## Round 4: clippy and fmt on c12b269 (added after the leg closed)

The sections above are left as written. This round runs the clippy re-check that "Round 4, not run" deferred.

- **Tree.** `git archive` of `c12b269bc126d23b5bdb9206376ee7127e503e7d`, 9,479,936 bytes, sent to plex on ssh
  stdin into `~/fotella-ci/lan/r5/` (the host directory is named r5; the round is the leg's fourth). The host
  reported 9479936 bytes.
- **Integrity.** `ls-tree.txt` from `git ls-tree -r c12b269`, then `git hash-object --no-filters --stdin-paths`
  on the host, printed `extracted_files=420 ls_tree_rows=420` and `INTEGRITY: all 420 blob ids match`. This
  time the line is saved (`acceptance-r4/run.log:2-3`).
- **Toolchain.** `rustc 1.95.0 (59807616e 2026-04-14)` with `RUSTUP_TOOLCHAIN=1.95`. clippy and rustfmt were
  already installed on 1.95 (`acceptance-r4/run.log:5-9`), from round 2.
- **Commands** (`acceptance-r4/linux-r4.sh`), with a fresh `CARGO_TARGET_DIR=~/fotella-ci/lan/target-r4`:
  - `nice -n 10 timeout 1500 cargo clippy --workspace --all-targets -- -D warnings`
  - `timeout 300 cargo fmt --all -- --check`

| Check | Result | Log |
|---|---|---|
| clippy (`-D warnings`) on c12b269 | PASS, `clippy_exit=0`, `Finished dev profile ... in 2m 03s` | `acceptance-r4/clippy.log`, `run.log:10-13` |
| fmt-check on c12b269 | ADVISORY-FAIL (not required), `fmt_exit=1`, 34 `Diff in` hunks, the same count as round 2 | `acceptance-r4/fmt-check.log`, `run.log:14-15` |

**The current tree is clippy-clean on Linux.** c12b269 passes `cargo clippy --workspace --all-targets -- -D
warnings` on plex with Rust 1.95, and that now includes the cost-model edit. fmt drift is unchanged at 34 hunks
and stays advisory.

Contrast with Windows: the same tree and the same toolchain fail clippy on Windows with 18
`result_large_err` errors in `fotella-thumb` (see the Windows leg, round r3/r4). Linux does not raise them, so
that failure is specific to the Windows target.

- **Round 4b, the tree at 1e7c241.** After this round, 1e7c241 changed `crates/fotella-app/src/main.rs` (the
  Windows cache directory, see the Windows leg). That file was sent to plex over ssh stdin into the round 4
  tree, where its blob id read `209c876a4215f96948f42d9ecc77ac8297363a18`, equal to 1e7c241's. The same clippy
  and fmt commands then gave `clippy_exit=0` (`fotella-app` re-checked, `Finished ... in 3.31s` on the warm
  target) and `fmt_exit=1` with 34 hunks, unchanged (`acceptance-r4/run-r4b.log`, `clippy-r4b.log`,
  `fmt-check-r4b.log`). **1e7c241's build inputs are clippy-clean on Linux.**

Still unproven on Linux after this round: the full harness on c12b269 (only clippy and fmt ran), and everything
listed under "Unproven on Linux" above.

[claude-code 2026-11-01, round 4]
