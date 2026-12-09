# Linux VM leg: the committed tree at 1bf4a4d builds and passes on Ubuntu with Rust 1.95

Date: 2026-10-31. Brief, in the vault: `Areas/Work/Projects/Fotella/raw/2026-10-31-Linux-Leg-Brief.md`.
Diagnosis only. No repository file was changed except this report.

## Outcome

On a real Ubuntu 24.04 host with Rust 1.95.0, `cargo build --workspace --all-targets` exited 0 and
`cargo test --workspace --no-fail-fast` exited 0. All 75 test targets report `ok`: 703 passed, 0 failed,
11 ignored. There are no failing tests to name.

## Host and transport

- **Host:** `plex` (`192.0.2.10`), the homelab Ubuntu 24.04.4 LTS VMware VM, x86_64, 12 vCPU, 15 GiB RAM.
  `System/Claude-Memory/` holds no Ubuntu VM record (its only Ubuntu hits are the HKDA NUCs), so access came
  from `System/References/plex-server.md:19-25` in the vault. It is the only remaining homelab Ubuntu VM; the
  Monitoring VM was decommissioned (`System/References/game-server-vm.md:28`). It is also the production Plex
  server, so the run was niced (`nice -n 10`). The local-VM fallback was not needed.
- **Transport:** OpenSSH over the LAN, `josh@192.0.2.10`, key auth with `-o BatchMode=yes`. Proof:
  `ssh -o BatchMode=yes -o ConnectTimeout=10 josh@192.0.2.10 'hostname; whoami; ...'` returned `plex`, `josh`,
  `Ubuntu 24.04.4 LTS`, `x86_64`, `12`.
- **The tree:** `git -C /Users/josh/Github/fotella archive --format=tar.gz -o /tmp/fotella-1bf4a4d.tgz 1bf4a4d`
  produced 9,268,125 bytes. It went over ssh stdin (`ssh ... 'cat > ~/fotella-ci/fotella-1bf4a4d.tgz'`), and the
  host reported the same size, 9268125. `tar -xzf` exited 0 and gave 329 files, matching
  `git ls-tree -r --name-only 1bf4a4d | wc -l` = 329. There were 0 `._*` AppleDouble files, because `git archive`
  does not emit them. 1bf4a4d resolves to `1bf4a4da5e39ef0b9153cff01c67af28e7553aaf`, "docs: record the Windows
  leg and the fixes review", contained in `remotes/origin/phase0-three-os-ci` and local `main`.

## Toolchain that ran

- The host had no C compiler, no `pkg-config` and no Rust. I installed `build-essential` and `pkg-config` with
  `apt-get install -y` under `sudo -S` (exit 0, `apt-fotella.log`). The sudo password was piped from the
  homelab secrets file over ssh stdin. It does not appear in any host log, any scratch log, or this report.
- Rust came from rustup, run as `sh -s -- -y --default-toolchain 1.95 --profile minimal` (exit 0,
  `rustup-install.log`).
- `toolchain.log:1-9` records the toolchain:
  - `rustc 1.95.0 (59807616e 2026-04-14)`, host `x86_64-unknown-linux-gnu`, LLVM 22.1.2
  - `cargo 1.95.0 (f2d3ce0bd 2026-03-21)`
  - `cc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0`
- Both run logs, `build.log` and `test.log`, start with `rustc -V`, so the compiler that ran is recorded in
  each.

## Commands and results

Run from `~/fotella-ci/src` by a detached script, `nice -n 10 ~/fotella-ci/run.sh`:

- `cargo build --workspace --all-targets`: `Finished dev profile [unoptimized + debuginfo] target(s) in 4m 59s`
  (`build.log:1025`), `build_exit=0` (`build.log:1026`).
  - The only warnings are the two dead-code warnings that macOS and Windows also show: `with_fault`
    (`build.log:1007`) and `no_fault` (`build.log:1018`).
- `cargo test --workspace --no-fail-fast`: `test_exit=0` (`test.log:1269`).
  - On the host, `grep -c "^test result:" test.log` = 75.
  - Lines not starting with `test result: ok` = 0. `grep -c FAILED test.log` = 0.
  - Summed from the 75 result lines: 703 passed, 11 ignored.
  - `--include-ignored` was not passed.
