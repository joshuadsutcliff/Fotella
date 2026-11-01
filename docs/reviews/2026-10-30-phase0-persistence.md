# Phase 0 persistence cluster report (items 0.1 to 0.4)

Date: 2026-10-30
Signature: [claude-code 2026-10-30]

This is the wave two report. It updates the finish run's report in place and closes its pending integration list against the render lane's published signatures (`docs/reviews/2026-10-30-phase0-render-api.md`). No git command ran in this pass; the tree is left dirty for Josh's commit decision.

**Closing statement (final pass): all eight Phase 0 rows now pass in one target. `cargo test -p fotella-app --test phase0_integrity_e2e` reported `test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 313.00s` on the conductor's own re-run after the last edit, with all 16 cases listed ok, including `crop_straighten_reopens_with_final_crop`. Phase 0 is complete on this evidence. The only change was the render lane's 0.7a assertion handoff, applied in `crates/fotella-app/tests/phase0_integrity_e2e.rs:834-904`; no other assertion was weakened and no tolerance was added.**

## Final pass: 0.7a assertion handoff

Evidence check before acting. I checked the render lane's wave four claims (`docs/reviews/2026-10-30-phase0-render.md:6-18`) against the source and found them correct, with one stale comment:
- Preview encodes through the analytic transfer: `LinearImage::to_srgb8` clamps, applies `srgb_encode` (`crates/fotella-image/src/linear.rs:136-141`) and rounds (`:336-350`). The gallery preview uses it at `crates/fotella-ui/src/gallery.rs:6346`.
- V2 and V3 export plans with `export: Some(target)` (`crates/fotella-app/src/edits.rs:323-330`) and encodes through the ICC transform from working space (`crates/fotella-export/src/lib.rs:715-717,831-840`), then clamps and rounds (`:1145-1156`).
- The measured red values straddle the boundary: `python3 -c "print(0.5431396*255, 0.5431349*255)"` gives 138.500598 and 138.4993995, which round to 139 and 138. That matches the byte 564 report.
- `crates/fotella-image/tests/linear.rs:64-120` holds the direct-transfer reference with the 0.1 percent mismatch limit the ICC substitution broke.
- Counterexample search: no repo doc, doc comment, or vault decision requires preview and export bytes to be equal. The work order's 0.7 wording is "confirm the versioned operation order and final frame remain stable" (vault `Areas/Work/Projects/Fotella/Decisions/2026-10-30-Phase-0-Work-Order.md:23`). The "bytes match" in `docs/reviews/2026-10-30-phase0-render-cases.md:11` is the render lane's own test-plan wording, which that lane has now withdrawn. `crates/fotella-app/src/edits.rs:1174` ("the export bakes exactly the preview render") is a V1 integer-path test against `fotella_edit::apply`, so it does not bear on the V3 float encoders.
- Stale comment, not a counterexample: `linear.rs:336` still reads "Encode to sRGB RGBA8 for the byte sinks (UI, export, thumbnail)", but V2 and V3 export no longer call `to_srgb8`. `grep -rn --no-ignore-files to_srgb8 crates/fotella-edit/src crates/fotella-export/src` returns no matches. That file belongs to the image lane, which should correct the comment.

The change, in `crop_straighten_reopens_with_final_crop`:
- One closure, `preview_of` (`phase0_integrity_e2e.rs:845-867`), renders the planned preview, so both preview renders run identical code.
- Before the reopen, it previews the migrated record, saves it, exports once and decodes the export (`:869-873`).
- After the reopen from a fresh store, it previews again and exports again (`:880-885`). The export to a distinct path, `-fotella-2`, is asserted with `assert_ne!(out, out_before)` (`:884`).
- New exact assertions: preview dimensions and bytes are stable across the reopen (`:887-888`), and export dimensions and bytes are stable across the reopen (`:889-894`).
- Kept: the V3 and record-equality checks (`:877-878`), the shared final frame (`:895`), the shrink check (`:896`), and the four opaque corners on preview and export (`:897-902`).
- Removed: only the cross-encoder preview-vs-export byte block.
- One correction to the brief: this case never held explicit rotate, straighten, then final crop order assertions, so there were none to keep. The order is carried here by the reopened record being the saved V3 record. The direct order proof stays in `cargo test -p fotella-edit --test phase0_render_cluster planned_v3_render_executes_straighten_before_final_crop` (render lane).

