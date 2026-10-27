# Increment one: C5 count fix, items 13 and 14, pointer acceptance script

Commits on `6008ed1`: `0eab30f` count fix, `2eedbf2` items 13 and 14, `5889af4` pointer script, `b1efa1a` reports. Nothing pushed.

## Deliverable one: C5 count
- `library_photos` and `library_count` in `crates/fotella-ui/src/gallery.rs` are the one source: entries not in the Trash. Counts per surface: the unselected status line (`facts_line`) and the menus' empty-library check state library photos; each folder header states its library photos (`n of total` only under a search); Export Album acts on `library_photos`. Tray and export still combine held photos with the selection, as the verifier ruled intended; Delete counts the stated selection. The window title, set once by `crates/fotella-app/src/main.rs` at launch, still names the launch count: left alone as out of scope.
- Test `counts_after_a_delete_leave_out_the_trashed_photos`. On the pre-fix code it failed with `4 photos, 0 thumbnails ready, 0 failed`; passes after.
- Break: `library_count` changed to `range.count()`; the test failed with the same message; restored; passed.

## Deliverable two: E3 and F4
- E3: `SessionSettings` (window frame, full screen, folder, `Library` or `Edit` view and photo, thumbnail size) joins `Settings` in `crates/fotella-core/src/performance.rs`, read through a lenient deserializer so a damaged section defaults and leaves the rest in force. `crates/fotella-ui/src/prefs.rs` adds `load_session`, `save_session` and `place_window`; `crates/fotella-ui/src/surface.rs` lists displays through CoreGraphics. Exit and the window's close request save the session; launch restores it.
- Tests: `the_session_round_trips_through_the_settings_file`, `a_corrupt_or_hand_edited_session_reads_as_defaults`, `an_off_screen_frame_is_brought_onto_a_display`, `a_launch_restores_the_last_folder_view_and_full_screen`, `a_moved_folder_or_photo_does_not_restore_as_a_broken_view`.
- F4: `panic_log::APP` names the program for `install` in `main.rs` and for the interface's `log_path`; `panic_log::last_record` reads the hook's format without changing it. Help > Show the Error Log is disabled before any panic with `No error has been recorded; the log is written when one happens`, otherwise reveals the file through the desk and states the last record.
- Tests: `the_reader_finds_what_the_hook_wrote_at_the_shared_path` (installs the real hook under `APP`, panics, asserts `install` returned `log_path(APP)` and the reader returns the message), `the_error_log_item_reveals_the_hook_s_file_and_states_its_last_error`.
- Breaks, each failed then passed once restored: skip the photo `is_file` check (`left: (None, true, Some(2))`); drop `save_session` from Exit (saved frame stayed `x: 0.0, y: 30.0`); Error Log live with no record (`assertion failed: on.is_none()`); off-screen frame kept in place (`left: ... Some((1600.0, 100.0))`); strict session deserializer (corrupt test panicked); `last_record` taking the first record (`left: "... src/a.rs:1:2: first"`); `save_session` not writing (`left: SessionSettings { window: None, ...`); reader keeping the backtrace (core test panicked at line 191).

## Deliverable three: pointer script
- `scripts/pointer-proof.py` and `scripts/pointer-proof.sh`, plus the edit-script step `pointer` (`crates/fotella-ui/src/edit.rs`, test `the_pointer_report_step_parses`), which prints state and the window points of the first thumbnails, header, rail row and empty-state button. Fourteen checks print their own PROOF line; any FAIL exits 1, a run that cannot proceed exits 2, denied event access exits 2 with no verdict.
- Forced failure without event access: `--self-test` runs every verdict on recorded pass and fail reports. Normal: 26 `PROOF PASS`, exit 0. With `v_calibrate` edited to `return True`: `PROOF FAIL self-test calibrate fail case: verdict True (focus=none)`, exit 1. Restored; 26 PASS, exit 0; `grep -c 'return True, f"focus='` returns 0.
- Not written: the selection outline's pixels. The app exposes the selection set only; a pixel check needs a screenshot comparison.

## Deliverable four
`git log --oneline -- docs/reviews/2026-10-26-qol-increment1-items7-9-verification.md` printed `28daec1 Fix verified increment one defects in items 7 to 9`, so `b1efa1a` holds only the items 10 to 12 report. Neither file was edited.

## Gate, no environment variable set
- Baseline `cargo test --workspace --no-fail-fast` on `6008ed1`: 70 groups, 649 passed, 0 failed, 5 ignored. The `fotella-ui` doc-test group compiled against my early edits and failed; rerun on a `git archive 6008ed1` copy: 0 tests. `cargo clippy --workspace --all-targets` on that copy: clean, `block v0.1.6` notice only.
- Final, after `5889af4`: 71 groups, 658 passed, 0 failed, 5 ignored, exit 0. Clippy clean, same notice.

## Decisions
- "Last folder" is the folder selected in the left rail. The library root stays the required command-line argument; making it optional belongs to `F7` onboarding.
- "Last view" is Library or the Edit screen on its photo, plus the thumbnail size. The search is not restored, so a restored Edit photo is always a shown photo and the restored selection is that photo alone.
- Scripted and smoke runs neither read nor write the session. `--window` overrides the saved frame. A fresh window never moved saves no position and opens centred again.
- No dependency added: CoreGraphics is linked by hand.

## Not verified
- Real-window behaviour: restored position, full screen at launch, the close-request save, display placement on a multi-display setup, and the Finder reveal from Show the Error Log.
- Every pointer check against the app, including whether the reported target points match the drawn layout; the `calibrate` check fails first if they do not.
- `scripts/__pycache__/` remains untracked from one `py_compile` run; deleting it needed approval I did not have.

[claude-opus-builder 2026-10-26]
