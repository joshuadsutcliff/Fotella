# Phase 3 increment 3b ledger
**Scope.** P3-I3b ran on 2026-11-04 from `7fd24df`: the corrections to P3-I3 from Kiro's closure review and the frontier advisor's ruling, in `crates/fotella-catalog/**`, the contract and the ledgers. `crates/fotella-app/**` and `crates/fotella-ui/**` are untouched. Claude Code carried it alone, with the advisor consulted before the edits and before this ledger's commit. It closes items 2 and 4 of the P3-I3 ledger's "Left open".
**What landed.**
- A: a root with an unreadable subdirectory completes its pass, in `scan.rs` and `library.rs`.
- B: `CatalogIndex::rebase_or_delete_root`, used by `pick_root`. `rebase_root` keeps its all-or-nothing behaviour for a relocation.
- C: three tests for `max_entries: Some(0)`. The early check stays.
- D: the workspace gates ran on these bytes.
- E: both statements in the P3-I3 ledger are corrected in place. The older commit messages still give the lighter-workload reason, because history on main is not rewritten.
- The contract now says the marker re-read narrows the race. No sentence said it closed it, so the correction is a new sentence in 17.4.
**Decisions.**
- `Scanner::scan` keeps its refusal. It returns only photos, so skipping would be a silent gap, and `main.rs:387` and `:491` call it from outside this lane. A complete walk with anything unreadable is `CatalogError::Io` at the first path. Its source is now a generic error, so the original `io::ErrorKind` is lost there. Section 10 is amended.
- A failure with no path, which walkdir reports for a failed directory iteration, names the walk's start. Rows in that directory cannot be identified, so nothing under that root is treated as vanished.
- Three existing tests change because the behaviour changes, one more than the brief named. `an_error_in_one_root_is_failed_and_later_roots_still_run` relied on a locked subdirectory failing the pass and now uses a mode `0111` root. `a_row_whose_stat_is_denied_is_kept_not_pruned` drops its exclusion and proves the reconcile ran through a pruned row. `picking_a_clone_after_a_collision_deletes_the_dropped_rows` becomes `picking_a_clone_after_a_collision_deletes_only_the_colliding_row`.
- Removing that exclusion would have left the absence rule without a test, because the unread rule now also protects a denied row. `a_denied_stat_in_an_excluded_directory_is_not_an_absent_file` keeps it isolated, as M15 shows.
- `rebase_root` and the new method share a new private `place_moves`, so the park-and-place logic is not duplicated.
**Unreadable-directory semantics as recorded.**
- A walk error at depth 0 ends the walk with that error. At depth 1 or deeper it is counted, emitted, named in `ScanEnd::unreadable` and followed by the cancel and bound checks. It is not retried.
- A directory that cannot be listed counts twice in `walked`: its own entry, then its failure.
- A metadata error on a counted file names that file and skips the photo.
- The reconcile leaves rows under an unreadable path out of the vanished set, so they are neither relinked away nor pruned. Mode `0111` needs this rule, because a gone file there stats `NotFound`. A gone file in an unread directory keeps its row until a pass can read that directory.
- `RootScanResult::Failed` now means the pass failed: the root at depth 0 could not be read after its status check, the marker was lost or replaced mid-pass, or a SQLite transaction failed.
**Per-row `pick_root` rule.** One immediate transaction per dropped path. A row whose rebased destination is already indexed is deleted, and the row there keeps its id, hash and child rows. Every other row moves keeping its own. A destination under the dropped path is itself moving, so it does not count as indexed.
**Mutants.** One fault at a time, run against the crate's unit tests and `library_scan`, not the app acceptance suite. Restored by file copy, with sha1 of `scan.rs`, `library.rs` and `index.rs` checked after each and equal to the gated bytes at the end: `89b3666`, `49ce75b`, `3900b7c`. All 15 caught, none survived.

