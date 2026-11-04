# Phase 3 increment 3 ledger
**Scope.** P3-I3 ran on 2026-11-04: the bounded cancellable scan and the persisted multi-root library, under `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md` and section 17 of `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`. A first run built the catalog half and stopped on the worker-round cap with nothing committed. This run finished it.
**Seat override.** The Phase 3 package assigns `crates/fotella-app/**` to the Codex seat. Codex is on lighter work this cycle, so Claude Code carried `fotella-app/src/{library,lib,metadata}.rs` and `tests/import_crash_resume.rs`, and the commits record it. `main.rs` stayed outside the override and is untouched. This run used two worker rounds. The conductor wrote the contract amendments and this ledger, ran the gates and committed.
**What landed.** Scan bounds and cancellation at step boundaries, batched commits, and a reconcile that re-reads the marker inside its write transactions. The persisted set in `fotella-library.roots`, the yield seam `Library::spawn_scan` and `ScanHandle`, and the application seam `fotella_app::library::AppLibrary` in `crates/fotella-app/src/library.rs`, which pairs one `Library` with the `SidecarMetadata` store and only delegates. `SidecarMetadata::with_index` is its one accessor. Like `import`, the seam is declared in `lib.rs` only.
**Decisions.**
- The seam's mutations and `AppLibrary::scan` share the store's one connection and `scan` holds its lock for the pass, so a progress callback must not call the store. Reads during a pass use `spawn_scan`, which opens its own connection.
- `pick_root` now takes the index. It rebases each dropped clone path's rows onto the kept path, so ids survive. On `PathAlreadyIndexed` the rebase rolls back whole and all of that dropped path's rows are deleted. Rows move first and the file second, so a repeat pick finishes.
- Contract amended to match the code: the marker is also re-read inside the relink transaction; absence means `NotFound` or `NotADirectory` only, so a denied stat keeps the row; `max_entries: Some(0)` truncates at `walked == 0` before the root is opened; plain `Scanner::scan` skips nested marker directories, an amendment to frozen section 10.
- The contract header asks for a row and its typed form in one commit. This increment's brief asked for separate commits, so they landed as adjacent commits, as P3-I2 did.

**Scan bounds.** `max_entries: Some(n)` ends `Truncated` with `walked == n` once the n-th entry is handled, so a tree of exactly n entries is `Truncated`. `None` is unbounded and remains `ScanOptions::default()`. `ScanOptions::library_default()` sets `LIBRARY_SCAN_MAX_ENTRIES`, 10 000 000 per root, a guard and not a measured capacity. A batch is up to 256 photos and progress reports at least every 1 024 entries.
**What a cancelled scan guarantees.** The token is checked before each walked entry and each reconcile row, and cancel wins over truncation at the same entry. Whole committed batches are kept. The batch in hand and deferred paths are discarded, with no relink and no prune. Later roots report `NotStarted`. One complete pass then reaches the state of an uninterrupted pass, and a further complete pass changes no row. The boundary is the next entry, not a wall-clock promise.
**Multi-root decisions.** The set lives beside the database, not in it, so an index rebuild cannot lose it.
- Duplicate, by path or device and file id: `AlreadyPresent`, nothing written.
- Nested, either direction: `NestedRoot` before any marker is written, and the outer scan does not enter it.
- Moved: `Relocated`, rows rebased with ids and hashes kept, rows first and file second.
- Cloned: both rows kept and neither scanned until `pick_root`.
- Damaged: `Corrupt`; newer version: `VersionTooNew`. Neither is read as empty, and neither mutates.
- Absent, marker-missing, unreadable, token-mismatch: reported, row kept, nothing pruned.

**Acceptance cases.** All in `crates/fotella-app/tests/import_crash_resume.rs`, every mutation and row query through `AppLibrary` and its store. A grep of the first ten cases for `CatalogIndex`, `Scanner` and `Library::` found none outside the seam's `AppLibrary::open`; the last two were added later under the same rule and were not re-grepped. Required: `library_bounded_scan_stops_at_its_bound`, `library_cancelled_scan_converges_and_a_second_pass_changes_nothing`, `library_multi_root_library_survives_a_restart`, `library_root_absent_on_reopen_is_reported_and_its_rows_kept`, `library_duplicate_root_is_already_present_and_writes_nothing`, `library_nested_root_is_refused_both_ways`, `library_moved_root_rebases_rows_keeping_ids`. Added: `library_spawned_scan_uses_its_own_connection_and_rows_reach_the_store`, `library_removed_root_forgets_rows_and_keeps_files`, `library_cloned_root_is_unavailable_until_a_pick_keeps_one`, `library_marker_lost_mid_pass_writes_nothing`, `library_damaged_roots_file_is_refused_not_read_as_empty`.
**`pick_root` case.** `picking_a_clone_moves_the_dropped_rows_keeping_ids` fails without the fix at `library_scan.rs:1059`, left `None`, right `Some(3)`.
**Mutants.** One fault at a time, reverted by file copy, sha1 of `library.rs`, `index.rs` and `scan.rs` equal to their pre-mutant backups. A is the `library_` acceptance filter, C is `library_scan`. M4, M5, M10 and M12 first survived in at least one suite, so tests were added and those four rerun; their rows show the rerun. The others were not rerun after the tests were added.