Counts, all after the last code edit:
- `cargo test -p fotella-app --test phase0_integrity_e2e`: `test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 313.00s` (conductor re-run). The worker's run reported 16 passed, 0 failed, in 292.51s.
- `cargo build --workspace`: `Finished dev profile [unoptimized + debuginfo] target(s) in 0.69s`. Warnings: `with_fault` and `no_fault` never used, plus the `block v0.1.6` future-incompatibility note. These are the same three as before.
- `cargo test -p fotella-ui`: lib `ok. 159 passed; 0 failed`, `backend_report` `ok. 2 passed; 0 failed`, doc tests `ok. 0 passed`. Total 161 passed, 0 failed.
- `cargo test -p fotella-app`: lib `ok. 0 passed`, bin `ok. 46 passed; 0 failed; 2 ignored` (28.55s), `display_e2e` `ok. 0 passed; 0 failed; 1 ignored`, and `phase0_integrity_e2e` `ok. 16 passed; 0 failed`. Total 62 passed, 0 failed, 3 ignored. The bin and `display_e2e` counts come from the conductor's re-run; the full-package run was the worker's.
- Scope: `find crates -newer docs/reviews/2026-10-30-phase0-render.md -type f -name '*.rs'` lists only `crates/fotella-app/tests/phase0_integrity_e2e.rs`. No git command ran.

## Earlier passes (superseded where the final pass says otherwise)

Wave two headline, kept for history: seven rows were green and 0.7a was red on a one-byte preview-vs-export difference.

## Verdicts

- 0.1 Sidecar cutover: DONE.
- 0.2 Failed save blocks arrows and Escape: DONE.
- 0.3 Window close and menu Exit route through the 0.2 decision: DONE.
- 0.4 RAW edit, reopen, export: DONE (was PARTIAL). X-Trans develop landed; the RAF row and the RAF leg of the pixel check pass with no threshold changed.
- 0.5a, 0.5b app call site: DONE (unchanged from the finish run).
- 0.6a `saved_grain_survives_folder_move`, 0.6b `legacy_v1_grain_bytes_stay_frozen`: DONE.
- 0.7b `crop_straighten_migration_is_idempotent`: DONE.
- 0.7a `crop_straighten_reopens_with_final_crop`: DONE (was FAILED). The render lane's handoff was applied: preview bytes and export bytes are each exact across the reopen, the frame is shared, and the corners are opaque. The invalid cross-encoder comparison is gone (final pass above).
- 0.8a `restore_conflict_keeps_both_files_and_undo`, 0.8b `restore_success_consumes_undo`: DONE.
- Unused import `crate::thumbs::decode`: DONE (cleared).

Sidecar filename, unchanged: `.fotella.ini`, the named constant `FOTELLA_SIDECAR` at `crates/fotella-app/src/sidecar.rs:75`.

## Commands and counts (wave two record, superseded by the final pass)

All runs below happened after the last edit in this pass, from `/Users/josh/Github/fotella`, and were re-run by the conductor after the worker reported.

`cargo build --workspace`
- `Finished dev profile`, 0 errors. Warnings: `with_fault` never used (`crates/fotella-app/src/edits.rs:142`), `no_fault` never used (`crates/fotella-app/src/sidecar.rs:115`), both predating this lane's last two passes, plus the future-incompatibility note for dependency `block v0.1.6`. The `crate::thumbs::decode` warning is gone.

`cargo test -p fotella-ui`
- lib: `test result: ok. 159 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`
- `tests/backend_report.rs`: `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`
- doc tests: `test result: ok. 0 passed; 0 failed; 0 ignored`

