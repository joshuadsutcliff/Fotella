# Phase 2 increment 5 ledger

Phase 2 increment 5 ran on 2026-11-03. It closes the package rows folder metadata and file operations, Invert Selection, and Cut, Copy, Paste and Move, under ruling 9 of the plan `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md`, which splits off the recovery path. The contract is `docs/2026-11-03-phase-2-seam-and-timestamp-contract.md`. Sections 1 to 4 are unchanged, and this increment adds section 5. Step 0 closed the courtesy-read carry-over in the increment 4 ledger, in its own commit `5c6282c`.

## Seat override

The Codex seat is barred until 2026-11-04 00:19 MST. Claude Code carried both halves, including the Codex-owned paths `crates/fotella-ui/src/**` and `crates/fotella-app/src/**`, and recorded the override in the work commit message. Workers held disjoint files, one writer per file. Round 1: a sonnet worker took the seam and `copy_records`. Round 2, in parallel: a sonnet worker took the app store and the roundtrip test, and an opus worker took the gallery. A haiku worker removed one unneeded `mut` that clippy flagged.

## Surface found before the change

- `move_records` and `move_records_within` (`crates/fotella-edit/src/sidecar.rs:913,944`) and `CatalogIndex::move_path` (`crates/fotella-catalog/src/index.rs:513`) had no production caller. Only tests called them.
- `restore_no_replace` (`crates/fotella-ui/src/gallery/desk.rs:13`) is called by the application, from Undo Delete (`Gallery::untrash`) only. `Desk::trash` is called from Delete. Neither one is a user move.
- No photo copy, rename or move-to-folder existed in production. Cut, Copy, Paste and Invert Selection were disabled menu rows, and Rename still is.
- The sections that travel are `fotella.edit:`, `fotella.undo:`, `fotella.redo:` and `fotella.meta:`, keyed by file name (`MOVED_KINDS`, `sidecar.rs:835`), with the `grainfold.` spellings. There is no fifth per-file kind. The album book is per library, and the legacy INI is read-only.

## What landed

- `crates/fotella-ui/src/metadata.rs:180,188`: `move_photo` and `copy_photo`, with refusing defaults.
- `crates/fotella-edit/src/sidecar.rs:934`: `copy_records` carries edit and meta. It does not carry undo and redo.
- `crates/fotella-app/src/metadata.rs`: `check_transfer` (`:314`), `require_unindexed` (`:348`), `move_photo` (`:569`), `copy_photo` (`:623`).
- `crates/fotella-ui/src/gallery/clipboard.rs` (new): `invert_selection` (`:32`), `clip` (`:62`), `paste` (`:84`); the grid follows through `moved` (`:166`), `add_copy` (`:187`) and `regroup` (`:215`).
- `crates/fotella-ui/src/gallery/commands.rs:414-455` enables the four rows, and `commands.rs:224-231` binds them. `crates/fotella-ui/src/gallery/shell.rs` takes the rail count from `folder_size`.
- Roundtrip tests, all through `SidecarMetadata`: `album_membership_survives_a_move` (`:932`) now moves through `store.move_photo`; new are `move_through_the_app_store_keeps_every_value` (`:1015`), `move_into_an_occupied_destination_changes_nothing` (`:1103`) and `copy_through_the_app_store_carries_metadata_not_history` (`:1159`).
- Nine new gallery tests at `gallery.rs:12047-12220`, plus unit tests for `copy_records` and the `NoMetadata` refusals.

## Decisions taken this round

- Every refusal is checked before the first write. A collision means any of these at the destination: a file, a record section, or an indexed path. Moving into the photo's own folder is also refused. No collision is renamed automatically.
- The file moves by `hard_link` then `remove_file`, so it never overwrites. A cross-volume move is refused, with no copy-then-delete fallback.
- The destination sidecar is published before the source, so a crash duplicates records rather than losing them.
- A copy is a new identity with its own row. It carries meta and edit, not history.
- The clipboard is in-app, not the system clipboard. Paste goes into the focused photo's folder, applies photo by photo, and stops at the first refusal. A Cut is cleared by the paste and a Copy is kept.
- `courtesy_import_restart_edit_search_move_reopen` keeps the increment 1 catalog sequence as the catalog-level row. Every app-level move row goes through the store.

## P2-I6 recovery scope

A cross-folder move touches four things, in this order: the image file, the destination `.fotella.ini`, the source `.fotella.ini`, and the index row (`move_path`, then reproject). A failure after the first one names the step and leaves what was done. No recovery was needed to close this increment.

## Verification

Run on macos-build-host on 2026-11-03 by the conductor, on the bytes that were committed.

- `cargo test -p fotella-app --test catalog_metadata_roundtrip`: `test result: ok. 14 passed; 0 failed`, exit 0.
- `cargo test --workspace`: 79 result lines, summing to 880 passed, 0 failed and 9 ignored, exit 0. The first run was stopped by the tool's time limit after 32 result lines with no failure, and the rerun passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. The only warning is the existing `block v0.1.6` notice.
- `cargo fmt --all -- --check`: exit 0.
- Changed in place, with coverage intact: in `select_all_selects_every_shown_photo` the Invert row is now expected bound and gives the edit-view reason. The shortcuts-window test now lists Invert Selection.

## Commits

`bf409d8` is the work and `09aaab1` is the contract, each with `[skip ci]` and pushed. After the push, `git log --oneline -4` read `09aaab1`, `bf409d8`, `5c6282c`, `bfbdedf`. `git status --short` was empty, and `git rev-list --left-right --count HEAD...origin/main` read `0 0`. This ledger is committed separately.

## Left open

- The thumbnail loader still holds the old paths. A moved or copied photo with no thumbnail ready shows a blank cell, because a guard keeps the loader off it. `resort` still reads `Folder.range`, so a capture-date re-sort after a move can rank the photo by its old folder.
- A paste into the single default "Photos" folder never matches a folder.
- A moved photo's legacy section stays in the old folder, and the provenance-after-move rule is unresolved. Moving a whole folder is not built.
- No app run. GPS is not derived from EXIF. Linux, Windows and hosted CI have not been run.