| Id | Fault | Caught by |
|---|---|---|
| M1 | depth 0 treated as a descendant | `a_root_that_cannot_be_listed_is_an_error_and_not_a_skip`, `an_error_in_one_root_is_failed_and_later_roots_still_run` |
| M2 | depth 1 aborts the walk | `an_unreadable_subdirectory_is_skipped_counted_and_reported` and 5 more |
| M3 | unread rows stay in the vanished set | `a_gone_file_under_a_searchable_unlisted_directory_keeps_its_row`, `a_row_under_an_unread_directory_is_not_relinked_away` |
| M4 | failure branch skips post-entry checks | `a_tree_of_unreadable_entries_obeys_its_bound` |
| M5 | descendant failure not counted | `an_unreadable_subdirectory_is_skipped_counted_and_reported` and 2 more |
| M6 | descendant metadata error aborts | `a_metadata_error_on_a_descendant_skips_the_photo_and_reports_it` |
| M7 | plain scan drops its refusal | `plain_scan_still_refuses_an_unreadable_subdirectory` |
| M8 | pick deletes all dropped rows on a collision | `picking_a_clone_after_a_collision_deletes_only_the_colliding_row` |
| M9 | per-row rebase drops the hash | same |
| M10 | per-row rebase changes the id | same and 2 more |
| M11 | collision deletes the kept row | same and `a_per_row_rebase_reports_what_it_moved_and_deleted` |
| M12 | own-tree destination counts as indexed | `a_per_row_rebase_inside_its_own_tree_deletes_nothing` |
| M13 | zero-bound check removed | `a_zero_bound_truncates_at_zero_with_no_photos`, `a_library_scan_with_a_zero_bound_commits_and_prunes_nothing` |
| M14 | zero bound checked before cancel | `a_token_already_set_wins_over_a_zero_bound` |
| M15 | any stat error counts as absent | `a_denied_stat_in_an_excluded_directory_is_not_an_absent_file` |

**Verification.** Run on macos-build-host on 2026-11-04.
1. `cargo test -p fotella-catalog`, first signal, one test short of the final bytes: 195 passed, 0 failed, exit 0.
2. `cargo test --workspace --no-fail-fast`, final bytes: 1189 passed, 0 failed, 40 ignored, 85 binaries, exit 0, about 37 minutes. An earlier run hit the 1-hour background limit the conductor had set, with 48 binaries reporting and no failure. Why that run took longer is not known.
3. `cargo clippy --workspace --all-targets -- -D warnings`: exit 0.
4. `cargo fmt --all -- --check`: exit 0.
5. `cargo test -p fotella-catalog`, final bytes, after the mutants: 196 passed, 0 failed, exit 0, of which `library_scan` is 62, up from 49.
**Commits.** `91f392e` contract, 1 file, no Rust. `604e443` code and tests, 4 files. This ledger and the P3-I3 corrections are committed separately and change no Rust. Read back after the code push:
- `git log --oneline -5`: `604e443`, `91f392e`, `7fd24df`, `41c176f`, `27491d0`.
- `git status --short`: ` M docs/ledgers/2026-11-04-phase-3-increment-3-ledger.md`.
- `git rev-list --left-right --count HEAD...origin/main`: `0 0`.
**Left open.**
1. `main.rs` still calls plain `Scanner::scan`, so the binary still fails its scan on an unreadable subdirectory. That is the app lane's, with the window wiring.
2. Nothing surfaces `ScanEnd::unreadable` to a user yet. The metadata projection gap stays with P4-I4 by the advisor's ruling.
3. The no-path failure has no test, because no way was found to make a directory iteration fail on demand. A root whose iteration fails this way arrives at depth 1 and reports `Complete` with the root named unreadable, not `Failed`. It prunes nothing.
4. The permission tests are unix only and return early when the premise does not hold, as under root. Their mutants prove they bind on this machine, under this user, on macOS. The Linux pass has not run.
5. M4 cannot separate the cancel check in the failure path from the one at the top of the loop, since either stops the next entry. The cancel unit test covers the outcome and the bound test catches the mutant.