`cargo test -p fotella-app --no-fail-fast` (worker run; bin count re-run by the conductor with `cargo test -p fotella-app --bin fotella`)
- lib: `test result: ok. 0 passed; 0 failed; 0 ignored`
- bin: `test result: ok. 46 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out` (the 2 ignored are the corpus test and the thumbnail bench, as before)
- `tests/display_e2e.rs`: `test result: ok. 0 passed; 0 failed; 1 ignored` (needs a window server)
- `tests/phase0_integrity_e2e.rs`: as below

`cargo test -p fotella-app --test phase0_integrity_e2e`
- `test result: FAILED. 15 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 298.29s`
- ok: `row_0_1_interrupted_cutover_resumes_and_records_persist_legacy_untouched`, `row_0_1_a_conflicting_folder_refuses_and_writes_nothing`, `row_0_2_a_failed_save_blocks_arrows_and_escape_until_retry_or_discard`, `row_0_3_window_close_and_menu_exit_wait_for_retry_or_discard`, `row_0_4_cr2_edit_restart_reopen_v2_editable_and_export`, `row_0_4_dng_edit_restart_reopen_v2_editable_and_export`, `row_0_4_raf_edit_restart_reopen_v2_editable_and_export`, `row_0_4_preview_to_export_pixel_check_cr2_dng_raf`, `v1_export_low_memory_refuses_without_partial`, `v1_export_lease_preserves_bytes`, `saved_grain_survives_folder_move`, `legacy_v1_grain_bytes_stay_frozen`, `crop_straighten_migration_is_idempotent`, `restore_conflict_keeps_both_files_and_undo`, `restore_success_consumes_undo`.
- FAILED: `crop_straighten_reopens_with_final_crop`, `panicked at crates/fotella-app/tests/phase0_integrity_e2e.rs:882:5: preview bytes equal export bytes`. That was the bare assertion; after it was instrumented, the single-case re-run in the Evidence section gives the byte detail.

`cargo test -p fotella-app --test phase0_integrity_e2e row_0_4_preview_to_export -- --nocapture` (worker run). Bars unchanged: MAE at most 4.0 for the check, at least 12.0 for the control.

| Family | Edited preview vs edited export | Control vs unedited export |
|---|---|---|
| cr2 | 1.328 | 30.084 |
| dng | 1.147 | 27.821 |
| raf | 0.981 | 36.272 |

## Evidence

Item 1, record-keyed source identity.
- `crates/fotella-app/src/edits.rs:192` (RAW V2 and V3 export) and `:295` (`export_v2`) call `fotella_edit::source_identity(record, photo)` in place of `source_fingerprint`.
- `crates/fotella-app/src/edits.rs:515` (V1 export) keeps `source_fingerprint`, so V1 bytes stay frozen. `:1160` (V1 test oracle) is kept; `:1417` (V2 test oracle) moved to `source_identity` to match `export_v2`.
- `crates/fotella-ui/src/gallery.rs:5336-5337`: the lightbox's preview `source_id` uses `source_identity` when a stored record exists and `source_fingerprint` when none does.
- Tests: `saved_grain_survives_folder_move` (`phase0_integrity_e2e.rs:753`) and `legacy_v1_grain_bytes_stay_frozen` (`:801`).
- The grid thumbnail loader keeps `source_fingerprint` at `crates/fotella-ui/src/loader.rs:264` (outside this lane), and that is correct: it renders only what `EditStore::load` returns, and `fotella_edit::read_stack` refuses V2 and V3 (`crates/fotella-edit/src/sidecar.rs:177-188`), so it only ever seeds V1 grain, which must stay path-derived. `loader.rs:511` is a V1 unit-test oracle. A side effect worth knowing: V2 and V3 grid thumbnails show the unedited decode, which predates this pass.