| Id | Fault | A caught by | C caught by |
|---|---|---|---|
| M1 | nested refusal off, inner | `library_nested_root_is_refused_both_ways` | `a_nested_add_is_refused_both_ways_before_any_marker` and 2 more |
| M2 | nested refusal off, outer | same | same and `a_differently_cased_nested_add_is_refused` |
| M3 | duplicate refusal off | `library_duplicate_root_is_already_present_and_writes_nothing` | `a_duplicate_by_symlink_is_already_present_and_writes_nothing` and 1 more |
| M4 | delete-transaction marker read off | `library_marker_lost_mid_pass_writes_nothing` (added) | `a_marker_removed_during_the_pass_refuses_the_prune` |
| M5 | relink marker read off | `library_marker_lost_mid_pass_writes_nothing` (added) | `a_marker_lost_before_the_relink_writes_nothing` (added) |
| M6 | moved-root rebase skipped | `library_moved_root_rebases_rows_keeping_ids` | `a_moved_root_is_relocated_keeping_ids_and_hashes` and 1 more |
| M7 | bound off by one | `library_bounded_scan_stops_at_its_bound` | 4 tests |
| M8 | cancel ignored | `library_cancelled_scan_converges_and_a_second_pass_changes_nothing` | 5 tests |
| M9 | pick_root moves no rows | `library_cloned_root_is_unavailable_until_a_pick_keeps_one` | `picking_a_clone_moves_the_dropped_rows_keeping_ids` and 1 more |
| M10 | damaged file read as empty | `library_damaged_roots_file_is_refused_not_read_as_empty` (added) | `a_damaged_byte_is_corrupt_with_no_mutation` |
| M11 | scan enters a marked directory | `library_nested_root_is_refused_both_ways` | `a_nested_marker_directory_is_skipped_reported_and_not_counted` and 1 more |
| M12 | any stat error counts as absent | passes; not exercised through the seam | `a_row_whose_stat_is_denied_is_kept_not_pruned` (added) |

**Verification.** Run on sigmamini on 2026-11-04, sequentially, on the bytes committed in the work commit. `cargo test -p fotella-app --test import_crash_resume`: 130 passed, 0 failed, exit 0. `cargo test -p fotella-app --test catalog_metadata_roundtrip`: 22 passed, 0 failed, exit 0. `cargo test -p fotella-catalog`: 182 passed, 0 failed, exit 0, of which `library_scan` is 49. `cargo clippy -p fotella-app -p fotella-catalog --all-targets -- -D warnings`: exit 0. `cargo fmt --all -- --check`: exit 0. No test was weakened; the one count changed in the moved-root case rises by one for the imported row. The catalog gate outlived a 590 s shell limit and finished in the background; `library_scan` sat at 0% CPU before starting and then ran in 1.18 s, which the conductor reads as a first-launch scan of a fresh binary, not proven.
**Commits.** `f03b613` contract, 1 file. `899ad98` work, 10 files. This ledger is committed separately. After the work push: `git log --oneline -5` read `899ad98`, `f03b613`, `a619b15`, `f628c57`, `43ecd7a`; `git status --short` was empty; `git rev-list --left-right --count HEAD...origin/main` read `0 0`.
**Left open.**
1. Carry-forward, out of scope here: the window still blocks during the initial scan because `main.rs` scans first, and the seam and call sequence in 17.5 are the deliverable. `MembershipWrite` stays a read check until the increment owning the import engine revisits it. Retry on a busy database stays with the seat owning the import path.
2. `cargo test --workspace` was not run, by instruction; it belongs at phase close.
3. macOS only, on a case-insensitive volume. The case-sensitive branches of both differently cased tests have not run, and they wait for the Linux pass.
4. On a `pick_root` collision, every row of the dropped path is deleted, including rows that could have moved, so those files get new ids on the next scan. Durable metadata returns from sidecars.
5. A real hash reaches the seam only in the moved-root case, through the importer. The other acceptance cases hold `content_hash` as `None`, so their row equality says nothing about hashes.
6. `library_spawned_scan_uses_its_own_connection_and_rows_reach_the_store` shows rows reaching the store after `join`. It does not independently prove a second connection, which rests on the catalog's spawn code.
7. `a_row_whose_stat_is_denied_is_kept_not_pruned` is unix only and skips its assertion when the stat is not denied, as under root.
