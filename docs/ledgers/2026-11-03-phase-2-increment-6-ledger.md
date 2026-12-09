# Phase 2 increment 6 ledger

Phase 2 increment 6 ran on 2026-11-03 and closes Phase 2 on macOS. It delivers the remaining roundtrip cases, partial folder-move recovery, the duplicate finder as a toolbar chip, and the two-writer conflict as a status badge. The interactive merge dialog is deferred under ruling 9 of `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md`. The contract is `docs/2026-11-03-phase-2-seam-and-timestamp-contract.md`. Sections 1 to 5 are unchanged, and this increment adds section 6. Step 0 pinned the Kiro legacy-prefix ruling in the declaration block of `crates/fotella-edit/src/sidecar.rs`, in its own commit `e6e9ee5`. That commit changed no code.

## Seat override

The Codex seat is barred until 2026-11-04 00:19 MST, so Claude Code carried the Codex-owned paths, and the work commit message records the override. Before dispatch, the conductor froze the seam additions `duplicates()` and `conflicts()` in `crates/fotella-ui/src/metadata.rs`, along with contract section 6. Two workers then ran in parallel on disjoint files. A sonnet worker took the app store and the roundtrip test. An opus worker took the gallery, the loader and the toolbar.

## Surface found before the change

- The roundtrip file had 14 tests. It had no conflict case, undo case, cache rebuild or move recovery. Every store write called `publish` with no fault hook, and `move_photo` had no step hook.
- `CatalogIndex::exact_duplicates` (`crates/fotella-catalog/src/index.rs:714`) had no production caller. `classify` reached production only through `read_metadata`.

## What landed

- `crates/fotella-app/src/metadata.rs`: `MoveStep` (`:51`), the test seams `with_fault` (`:125`) and `with_move_fault` (`:136`), `recover_move` (`:478`), `duplicates` (`:852`) and `conflicts` (`:868`). Every store publish now goes through `publish_with`.
- `crates/fotella-ui/src/loader.rs`: the pipeline's paths can be updated (`set_path`, `path`). The `unloadable` guard is removed.
- `crates/fotella-ui/src/gallery/shell.rs`: `duplicate_chip` on the Filters column, and the conflict line in `status_bar` beside the album status.
- `crates/fotella-ui/src/gallery/meta.rs`: `load_duplicates`, `duplicates_only`, `check_conflicts`.
- `crates/fotella-ui/src/gallery/albums.rs`: `resort` groups entries by `folder_of`, not by `Folder.range`. Both increment 5 defects are fixed.
- Gallery tests, new: `a_resort_ranks_a_moved_photo_within_its_destination_folder`, `a_resort_ranks_a_pasted_copy`, `the_duplicate_chip_shows_only_duplicates_and_off_restores`, `without_an_index_the_duplicate_chip_is_disabled`, `a_conflict_shows_a_status_line_and_none_shows_nothing`.
- Gallery tests changed in place, with coverage intact: `cut_then_paste_moves_the_photo_into_the_folder` now asserts the loader holds the new path and requests it, instead of asserting the photo is unloadable. `copy_then_paste_adds_a_photo_and_keeps_the_clipboard` also asserts the copy's loader path.

## Package-named cases in `crates/fotella-app/tests/catalog_metadata_roundtrip.rs`

- Present before, kept: interrupted migration `interrupted_migration_leaves_previous_version` (`:413`), future-schema refusal `future_schema_refused_without_mutation` (`:372`), equal bytes `equal_bytes_distinct_identities` (`:476`), sidecar and index disagreement `sidecar_wins_over_stale_index` (`:433`). The move and byte-identity rows are `courtesy_import_restart_edit_search_move_reopen` (`:162`), `album_membership_survives_a_move` (`:941`), `move_through_the_app_store_keeps_every_value` (`:1024`), `move_into_an_occupied_destination_changes_nothing` (`:1112`) and `copy_through_the_app_store_carries_metadata_not_history` (`:1168`).
- Missing before, added through the app stores: legacy writer after cutover `legacy_writer_after_cutover_is_a_conflict` (`:1322`), undo to empty `undo_to_empty_interleaved_with_metadata` (`:1371`), cache rebuild `cache_rebuild_from_sidecars_through_the_store` (`:1426`), and partial folder-move recovery `partial_folder_move_recovery` (`:1529`), which covers one case per `MoveStep`, with refusals in `recovery_refuses_what_it_cannot_do_safely` (`:1630`). Also added: an injected failed save `injected_failed_save_preserves_source_and_unrelated_sections` (`:1710`), and store-level versions of disagreement `sidecar_and_index_disagreement_resolves_to_the_sidecar` (`:1468`) and equal bytes `duplicates_group_equal_bytes_with_distinct_identities` (`:1679`).

## Decisions taken this round

- Interrupted migration and future-schema refusal stay direct on `CatalogIndex::open`, because both happen before a store exists.
- `recover_move` is called with the original move's arguments and does not scan the library. It refuses in these cases: a move that never started, records that differ between the two sidecars, a file at both paths with different bytes, and a row at both paths or at neither. Records are never merged. A second run changes no byte and no row.
- The undo case drives `SidecarEdits` with `EditStack::undo`, because the app has no higher undo entry point. The conflict case reads per-key provenance through `read_metadata`, and checks the store through `conflicts()` and `load`.
- The conflict check runs whenever the shown set changes, never per frame. The chip uses the text glyph U+29C9, because `Glyph` has no duplicates icon.

## Verification

Run on macos-build-host on 2026-11-03 by the conductor, on the committed bytes.

- `cargo test -p fotella-app --test catalog_metadata_roundtrip`: `test result: ok. 22 passed; 0 failed`, exit 0.
- `cargo test --workspace`: 79 result lines, summing to 893 passed, 0 failed and 9 ignored, exit 0. The first run was stopped by the tool's time limit after 31 result lines with no failure (`increment7_budget` alone takes 419 s). The detached rerun passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. The only warning is the existing `block v0.1.6` notice.
- `cargo fmt --all -- --check`: exit 0.

## Commits

`c3fc907` is the work and `04c82a6` is the contract, each with `[skip ci]` and pushed. After the push, `git log --oneline -4` read `04c82a6`, `c3fc907`, `e6e9ee5`, `fd53885`. `git status --short` was empty, and `git rev-list --left-right --count HEAD...origin/main` read `0 0`. This ledger is committed separately.

Follow-up: `d6f6a95` lists the `recover_move` refusals as shipped in the contract section 6 row. It changes no code.

## Left open

- A decode already in flight when a photo moves still reads the old path. It can show a failed thumbnail until the photo is requested again.
- `recover_move` has no production caller. Detecting a half-done move across the library without its arguments is Phase 3 journal work.
- Still open from increment 5: a paste into the single default "Photos" folder never matches a folder, the provenance of a moved photo's legacy section is unresolved, and moving a whole folder is not built.
- No app run. The cross-OS phase-close runs on the Linux and Windows homelab hosts have not been done.