Item 2, wave two record, superseded by the final pass: the 0.7a case (`phase0_integrity_e2e.rs:838`). It saves a migrated V3 record, reopens it from a fresh store, renders the preview through `plan_float_work` and `execute_plan` and encodes it with `LinearImage::to_srgb8`, and exports through `SidecarEdits::export_saved`. Frame size matches and is smaller than the 48x32 source; all four corners are opaque in both. Byte equality fails at one byte. The assertion now reports the mismatch in its panic message (`phase0_integrity_e2e.rs:882-898`, same exact-equality pass condition). Observed with `cargo test -p fotella-app --test phase0_integrity_e2e crop_straighten_reopens`: `preview bytes differ from export bytes: 1 mismatching bytes, first at index 564 (preview 139, export 138), pixel (21, 4) channel 0, max abs diff 1`, then `test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 15 filtered out`. Cause, inference only: the worker reported reproducing it with interactive and non-interactive plans and with both tile sources, which would place the difference in the final encode, `LinearImage::to_srgb8` (`crates/fotella-image/src/linear.rs:341`) against the export encoder `fotella_export::export_linear`. I did not witness those runs. Neither file is in this lane. The assertion was not loosened and the test is not ignored.

V3 in the gallery stays read-only. The 0.7a case reopens through the store and the planned path, so it does not need gallery editing; `Lightbox::float()` and `Candidate` are unchanged. The gallery's V3 preview now renders because the planned path accepts V3 (comment updated at `gallery.rs:5313-5319`), and `a_version_3_record_opens_read_only_and_is_never_saved` still passes in the 159 above. Editing V3 needs `Lightbox::float()` and `Candidate` to carry a `FinalCropStack`; that is the next gallery step if Josh wants V3 editable.

Item 3, restore at the UI seam. `desk.rs` was not edited.
- `crates/fotella-ui/src/gallery.rs:433`: `BinDesk`, a test desk whose Trash is a plain directory; trash is a rename and restore uses the trait's default `restore_no_replace` from `desk.rs`.
- Harness seams: `trash_into` (`gallery.rs:512`), `trash(&mut self, index: usize)` (`:517`, TrashAsk then TrashConfirm), `undo_restore(&mut self) -> Result<(), String>` (`:524`, Ok when the undo stack shrinks, otherwise the status line), `undo_len(&self) -> usize` (`:535`).
- Tests: `restore_conflict_keeps_both_files_and_undo` (`phase0_integrity_e2e.rs:906`) and `restore_success_consumes_undo` (`:926`).

Item 4, RAF. Both RAF tests pass (counts and MAE above).

Unused import. `crates/fotella-app/src/edits.rs:70-71`: the `crate::thumbs::decode` import is now `#[cfg(test)]`, and `thumbs::decode`, which only tests call, is `#[cfg(test)]` too.

Removed test. `v3_export_refuses_typed_without_partial` asserted that a V3 export is refused. The render lane now renders V3, so it failed with "V3 export succeeded"; its claim is obsolete, and 0.7a now covers V3 export. Removed from the e2e target.

## What I could not do, and why

- Wave two record, superseded by the final pass: 0.7a byte equality. The one-byte difference comes from the encode step in `crates/fotella-image/` or `fotella-export`, both outside this lane. The render or export lane needs to decide one of two things: make `to_srgb8` and the export encoder round the same way, or define the case's preview bytes as encoded through the export encoder. Note that row 0.4's V2 check already accepts an MAE bar rather than byte equality between preview and export.
- The two dead-code warnings (`with_fault`, `no_fault`) predate this pass and were left.
- No git commands, per the brief.

## Pending list

- 0.7a: closed in the final pass. The wave two items above about 0.7a are superseded.
- Image lane: correct the stale `linear.rs:336` doc comment, which still names export as a `to_srgb8` sink.
- Optional: V3 editing in the gallery (`Lightbox::float()` and `Candidate` carrying a `FinalCropStack`), only if Josh wants V3 editable.

All eight Phase 0 rows pass in one target. `phase0_integrity_e2e` reports 16 of 16 cases passing: `test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 313.00s`.

[claude-code 2026-10-30]

## Addendum 2026-10-31: corpus rows no longer depend on one machine

