# Phase 1 measurement ledger

Phase 1 opened 2026-10-31. Package: Three-OS verification spine. Audit estimate: 16.5 engineer-days. Re-derive from the prep index with `rg -n 'Three-OS verification spine|16\.5' /Users/josh/ObsidianVaults/JSutcliff/Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-Prep-Index.md`. The package estimate is sizing, not a commitment, as stated in that index.

> Reforecast at the earlier of Phase 1 close or seven active build days. An active build day is a day with a merged phase work-package commit.

## Opening position: 2026-10-31

The brief-mandated `git log --oneline --since=2026-10-31 origin/main` returned no lines because date-only parsing used the current time of day. The explicit-day re-read is `git log --oneline --since='2026-10-31T00:00:00-06:00' origin/main`. Do not treat all 19 commits in that range as Phase 1 work-package commits. The day counts because RAW corpus phase work-package commits landed.

| Date | Relevant main commits and scope | Active build days to date |
|---|---|---:|
| 2026-10-31 | `2956acb` Linux host leg record closing Phase 0; `b7f67fe` RAW manifest, provenance and verifier; `353cd3c` required per-OS RAW corpus jobs; `e74d721` row-run guards and inventory target; `6e02a2f` hosted corpus baseline record; `d5d35cf` capability spine, platform probes and acceptance harness. Re-derive scopes with `git -C /Users/josh/Github/fotella show --stat <short>` for each listed commit. | 1 |

`d5d35cf` landed after dispatch evidence was prepared, but its lane is still running and it is not measured as delivered in this opening position.

The RAW corpus increment is recorded in [the hosted RAW corpus baseline review](../reviews/2026-10-31-hosted-raw-corpus-baseline.md). Hosted run `41243991412` at `e74d721` and run `41246903324` at `6e02a2f` each concluded success with six jobs. Re-read either with `gh run view <id> --repo joshuadsutcliff/Fotella --json conclusion,headSha,jobs`. These runs were independently verified.

## Delivered and remaining

Delivered against the package at this opening position: the corpus baseline only. Phase 1 still owes accepted platform-capability seams for ICC, display bounds, Trash/open/reveal, GPU adapter class, print-spool reachability, worker RSS, cache, free disk, three-OS acceptance, licence policy and panic-log evidence. The capability spine lane is still running and is not counted as delivered. Update 2026-11-01: the macOS acceptance baseline, typed print-spool reachability, licence policy (gate 1) and the Windows display and memory seams (type-checked only) are recorded below; the three-OS acceptance is still owed.

## Phase 1 close round: 2026-11-01

**Verified macOS acceptance baseline (delivered)**

Hermes ran `bash scripts/platform-ci-acceptance.sh` on the macOS host (macos-build-host, Apple M4) at commit `c637d8a` on 2026-11-01, between 13:13 and 13:33 MST. Result lines:

- build-binaries PASS 119s
- workspace-suite PASS 856s
- panic-log PASS 7s
- clippy PASS 123s
- fmt-check PASS 1s
- licences PASS 1s
- licence-scope PASS (rawler absent from the app graph)
- raw-worker-budget PASS
- capability-probes PASS
- display-e2e SKIP
- thumb-bench SKIP
- raw-corpus SKIP
- ACCEPTANCE: PASS

Capability summary on macOS:

- display_icc available (profile_bytes=3372)
- display_bounds available (2560x1440, scale_milli=1000)
- gpu_adapter available, class=hardware, name=Apple_M4, backend=Metal
- trash available (finder)
- open available (open)
- reveal available (open -R)
- print_spool available (endpoint=/var/run/cupsd)
- worker_rss available (source=proc_pidinfo)
- thumbnail_cache and free_disk available (free_bytes=118515666944)

**Lanes landed this round**

Claude Code wrote all of them. The Codex seat was barred (weekly usage seven_day 90 at 2026-11-01 13:12 MST, reset 2026-11-04 00:19 MST), so Claude took the Codex-owned licence-policy and harness files under override.

- Lane 1: typed print-spool reachability. `crates/fotella-core/src/platform_capability.rs:593-1254` has `PrintOutcome` at :605 (Reachable with destinations and default, ReachableNoDestinations, Unsupported, MissingClient, Denied, Failed with operation and code or message, NotProbed). lpstat discovery runs under a deadline (`run_with_deadline` at :942). The socket probe is kept as the missing-client path (`missing_client` at :1021). The Windows EnumPrintersW failure is typed (`classify_enum_printers_query` at :845, `windows_print_outcome` at :1168). The tests are in `crates/fotella-core/tests/platform_capability.rs` and use fake lpstat scripts. The probe line on this Mac is now `capability=print_spool os=macos status=available outcome=reachable_no_destinations destinations=0 default=- endpoint=/usr/bin/lpstat`.
- Lane 2: Windows display colour management. `crates/fotella-image/src/display.rs` adds the `wcs` module (from :1150, behind cfg(windows): EnumDisplayMonitors, GetMonitorInfoW, CreateDCW, GetICMProfileW, DeleteDC, then the profile file read to bytes). The multi-display rule is per display: each display uses its own profile, a new window uses the primary monitor, and disagreement is reported as `ProfileAgreement` (:1109), never resolved silently. Failures surface as `DisplayProfileError::ProfileUnreadable` (:115). `crates/fotella-image/Cargo.toml:49` adds the windows-sys features Win32_Graphics_Gdi, Win32_UI_ColorSystem and Win32_UI_WindowsAndMessaging.
- Lane 3: Windows process memory. The isolated-worker reader at `crates/fotella-image/src/raw/isolated.rs:894-918` (OpenProcess plus K32GetProcessMemoryInfo) already existed from 2026-10-31. Its doc comment at :813-822 now states its status. `crates/fotella-image/src/peak_rss.rs:51-80` moved from hand-declared psapi FFI to windows-sys PROCESS_MEMORY_COUNTERS, with no process spawn. The gap references in the prep index (`isolated.rs:851-854`, `measure-decoder-rss.rs:384-448`) were stale at `c637d8a`.
- Lane 4: licence policy. `deny.toml` gains a `[bans]` feature ban on hypher/slovak (gate 1). `scripts/platform-ci-acceptance.sh` gains `licence-bans` and `hyphenation-gpl` check lines. `THIRD-PARTY-NOTICES.md` records the MIT election and the source-to-destination rows. `docs/licence-gates.md` registers gates 1 to 15.
- Post-round verification:

Post-round verification, 2026-11-01, on the macOS host, with lanes 1 to 4 in the working tree on top of `c637d8a`. The harness script itself (`bash scripts/platform-ci-acceptance.sh`) did not run as a whole: the session's tool permissions gated it, and gated `bash -n` too. Each check it contains was run as the script's own command instead. build-binaries PASS (`cargo build -p fotella-app`, then `cargo build -p fotella-image --features rawler --bin fotella-raw-worker`; both binaries present in `target/debug`). workspace-suite PASS (`cargo test --workspace --no-fail-fast`, exit 0, 78 test binaries ok, 0 failed). panic-log PASS (1 passed and 2 passed). clippy PASS (`cargo clippy --workspace --all-targets -- -D warnings`). fmt-check PASS (no diffs). licences PASS (`cargo deny --locked check licenses`: licenses ok). licence-scope PASS (rawler absent from the fotella-app normal graph). licence-bans PASS (`cargo deny --locked check bans`: bans ok). hyphenation-gpl PASS (hypher absent: `cargo tree` reports "did not match any packages"). raw-worker-budget PASS (1 passed). capability-probes PASS (1 passed; print_spool now reports `outcome=reachable_no_destinations destinations=0 default=- endpoint=/usr/bin/lpstat`). display-e2e, thumb-bench and raw-corpus were not run (opt-in, SKIP in the baseline). Gate 1 was proven with scratch crates: hypher 0.1.8 with default features fails `check bans` with `feature-banned` for `slovak`, and with `default-features = false` it passes. The new check lines are `deny.toml:82-92`, `scripts/platform-ci-acceptance.sh:156-163` (licence-bans) and `:165-196` (hyphenation-gpl). The script's new block is syntax-checked by reading only, not by a parser. Windows: `cargo check -p fotella-core -p fotella-image --target x86_64-pc-windows-msvc` and the Windows-target clippy with `--all-targets -D warnings` both passed. That is type-checking only; nothing ran on Windows.

**Still open**

- The Windows and Linux host legs of the acceptance script (not run this round).
- The hosted per-OS fixture jobs, and the four RAW rows still unrun on Windows VM `sigmagamehostvm`.
- The missing-corpus red hosted run (no red-run evidence claimed).
- Real-hardware GPU checks.
- Physical print-spool reachability. The probe ran against this Mac's spooler, which listed no destinations; no real printer was tested and no job was submitted.
- The Windows-only runtime proofs from lanes 2 and 3: those paths are type-checked against `x86_64-pc-windows-msvc` and have never run on Windows. Lane 1's Windows EnumPrintersW path is in the same state.

This round proves macOS only; it makes no three-OS claim.

## Reforecast trigger

The trigger to re-examine the estimate is 2026-11-09 if each following working day counts: Saturday 2026-10-31 is active day 1, followed by weekdays. Reproduce the date with `python3 -c "import datetime as d; x=d.date(2026,10,31); n=1; exec('while n < 7:\n x += d.timedelta(days=1)\n if x.weekday() < 5: n += 1'); print(x.isoformat())"`. This is a re-examination trigger, not a commitment.

## Evidence gaps and open checks

- Four RAW rows still do not run on Windows VM `sigmagamehostvm`, as recorded in the hosted baseline review. Verify with `rg -n 'four RAW rows|Windows VM' docs/reviews/2026-10-31-hosted-raw-corpus-baseline.md`.
- Loud missing-corpus failure was verified by reading jobs, not by a hosted red run. No hosted red-run evidence is claimed. Read the job definition with `sed -n '107,172p' .github/workflows/ci.yml`.
- The Windows runner's Python 3.12.10 warns that Python 3.14 changes the tar extraction filter. Re-read the warning with `gh run view 41243991412 --repo joshuadsutcliff/Fotella --job <Windows RAW corpus job id> --log | grep DeprecationWarning`.
- Real-hardware GPU checks and print-spool reachability remain open. Re-derive the remaining package scope with `rg -n 'Define a shared platform-capability|real-hardware GPU checks|print-spool reachability' /Users/josh/ObsidianVaults/JSutcliff/Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-1-Work-Package.md`.

[codex 2026-10-31]
[claude-code 2026-11-01]
