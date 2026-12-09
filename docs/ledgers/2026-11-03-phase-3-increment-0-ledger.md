# Phase 3 increment 0 ledger

Phase 3 increment 0 ran on 2026-11-03. It is the contract increment, and it changes no consumer of the import path. It freezes the list in ruling 6 of `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md` in `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`, sections 1 to 16, and builds the typed form in `fotella-catalog`.

## Seat override

The Codex seat is barred until 2026-11-04 00:19 MST. Claude Code therefore carried the one Codex-owned path, `crates/fotella-ui/src/gallery/desk.rs`, and the work commit records the override. The conductor wrote the contract. Two workers then ran on disjoint files. A sonnet worker did the hoist, and an opus worker did the typed form. A haiku worker read the licences.

## What landed

- Contract: ImportState codes 1 to 9 and their transitions, recovery from each latest state, the journal API with what each call allows and whether it is idempotent, framing version 1 (header, frame, and a torn-tail table), record kinds and tags, source identity with `TwoSecond` granularity for FAT and exFAT, root identity by the `.fotella-root` marker, the watcher events, `ScanOptions` and `ScannedPhoto` frozen unchanged, the staging name, `shoot_erase_eligible`, and the R1 and R2 requirements.
- `crates/fotella-catalog/src/import.rs`, `library.rs`, `watch.rs`, `lib.rs` re-exports, and `tests/import_journal.rs` (29 tests: framing round trip, three torn-tail forms, a future version refused with the file unchanged, the erase truth table, and all 81 `can_advance_to` pairs).
- `crates/fotella-core/src/fs_ops.rs`: `rename_no_replace` and `rename_no_replace_with`, with 4 tests. `desk.rs` keeps its two wrappers and delegates to them, and its tests are unchanged. `fotella-catalog` now depends on `fotella-core`. Cargo.lock gains that one edge.

## Licence verdicts (contract section 16)

- `notify` 8.2.x: approved. The licence is `CC0-1.0`, and it carries no patent grant. The 5.x and 6.0 lines were `CC0-1.0 OR Artistic-2.0`.
- `rfd` 0.17.x: approved for default features only. The licence is MIT. The Linux backend is `xdg-portal`. The `gtk3` feature (LGPL GTK3) is not approved.
- Neither crate was added to any `Cargo.toml`.

## Decisions taken this round

- `ScannedPhoto` is built by struct literal in other crates. Its new per-file facts therefore go on new types. P3-I3 will add exactly two fields to `ScanOptions`, `cancel` and `max_entries`.
- The staging name is derived from the shoot id and entry. It is not a uuid, so recovery can find it without listing the directory.
- The advisor review added three rules before dispatch. `cataloged` moves only to `erased`. `staged` can move to `duplicate`. `can_advance_to(s, s)` is false, because the API absorbs an identical repeat before it checks the table.
- After the typed form landed, four contract rows were changed to match it: `mtime_secs` and `mtime_nanos` are split, the tag is one byte, an empty file differs from a torn header of 1 to 15 bytes, and the staging entry has at least 8 digits.
- These choices are not pinned by the contract, and P3-I1 inherits them. `ShootView::from_records` reports `Corrupt { offset }` with a record index, while `decode_journal` reports a byte offset. A frame length of 0 or over the maximum, with bytes following it, is `Corrupt`. `encode_frame` cannot fail, so the writer must enforce `MAX_PAYLOAD`. A `State` record with code `intent` still encodes.

## Verification

Run on macos-build-host on 2026-11-03 by the conductor, against the committed bytes.

- `cargo test -p fotella-app --test catalog_metadata_roundtrip`: `ok. 22 passed; 0 failed`, exit 0.
- `cargo test --workspace`: 80 result lines, 926 passed, 0 failed, 9 ignored, exit 0. That is 893 from increment 6, plus 29 `import_journal` tests and 4 `fs_ops` tests. The run was not in the foreground. A first run with `--exclude fotella-edit` was stopped by the tool limit after 32 result lines with 0 failed. The full run was then detached and watched in 580 s foreground slices. It took about 39 minutes, not 419 s.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. The only warning is the existing `block v0.1.6` notice.
- `cargo fmt --all -- --check`: exit 0.
- Two test failures came from a scratch directory shared by two concurrent `cargo test` processes. Both were outside the gates. No test was changed. The hoist worker was stopped before it reported. The gate runs cover its verify commands.

## Commits

`e4eaa72` is the contract, with 1 file. `b93f0a8` is the typed form and the hoist, with 10 files. Each carries `[skip ci]` and was pushed. After the push, `git log --oneline -4` read `b93f0a8`, `e4eaa72`, `95fda58`, `fbaa2e7`. `git status --short` was empty, and `git rev-list --left-right --count HEAD...origin/main` read `0 0`. This ledger is committed separately.

## Left open

- The Windows branches of `encode_path`, `decode_path` and `MoveFileW` were never compiled on this host. The cross-OS runs wait for phase close.
- `ShootId` generation moves to P3-I1, and `RootId` generation to P3-I3. The `notify` and `rfd` verdicts are not yet in `docs/licence-gates.md`.