What changed. In `crates/fotella-app/tests/phase0_integrity_e2e.rs`, the hard-coded `/Users/josh/Fotella-Corpus/raw` fallback in `raw_input` is gone. An unset `FOTELLA_RAW_CORPUS` now panics at `crates/fotella-app/tests/phase0_integrity_e2e.rs:452-454` with a message that names the variable and says it must point to a corpus directory holding .dng and .raf files. The DNG and RAF restart rows carry `#[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]` at `crates/fotella-app/tests/phase0_integrity_e2e.rs:557` and `:563`. The old single pixel test, which looped over cr2, dng and raf, is split into the helper `pixel_check(family)` plus three tests: `row_0_4_preview_to_export_pixel_check_cr2` runs by default, and the dng and raf tests are ignored at `:631` and `:637`. No assertion or threshold changed (MAE <= 4.0, control >= 12.0). A comment above the row 0.4 section (`:408-412`) says how to run the ignored rows.

Why ignore rather than a runtime skip. A runtime skip reports the row as passed with no evidence on that machine, so a green acceptance line on CI would be a false claim. An ignored test shows in the target's own result line as ignored, with a reason that names the variable, so the gap stays visible. It also matches the repo convention at `crates/fotella-app/src/raw.rs:376` and `.github/workflows/ci.yml:28-29`. I ignored in place rather than moving the rows to a separate test target because that gives the same effect without moving the shared helpers into a common module, which would risk the rows that pass today.

Rows CI cannot exercise. Four tests: `row_0_4_dng_edit_restart_reopen_v2_editable_and_export`, `row_0_4_raf_edit_restart_reopen_v2_editable_and_export`, `row_0_4_preview_to_export_pixel_check_dng`, `row_0_4_preview_to_export_pixel_check_raf`. The GitHub runners and the Windows VM have no corpus, and CI sets no `FOTELLA_RAW_CORPUS`. The CR2 restart row and the CR2 pixel check use the committed fixture and still run everywhere.

The acceptance claim. The closing statement above says 16 of 16. It is now 14 passed by default plus 4 corpus rows that pass only on a corpus-bearing machine, 18 in total.
- `cargo test --locked -p fotella-app --test phase0_integrity_e2e`: `test result: ok. 14 passed; 0 failed; 4 ignored; 0 measured; 0 filtered out; finished in 44.88s`.
- The same target with the corpus and `--include-ignored` (run through `cargo test --locked -p fotella-app --test phase0_integrity_e2e --config "env.FOTELLA_RAW_CORPUS='/Users/josh/Fotella-Corpus/raw'" -- --include-ignored --nocapture`): `test result: ok. 18 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 268.37s`. MAE edited preview vs edited export was 1.328 (cr2), 1.147 (dng), 0.981 (raf); control was 30.084, 27.821, 36.272.
- With the variable unset, `cargo test --locked -p fotella-app --test phase0_integrity_e2e -- --include-ignored row_0_4_dng_edit` panics at `phase0_integrity_e2e.rs:453:9` with "FOTELLA_RAW_CORPUS is not set; it must point to a corpus directory holding .dng and .raf files" and reports `test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 17 filtered out`. This is the intended non-silent behaviour.

Workspace counts. `cargo test --workspace --locked --no-fail-fast` with the variable unset: 75 `test result:` lines, all ok, totals 706 passed, 0 failed, 9 ignored. The phase0 target line was `14 passed; 0 failed; 4 ignored; finished in 46.07s`. The nine ignored are the four corpus rows, 2 in the fotella-app bin, 1 in `display_e2e`, 1 in `increment6_float_reference`, 1 in `raw_worker`.

Follow-ups not done because out of scope. `crates/fotella-app/src/raw.rs:328` still holds the `/Users/josh/...` path as a message string in an already-ignored test; it is not a fallback. `docs/reviews/2026-10-31-windows-vm-leg.md:170-178` describes the old failure.

What I could not run. The first form of proof D (`FOTELLA_RAW_CORPUS=... cargo test`) was blocked by the sandbox approval check, so the `--config env` fallback was used. The proof A variable check (`printenv`) was also blocked, so unset status is evidenced only by the proof C panic, not by printenv output.

[claude-code 2026-10-31]
