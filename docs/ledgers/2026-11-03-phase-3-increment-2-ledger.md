# Phase 3 increment 2 ledger
**Scope.** P3-I2 ran on 2026-11-03: the fault-hook state machine and the crash matrix, under ruling 8 of `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md` and the contract `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`. The recovery oracle is contract section 3; the increment brief's "section 4" pointer reaches it through section 4's `recover` row.
**Seat override.** The Codex seat is barred until 2026-11-04 00:19 MST, so Claude Code carried `crates/fotella-app/src/import.rs` and `crates/fotella-app/tests/import_crash_resume.rs`, and both commits record it. Two opus workers ran in sequence as the only writer of those files, a sonnet worker wrote this ledger, and the conductor wrote the contract extension, ran the gates and committed.
**What landed.** `FaultHook` replaces `with_observer`: states `Running` and `Crashed`, faults `Crash`, `Io`, `PartialWrite`, `Cancel`. A checkpoint fires before the step it fronts, one per step at its own call site, so a crash there means the step did not happen. `Checkpoint`, `CheckpointKind::ALL` and `every_checkpoint_kind_has_a_named_case` tie the 45 kinds to the 45 named cases. Every case reopens the store from disk, recovers, and asserts zero change to the journal bytes, the destination tree hashes, the source tree hashes and the index rows after a second pass and after a third on a fresh engine. `crash_at_every_hit_in_a_full_run_converges` crashes at every hit of a full run and erase. Named rows: full disk (`full_disk_*`), changed source (`changed_source_*`, `changed_content_same_stat_on_recopy_is_source_changed`, `two_second_hour_shift_*`), destination collision (`collision_*`, `foreign_destination_after_publish_not_removed`), torn journal (`torn_tail_after_every_append_recovers`, `torn_published_is_adopted`, `mid_file_corruption_is_refused_without_mutation`), cancellation (`cancel_*`), recovery branches (`recover_*`).
**Decisions.** Checkpoints front their step rather than follow it, so an injected I/O error replaces the step. The engine re-stats the source before the copy, so a changed source is refused with no staging file and no destination. A shoot with no complete record made `recover` return an error forever; recovery now retires it (the one engine bug found by reading, fixed before the matrix ran). Recovery drives an unsealed shoot's recorded intents, never seals it and never erases. Cancel is one flag honored at step boundaries; once the catalog steps begin, the entry finishes to `cataloged`. A crash before the cancel append continues the import. Contract extended in `309fc1c`: section 2 intent to staged row, section 3 additions, section 4 `Importer::cancel`, section 15 seam. Torn-header repair at `journal.rs:315-321` stays in place and stays unreachable inside this increment: `add_intent`, `seal` and `cancel` fail at `view`, `advance` and `fail` fail at `latest_detail`, `retire` deletes without appending and `begin_shoot` makes a new file; `torn_header_repair_is_unreachable_through_the_public_store` proves it, and the on-disk states are covered by the `torn_header_prefix`, `torn_first_frame` and `empty_shoot_file` retirement tests.
**Verification.** Run on macos-build-host on 2026-11-03 sequentially on the bytes later committed, detached with exit markers and read in the same turn. `cargo test -p fotella-app --test import_crash_resume`: 104 passed, 0 failed, exit 0. `cargo test -p fotella-app --test catalog_metadata_roundtrip`: 22 passed, 0 failed, exit 0. `cargo test --workspace`: 83 result lines, 1048 passed, 0 failed, 34 ignored, exit 0; none of the ignored tests are in the acceptance test. `cargo clippy --workspace --all-targets -- -D warnings`: exit 0, with only the existing `block v0.1.6` notice. `cargo fmt --all -- --check`: exit 0. Two-pass convergence held at all 45 checkpoints. Worker-run mutants were killed: pre-copy check off, zero-record retire off, crash not honored, mismatch removal without the key check, catalog stopping on cancel. No test was weakened.
**Commits.** `309fc1c` contract, 1 file. `f6f5561` engine and test, 2 files. This ledger is committed separately. After the push: `git log --oneline -5` read `f6f5561`, `309fc1c`, `98dd1b0`, `d422cfc`, `8fe66ac`; `git status --short` was empty; `git rev-list --left-right --count HEAD...origin/main` read `0 0`.
**Left open.** (1) Erase does not re-check the source, so a different file written to the same card path after `cataloged` would be unlinked; this is data-loss shaped and needs a contract ruling. (2) A real no-space failure inside `SidecarMetadata::write` or `project_all` records `failed(io)` against section 6, because they return `String`; fixing it needs `metadata.rs`. The `SQLITE_FULL` and wrapped `io::Error` arms of `classify_catalog` compile but no test produces a real one. (3) A failure at `RecordHash`, `Projection` or `MembershipWrite` leaves an index row on a `failed` entry; the contract is silent. (4) A failed best-effort staging removal leaves a staging file on a terminal entry, and recovery leaves it. (5) A source that changes after the copy leaves its destination on `failed(source_changed)`, because section 2 removes only on `verify_mismatch`. (6) A shoot with `ShootOpened` and no intent is never retired. (7) Identity holds no inode, so a same-length same-mtime replacement before the first copy is not detected. (8) Full disk is injected, not a real full volume. The recheck, mismatch, discard and cancel kinds have crash cases but no named I/O-fault test. (9) macOS only; Linux and Windows wait for phase close. Duplicate detection stays deferred.
**Checkpoint table.** One row per kind, with line numbers in `crates/fotella-app/src/import.rs`; "Done" means all `erased` if requested, else all `cataloged`, and "F1(x)" means entry 1 `failed(x)`, the others `cataloged`, erase blocked.

