# Phase 6A increment ledger

Opened 2026-11-06 from `3c03adf`. Authority: the Phase 6 plan sections 3.3 to 3.5 (vault, `Areas/Work/Projects/Fotella/Prep/2026-11-05-Phase-6-Print-and-Video-Plan.md`) and `docs/2026-11-06-phase-6a-print-contract.md`. Lanes follow plan 3.3: Claude owns backend crates and contract documents, Codex owns `fotella-ui`, `fotella-app`, the e2e test, workspace declarations and `Cargo.lock`.

## Status
| Id | Status | Evidence |
|---|---|---|
| P6A-I0a | closed | commit `6ebb094` on `main`; harness branch `p6a-i0a-spike` at `822600d`; `docs/2026-11-06-phase-6a-print-spike.md` |
| P6A-I0b | landed | `0a7e917` (publisher), `320ab35` (both export paths), `e17fc64` (fault list, P6-g); also `3ce9c58` (staging grammar, `CancelToken` to core) |
| P6A-I0 | this commit | contract, this ledger, `docs/asset-register.md` and the vault obligation register; skeleton `e590bf1` on branch `p6a-i0-skeleton`, parent `3c03adf`, not merged to `main` |
| P6A-I0c | closed | admission before decode, compiled and gated on `sigmamini`: `cargo test -p fotella-core -p fotella-image -p fotella-edit --locked` exit 0, 579 passed, 0 failed. The `crates/fotella-app/src/edits.rs` call sites (`:239`, `:356`) still use `execute_plan_with`, which admits for them; moving them to `execute_plan_admitted` is the Codex lane's. The plan's gate also names `-p fotella-app`, which that lane carries |
| P6A-I1 | closed | `fotella-print` layout, band composer and collage, gated on `sigmamini` with `cargo test -p fotella-print --locked`; contract section 15 records the amendments and measurements. Open: the wait bound repriced on `sigmagamehostvm`; ICC-tagged sources untested through the composer (orientation-swapped JPEG closed at I2a) |
| P6A-I2a | closed | streaming PDF writer, validator and oracle, gated on `sigmamini` with `FOTELLA_ORACLE_PYTHON` set: `cargo test -p fotella-print --locked --test pdf_conformance -- --include-ignored`; contract section 16 records amendments, evidence and limits. Open: the same gate on `plex` and `sigmagamehostvm`; Display P3 through the oracle |
| P6A-I2b | not started | |
| P6A-I2c | not started | |
| P6A-I3 | not started | |
| P6A-I4 | not started | |

## Dependency edges (plan 3.5)
- I0b gates I0c and every file-writing consumer.
- I0a and I0b gate the I0 freeze.
- I0c and I0 gate I1.
- I1 gates I2a and I2c.
- I2a gates I2b and I3.
- I2a, I2b, I2c and I3 gate I4.
- Phase 4 close gates I0c and I1 (P4-I2b closed 2026-11-06, per `docs/ledgers/2026-11-05-phase-4-increment-2-ledger.md:3`); the Phase 4 UI handoff gates I3.
- I0b and I1 (core lifecycle types) gate P6B-I3. I0c gates P5-I1.

## Open at I0
- **Three-host skeleton gate.** `cargo check --workspace` and `cargo deny --locked check licenses bans` on `sigmamini`, `plex` and `sigmagamehostvm`. Passed on 2026-11-06 at `e590bf1`, recorded at the top of the contract.
- **Decision D1** (source snapshot route) awaits Josh. Contract section 1.
- **Obligation rows.** R1 and R6 landed. R5 opens at I2b and closes at I4.
- **Gates carried forward.** I1: replacement and same-size same-mtime edit between bands end in `source_changed`; 16 pages from 64 inputs under 64 MiB with `peak_leased_bytes <= 48 MiB`; policy targets repriced from the longest unit measured on `sigmagamehostvm`. I2a: the streaming writer completes the 16 page case; oracle tolerances may tighten.
- **Spool evidence limits.** Disabled CUPS queues, no completed-by-printing state, Windows over SSH session 0 only. Contract section 11.
- **Plan drift.** `EditStep` sits at `crates/fotella-ui/src/edit.rs:112` on `main`; the plan cites `:107`.

## Seats and gates
Seat assignments follow plan 3.3. A seat override changes who sits in a lane and leaves the file partition unchanged. Gates run on committed bytes, and a test skipped on a host without a queue is recorded `incomplete`.

## Closed after I2c
- **I3** on 2026-11-06. Output worker, journal, print modal, collage workspace, admitted export path. Contract section 17. Gates on `sigmamini`; `cargo check -p fotella-app --all-targets` on `sigmagamehostvm`. The Windows band route ran only against a fake `Gdi` at this point.
- **I4** on 2026-11-07. `crates/fotella-app/tests/output_media_e2e.rs`, 31 passed on `sigmamini`, `plex` and `sigmagamehostvm` at `9d954a1`. Real-queue receipts in `ci/lan-logs/2026-11-07/p6a-i4/`, all virtual queues. Contract section 18. R5 closed for virtual queues.
