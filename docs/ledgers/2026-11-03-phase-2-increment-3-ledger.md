# Phase 2 increment 3 ledger

Phase 2 increment 3 ran on 2026-11-03. It closes the package rows Properties and EXIF, capture-date sort, and Adjust Date (plan `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md`, reconciled rulings 3 and 4). The contract it froze is `docs/2026-11-03-phase-2-seam-and-timestamp-contract.md`.

## Seat override

The Codex seat is barred until 2026-11-04 00:19 MST. Claude Code carried both halves, including the Codex-owned paths `crates/fotella-ui/src/**` and `crates/fotella-app/src/**`, and recorded the override in the work commit message. Workers held disjoint files, one writer per file: one sonnet worker took catalog and edit, one opus worker took the UI, and both ran at once. A second opus worker, in a later round, took the app and the roundtrip test. A haiku worker added one lint attribute to `crates/fotella-app/examples/metadata.rs:10` after gate 3 first failed.

## What landed

- `crates/fotella-catalog/src/timestamp.rs`: `normalise_capture_date` (`:52`) and `capture_date_from_unix` (`:100`), the only capture-date formatter, with no new dependency.
- `crates/fotella-edit/src/sidecar.rs`: `read_metadata` repairs or refuses the date (`:693`); `write_metadata` validates before any set (`:780`); `clear_metadata` (`:819`).
- `crates/fotella-app/src/capture.rs`: `exif_taken` (`:16`) and `derive` (`:38`).
- `crates/fotella-app/src/metadata.rs`: the derived date is fed into the projection (`:107`); `clear` (`:191`), `capture_order` (`:205`); `load` fills `capture` from the row (`:237`); `set_capture_date` (`:278`) and the seam's `clear` (`:301`).
- `crates/fotella-app/src/main.rs`: projection before grouping, then `capture_order` (`:210`); `library_ordered` (`:416`).
- `crates/fotella-app/src/thumbs.rs:355`: the Taken row goes through the normaliser.
- `crates/fotella-app/src/fixtures.rs:56`: `write_photo_taken`, now on the test seam (`lib.rs`).
- `crates/fotella-ui/src/metadata.rs`: `CaptureSource` (`:11`), `CaptureDate` (`:49`), `set_capture_date` (`:116`), `clear` (`:122`).
- `crates/fotella-ui/src/gallery/properties.rs`: `open_properties` (`:34`), `set_date` (`:85`), `revert_date` (`:104`), `properties_panel` (`:162`).
- `crates/fotella-ui/src/gallery/shell.rs`: View > Properties (`:478`), Picture Properties (`:551`), Adjust Date and Time (`:575`), the Info glyph (`:1231`).
- Tests: `crates/fotella-app/tests/catalog_metadata_roundtrip.rs:700` `adjust_date_through_the_app_store`; seven gallery tests at `crates/fotella-ui/src/gallery.rs:11537-11717`; `photos_within_a_folder_follow_the_capture_order` at `main.rs:853`.

## Decisions taken this round

- Clear removes the sidecar key and never writes an empty value. The authority table makes the date authoritative "only when the Fotella override key exists". Clearing an absent key publishes nothing. `.seed` siblings stay.
- A partial update leaves a `None` field untouched. The projection is always recomputed from the sidecar after the write, so both paths agree.
- The mtime fallback is UTC. EXIF time has no zone, and local time would sort differently on two machines.
- The UI never parses or formats a date. Raw input crosses the seam, and the app normalises it or refuses it with zero writes.
- Photos sort by capture date within a folder. Folders keep their mtime order, because converting the string back would need a second parser.
- The legacy file name stays `None` in production. Both named sources, the Phase 0 cutover record and the parity audit, show only the `.legacy.ini` placeholder. The real name is a retired spelling under the 2026-11-01 name rulings. It was not guessed or mined from history.

## Verification

Run on macos-build-host on 2026-11-03, by the conductor in the main loop.

- `cargo test -p fotella-app --test catalog_metadata_roundtrip`: `test result: ok. 8 passed; 0 failed`, exit 0, before and after the lint fix. The 7 earlier tests are unchanged apart from `.unwrap()` on `write_metadata`, which is now fallible.
- `cargo test --workspace`: 79 result lines, which sum to 843 passed, 0 failed and 9 ignored, exit 0. The 28 zero-test lines are doc-tests and lib targets that hold no tests. This ran before the one-line `#[allow(dead_code)]` in the example, which has no runtime effect.
- `cargo clippy --workspace --all-targets -- -D warnings`: the first run exited 101 because `write_photo_taken` was unused in the metadata example. After the fix it exited 0. The only warning left is the existing `block v0.1.6` future-incompatibility notice.
- `cargo fmt --all -- --check`: exit 0.

## Commits

`a92cd05` changes formatting only, 12 files. `e9925e1` is the work. `052dae0` is the contract. All three carry `[skip ci]` and are pushed. After the push, `git log --oneline -4` read `052dae0`, `e9925e1`, `a92cd05`, `e8c29e1`, and `git status --short` was empty. `git rev-list --left-right --count HEAD...origin/main` read `0 0`. This ledger is committed separately.

## Left open

- The production courtesy read still has no legacy file name. Closing it needs a ruling from Josh on whether the retired spelling may appear in the code. Closed 2026-11-03 by ruling: deferred to 1.x, the production value stays None.
- No app run. The Properties panel and Adjust Date are verified by unit tests and the roundtrip test only.
- Adjust Date applies to one photo at a time. There is no batch shift.
- The library reorders only at launch. Setting a date does not re-sort the open grid.
- GPS is still not derived from EXIF; it is passed as none.
- The provenance-after-move rule from increment 1 is still open.
- Linux and Windows have not been run, and hosted CI has not been run.