- One `panicked` line appears, at `test.log:261`: `planted failure 42`. It is the deliberate panic inside
  `panic_log::tests::the_reader_finds_what_the_hook_wrote_at_the_shared_path`, which reports `ok`. It is not a
  failure.

### Verdict per target

Every target is `ok` with 0 failed. Rows with ignored tests or a known platform difference come first; the rest
follow.

| Target | Result (`test.log:N`) | Note |
|---|---|---|
| `fotella-app` bin `fotella` | `ok. 46 passed; 0 failed; 2 ignored` (`:137`) | same as macOS and Windows |
| `fotella-app --test display_e2e` | `ok. 0 passed; 0 failed; 1 ignored` (`:144`) | needs a window server, by design |
| `fotella-app --test phase0_integrity_e2e` | `ok. 14 passed; 0 failed; 4 ignored` (`:170`) | the four RAW corpus rows, gated in fc6e286 |
| `fotella-edit --test increment6_float_reference` | `ok. 23 passed; 0 failed; 1 ignored` (`:469`) | `unported_v2_op_returns_not_in_render_version` |
| `fotella-gpu --test gpu_memory` | `ok. 0 passed; 0 failed; 1 ignored` (`:692`) | Metal only, `cfg_attr(not(macos), ignore)` |
| `fotella-image --test display_transform` | `ok. 8 passed; 0 failed; 1 ignored` (`:861`) | ColorSync only, `cfg_attr(not(macos), ignore)` |
| `fotella-image --test raw_worker` | `ok. 10 passed; 0 failed; 1 ignored` (`:890`) | `worker_memory_ceiling_is_enforced ... ok` (`:885`) |
| `fotella-ui --lib` | `ok. 158 passed; 0 failed; 0 ignored` (`:1121`) | one fewer than macOS: the real-Trash test is `cfg(target_os = "macos")` |
| `fotella-agent --test agent_surface` | `ok. 8 passed` (`:46`) | Windows round-1 failure site, clean here |
| `fotella-core` lib | `ok. 20 passed` (`:341`) | |
| `fotella-core --test panic_log` | `ok. 1 passed` (`:348`) | |
| `fotella-catalog --test catalog` | `ok. 27 passed` (`:209`) | |
| `fotella-edit --test edit` | `ok. 35 passed` (`:439`) | |
| `fotella-edit --test increment7_budget` | `ok. 10 passed` (`:498`) | finished in 1287.85s, the slowest target |
| `fotella-export` lib | `ok. 25 passed` (`:654`) | |
| `fotella-image` lib | `ok. 118 passed` (`:838`) | |
| `fotella-thumb` lib | `ok. 18 passed` (`:948`) | |
| other 39 unit and integration targets | all `ok`, 0 ignored | `test.log:26-1148` |
| 19 doc-test targets | all `ok`: image 4 passed (`:1242`), thumb 1 passed (`:1255`), the rest 0 | `test.log:1154-1267` |

The per-target table was reduced from the log by a Sonnet tester worker. I re-derived the totals (75 / 703 /
0 failed / 11 ignored) mechanically on the host, with the commands quoted above.

## Ignored set against the macOS baseline

Linux ignores 11 tests (`test.log:104, 114, 142, 149-152, 458, 690, 851, 878`). Against the 9-test macOS
baseline after the corpus change:

- **The 9 shared with macOS:** `corpus_raw_families_map_to_the_isolated_worker`, `thumb_bench`,
  `display_patch_set_matches_monitor_transform`, `unported_v2_op_returns_not_in_render_version`,
  `measure_isolation_cost`, plus the four Phase 0 corpus rows:
  - `row_0_4_dng_edit_restart_reopen_v2_editable_and_export`
  - `row_0_4_raf_edit_restart_reopen_v2_editable_and_export`
  - `row_0_4_preview_to_export_pixel_check_dng`
  - `row_0_4_preview_to_export_pixel_check_raf`
- **The 2 extra on Linux, both macOS-only by source gate:**
  - `measured_gpu_allocation_stays_within_the_charged_estimate_on_metal`
  - `cpu_transform_patch_set_matches_monitor_profile`

  These are the same two tests Windows ignores beyond macOS (`docs/reviews/2026-10-31-windows-vm-leg.md:114-118`).
  So Linux differs from macOS by exactly the expected platform gates and nothing else.

I did not re-run macOS this pass. The 9-test macOS baseline is the brief's figure, not something I observed.

## Linux-specific against shared