| Checkpoint | Line | Fronts | Covering test | Section 3 row, post state |
|---|---|---|---|---|
| ShootOpenAppend | 874 | begin_shoot | `crash_at_shoot_open_append` | no shoot file, nothing imported |
| SourceStatForIntent | 882 | stat for intent | `crash_at_source_stat_for_intent` | unsealed, entry 0 cataloged, no erase |
| IntentAppend | 891 | add_intent | `crash_at_intent_append` | unsealed, entry 0 cataloged, no erase |
| SealAppend | 895 | seal | `crash_at_seal_append` | unsealed, 3 cataloged, no erase |
| FailedAppend | 810 | fail after disk-full copy | `crash_at_failed_append` | intent neither, Done |
| CancelStagingRemove | 930 | cancel staging removal | `crash_at_cancel_staging_remove` | staged match, Done |
| CancelAppend | 937 | cancel append | `crash_at_cancel_append` | staged neither, Done |
| StaleStagingRemove | 959 | intent recovery removal | `crash_at_stale_staging_remove` | intent staging present, Done |
| StagingRecheck | 976 | staged recovery read of staging | `crash_at_staging_recheck` | staged match, Done |
| DestinationRecheck | 984 | staged recovery read of destination | `crash_at_destination_recheck` | staged absent dest match, Done |
| MismatchStagingRemove | 998 | staged recovery removal | `crash_at_mismatch_staging_remove` | staged mismatch identical recopy, Done |
| RecoveryParentSync | 1011 | published recovery sync | `crash_at_recovery_parent_sync` | published dest present, Done |
| SourceStatBeforeCopy | 1064 | pre-copy stat | `crash_at_source_stat_before_copy` | intent neither, Done |
| SourceOpen | 1079 | File::open | `crash_at_source_open` | intent neither, Done |
| StagingCreate | 1089 | create_new | `crash_at_staging_create` | intent neither, Done |
| StagingWrite | 1103 | stream copy | `crash_at_staging_write` | intent staging present, Done |
| StagingFlush | 1121 | flush_file | `crash_at_staging_flush` | intent staging present, Done |
| StagingDiscardAfterCopyFailure | 1130 | removal after failed copy | `crash_at_staging_discard_after_copy_failure` | intent staging present, Done |
| StagingDiscardAfterChange | 1140 | removal after changed result | `crash_at_staging_discard_after_change` | intent staging present, F1(source_changed) |
| StagedAppend | 1145 | advance staged | `crash_at_staged_append` | intent staging present, Done |
| Rename | 1158 | rename_no_replace | `crash_at_rename` | staged match, Done |
| StagingDiscardAfterRenameFailure | 1161 | removal after failed rename | `crash_at_staging_discard_after_rename_failure` | staged match, F1(destination_collision) |
| DestParentSync | 1175 | sync before published | `crash_at_dest_parent_sync` | staged adopt, Done |
| DestFileKey | 1181 | file_key | `crash_at_dest_file_key` | staged adopt, Done |
| PublishedAppend | 1187 | advance published | `crash_at_published_append` | staged adopt, Done |
| VerifyRead | 1204 | uncached read | `crash_at_verify_read` | published dest present, Done |
| MismatchKeyRead | 1214 | file_key on mismatch | `crash_at_mismatch_key_read` | published re-verify, F1(verify_mismatch) |
| MismatchDestRemove | 1218 | removal by key | `crash_at_mismatch_dest_remove` | published re-verify, F1(verify_mismatch) |
| MismatchParentSync | 1222 | sync after removal | `crash_at_mismatch_parent_sync` | published dest absent, F1(io) |
| SourceRestat | 1231 | verify re-stat | `crash_at_source_restat` | published dest present, Done |
| SourceContentCheck | 1244 | hash on NeedsContentCheck | `crash_at_source_content_check` | published dest present, Done |
| VerifiedAppend | 1254 | advance verified | `crash_at_verified_append` | published dest present, Done |
| SidecarWrite | 1272 | metadata.write | `crash_at_sidecar_write` | verified, Done |
| IndexUpsert | 1350 | index.upsert | `crash_at_index_upsert` | verified, Done |
| Rehash | 1373 | hash_file destination | `crash_at_rehash` | verified, Done |
| RecordHash | 1386 | record_hash | `crash_at_record_hash` | verified, Done |
| Projection | 1287 | project_all | `crash_at_projection` | verified, Done |
| MembershipWrite | 1305 | membership step (a read check until P3-I3) | `crash_at_membership_write` | verified, Done |
| CatalogedAppend | 1319 | advance cataloged | `crash_at_cataloged_append` | verified, Done |
| EntryCataloged | 1324 | settled, fronts nothing | `crash_at_entry_cataloged` | cataloged, Done |
| SourceUnlink | 1424 | erase unlink | `crash_at_source_unlink` | cataloged source present, erased |
| SourceParentSync | 1435 | erase sync | `crash_at_source_parent_sync` | cataloged source absent, erased |
| ErasedAppend | 1443 | advance erased | `crash_at_erased_append` | cataloged source absent, erased |
| EntryErased | 1447 | settled, fronts nothing | `crash_at_entry_erased` | terminal, erased |
| ZeroRecordRetire | 1463 | retire | `crash_at_zero_record_retire` | zero records, no shoot file |
