# Phase 3 increment 2b ledger
**Scope.** P3-I2b ran on 2026-11-03: the erase source re-check, a blocking fix before the Phase 3 close, under `Areas/Work/Projects/Fotella/Prep/2026-11-03-P3-I2-Closure-Review-Kiro.md` and contract `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`. It closes item (1) of the P3-I2 ledger's "Left open".
**Contract ruling taken.** `cataloged` to `erased` now re-verifies the source identity under section 7 immediately before the unlink. New row `cataloged` to `failed`: on a changed source nothing is unlinked and a failure is recorded. Amended sections 1, 2, 3, 4, 6, 12 and 15. The journal version stays 1: a new reason value is neither a new record kind nor a new tag.
**New reason.** `FailReason::EraseSourceChanged`, code 7, token `erase_source_changed`, declared in `crates/fotella-catalog/src/import.rs` and section 6 of the contract. The journal store refuses `cataloged` to `failed` with any other reason, with no write, so an unlink or sync failure still cannot be recorded `failed`.
**Before.** `erase` bound `let (source, _) = intent_of(...)`, threw the identity away and called `fs::remove_file(&source.path)`. No re-stat, no comparison.
**After.** `erase` keeps the identity from `intent_of`, re-stats behind `EraseSourceRestat` and calls `source.compare`.
- `Same`: unlink as before.
- `Changed`: `failed(erase_source_changed)`, entry in the new `EraseReport.refused`, file left on disk, the pass continues.
- `NeedsContentCheck` (a FAT hour shift across a remount): behind `EraseContentCheck`, hash the source against the entry's staged BLAKE3. Equal unlinks, different refuses.
- Source already absent: counts as unlinked, as before.
- A re-stat or content read error: stays `cataloged`, reported in `report.failed`, nothing unlinked, nothing appended. A transient card read must not write a terminal record.
**Decisions.**
- Ownership extended to `crates/fotella-catalog` on the conductor's decision. The brief named the app crate and the contract, but the contract requires the typed form, so the reason, the transition arm and the journal guard live there. `fotella-image` was not touched. Three assertions in `crates/fotella-catalog/tests/import_journal.rs` changed because this ruling changes what they assert: `from_code(7)` is now a reason, the `cataloged` transition row gains `failed`, and the allowed count moves from 15 to 16.
- Measured: no path removes files or library rows, or hides a photo, because an entry's latest state is `failed`. The import API is used only in `fotella-app/src/import.rs`, `fotella-catalog/src/{journal,lib}.rs` and their tests; `fotella-ui` has no consumer. So `failed(erase_source_changed)` is library-resident: the photo stays. `retire` may now delete the journal file of a shoot ending in this state, which removes metadata only.
- Chosen fail-safe, in section 12: eligibility is checked once at the start of a pass, so a refusal does not stop the other entries in that pass. A later pass finds the shoot ineligible, so anything still `cataloged` after a crash or a transient failure keeps its source and is never auto-erased. There is no re-request path in 1.0.
- `recover` needed no change. Its non-erasing branch already gates `source_missing` on `exists`, so a refused shoot does not misreport present sources as missing.
**Accepted for 1.0, the residual gap.** A re-stat leaves a time-of-check-to-time-of-use gap between the comparison and the unlink. A file swapped into that window is still unlinked. Closing it needs the unlink keyed to the file identity rather than the path, which is heavier than this increment. This fix is not airtight. It closes the realistic lifecycle case, a card reshot between the import and a deferred erase.
**Accepted for 1.0, the identity blind spot at erase.** The re-check uses the contract's identity rule, which binds no inode. A replacement with the same length, same device and the same mtime within granularity still compares `Same` and is unlinked. This is a residual data-loss path, not only an integrity one.
**Carried, the sibling.** Source identity binds no inode, so a same-length, same-mtime replacement before the first copy is adopted as unchanged and the wrong bytes are catalogued. That is data integrity rather than data loss, and it is out of scope here. One fix posture covers it and the blind spot above: the next increment that touches identity picks both up deliberately.
**Behaviour to expect.** `compare` treats a different device id as `Changed`. If a remount changes the device id, a deferred erase refuses that entry even when the file is the same, and the shoot becomes ineligible. That fails safe by keeping the file. Whether real card remounts change the id on each platform is not measured here.
**Tests.** `crates/fotella-app/tests/import_crash_resume.rs` grows from 104 to 116, and checkpoint kinds from 45 to 47.
- Refusal: `erase_refuses_a_replaced_source_and_processes_the_others`, `erase_refuses_a_same_length_replacement_with_a_new_mtime`. Pass.
- Inverse guard: `erase_of_an_unchanged_source_still_erases`. Pass.
- Deferred: `deferred_erase_through_recovery_keeps_the_replacement`. Pass.
- Past erase: `erase_does_not_reexamine_an_entry_past_erase`, covering `erased` and `failed(erase_source_changed)`. Pass.
- Also: both hour-shift outcomes, stat and content read failures staying `cataloged`, `crash_at_failed_append_on_erase_refusal`, `crash_at_erase_source_restat`, `crash_at_erase_content_check`, and two store tests in `crates/fotella-catalog/tests/journal_store.rs`.
- Worker-run mutants: comparison forced to `Same` failed 9 tests, including the refusal and deferred cases; `Changed` reported without recording `failed` failed 6. The "no staged record" branch has no test and is unreachable through the public journal API.
**Gates.** Run by the conductor in this order, foreground, on the committed bytes.
1. `cargo test -p fotella-app --test import_crash_resume`: 116 passed, 0 failed, exit 0.
2. `cargo test -p fotella-app --test catalog_metadata_roundtrip`: 22 passed, 0 failed, exit 0.
3. `cargo clippy -p fotella-app --all-targets -- -D warnings`: exit 0.
4. `cargo fmt -p fotella-app -- --check`: exit 0.
Added because the catalog crate changed: `cargo test -p fotella-catalog` 119 passed, 0 failed, exit 0; its clippy and fmt check, exit 0 each. The workspace suite was not run, by the brief; it runs at phase close.
**Commits.** `0eb684a` contract, 1 file. `27a9966` engine, typed form and tests, 6 files. This ledger is committed separately. Read before the ledger commit: `git log --oneline -4` read `27a9966`, `0eb684a`, `7427774`, `f6f5561`; `git status --short` was empty; `git rev-list --left-right --count HEAD...origin/main` read `0 0`.