- **Linux-specific failures:** none.
- **Linux-only first proofs:**
  - `worker_memory_ceiling_is_enforced` is `cfg(any(macos, linux))` and had not run off macOS before. It passes
    on Linux (`test.log:885`).
  - The six Windows portability fixes in c6912d8 (agent `sync_folder`, `free_disk_bytes`, `panic_log` `file!()`,
    the `raw_worker` abort assertion, the `desk.rs` probe, and the Delete from Disk assertion) all compile and
    pass on Linux. The unix branches are the ones exercised.
- **Shared with the other platforms:** the two dead-code warnings, and the 9 baseline ignores.
- `row_0_4_cr2_edit_restart_reopen_v2_editable_and_export` passes without the corpus (`test.log:168`), as on
  Windows. Since fc6e286 it is not in the gated set, so it presumably uses an in-repo fixture. I did not check
  the fixture path.

## Logs brought back

The logs were brought back to `/Users/josh/.hermes/cache/scratch/phase0-2026-10-30/linux-vm/`, each with
`ssh josh@192.0.2.10 'cat ~/fotella-ci/logs/<name>.log' > <local>`. The sizes below are from
`wc -c ~/fotella-ci/logs/*.log` on the host.

| File | Bytes | Content |
|---|---|---|
| `test.log` | 72207 | the test run, sha256 `1de1262b5aaeeb01f471c645b8369f31c0890a49d6f91eed1299408c6b6aedfe` |
| `build.log` | 33944 | the build, sha256 `8f6d302c0a8fb8ca9466a54b5a3e68bf2b483b46601702c82d2e5ece4fccfa91` |
| `apt-fotella.log` | 20707 | the `build-essential` and `pkg-config` install |
| `rustup-install.log` | 1540 | the rustup 1.95 install |
| `toolchain.log` | 275 | `rustc -Vv`, `cargo -V`, `cc --version` |

A local `ls -l` and `shasum` of the scratch directory were denied by the permission layer, so I did not
compare the local copies byte for byte. The worker read both local logs in full, and its line references match
the host greps (for example, `test.log:885` and `test.log:168`).

## Left on the host

- rustup with 1.95.0 under `~/.cargo` and `~/.rustup`
- `build-essential` and `pkg-config`, installed system-wide
- `~/fotella-ci/`, which holds the tarball, `src/`, `logs/` and `run.sh`
- `~/fotella-ci/src/target`, which is 19G per `du -sh`

The root volume had 81G free before the run. Nothing was removed, so it can serve the fix round.

## Repository state

- I ran no git command that writes: no stash, checkout, commit, push or clean.
- When I finished, `/Users/josh/Github/fotella` HEAD was `a8ba3a3`, past 1bf4a4d. I did not record HEAD at
  the start. The proof is of the archived 1bf4a4d tree regardless.
- `git log --oneline 1bf4a4d..HEAD` lists `e943307` ("test: assert contracts rather than host-specific
  details") and `a8ba3a3` (docs). `git diff --stat 1bf4a4d HEAD` shows they touch build inputs:
  - `crates/fotella-core/tests/panic_log.rs` (16 lines)
  - `crates/fotella-gpu/tests/gpu_memory.rs` (668)
  - `crates/fotella-image/tests/display_transform.rs` (228)

  Those three test files are not proven on Linux by this pass.
- `git status --short` listed 7 pre-existing entries, and `git stash list` was empty. This report is the only
  file I wrote in the repository.

## What I could not establish

- **The macOS figures:** I did not re-run macOS this pass. The 9-ignored baseline comes from the brief.
- **The hosted runner:** the GitHub `ubuntu-latest` result is not covered here. A real host is not a CI runner:
  the runner image has preinstalled packages and a different CPU and memory profile.
- **The local log copies:** byte identity with the host logs is unverified (see above).
- **The corpus rows:** the four RAW corpus rows did not run on Linux. That is by design, since the host has
  no corpus.
- **The cr2 arm:** I did not confirm which fixture it uses.

## Verdict

The Linux leg is green on Rust 1.95: 75 of 75 targets `ok`, 703 passed, 0 failed, 11 ignored (9 shared with
macOS plus 2 macOS-only gates). What remains unproven is the four corpus rows on Linux, the hosted `ubuntu-latest`
run, the three test files changed after 1bf4a4d in `e943307`, and the byte-identity of the local log copies.

[claude-code 2026-10-31]
