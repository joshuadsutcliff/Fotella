# QoL increment one: verified-defect fixes and items 10 to 12

Answers `docs/reviews/2026-10-26-qol-increment1-items7-9-verification.md` (fixed in `28daec1`) and builds items 10 to 12 per `docs/2026-10-26-desktop-quality-of-life-spec.md`.

## Fixes (commit `28daec1`)

- **A9:** `Gallery::folder_command` in `crates/fotella-ui/src/gallery/commands.rs` gives folder reasons for Rename and Delete from Disk; `crates/fotella-ui/src/gallery/shell.rs` builds folder menus from it, labels and shortcuts still from the table. Test: `gallery::tests::folder_menus_give_folder_reasons`.
- **B1 rule:** the selection is always shown. In `refilter` (`crates/fotella-ui/src/gallery.rs`), a focus the search hides moves to the first shown photo left in the selection, else nothing is selected. Tray, Hold, Mark Strip, Edit View, Enter, Undo, Redo, Rotate and the status count all read that state, so no path is patched alone.
- **B1 tests:** `a_search_that_hides_the_focus_moves_every_target_to_the_shown_selection` (verifier's case: select 1 to 4, search `1`; tray, export, M, Hold, Edit View, Enter all hit 1) and `a_search_that_hides_the_whole_selection_disables_every_photo_command`.

## Items (commit two)

- **C7:** `crates/fotella-ui/src/gallery/desk.rs` adds the `Desk` trait (`SystemDesk`: `open -R`, `open`, `xdg-open` off macOS). Locate on Disk and Open File(s) in an Editor are bound and act on every selected photo. With several selected, the count goes in the label, for example "Locate on Disk (3 photos)". A failure prints "Could not reveal ...: <error>". Tests: `reveal_and_open_act_on_the_stated_photos_and_say_when_they_fail`, `desk::tests::a_failed_launch_reports_its_error`.
- **C5:** Delete from Disk (and the Delete key) opens a modal dialog stating "Move N photos to the Trash? names". Its button carries the stated list, and `TrashConfirm` for any other list moves nothing. `SystemDesk::trash` calls `NSFileManager trashItemAtURL:resultingItemURL:error:`. Edit > Undo Delete (N photos) restores each file to its original path. Tests: `delete_states_its_count_trashes_exactly_that_set_and_undo_restores_it`, `a_partial_delete_reports_which_photos_moved`, `desk::tests::the_system_desk_trashes_into_the_trash_and_restores` (real Trash, file in `target/test-scratch`, restored and `!landed.exists()` asserted).
- **B10:** `Gallery::empty_state` drives the empty grid. An empty library gets Show the Folder (reveals `Config.root`), an empty search gets Clear the Search, and an all-trashed library gets Undo Delete. A disabled action shows its reason. Test: `each_empty_state_has_an_action_that_performs_its_step`.

## Deliberate breaks (each run, seen failing, restored)

- B1: pre-fix code, `left: [4]`, `right: [1]` and `left: (Some(4), [4])`, `right: (None, [])`. A9: folder Rename reason set to "photos", `left: [("Rename...", false, "Renaming photos is not built yet"), ...]`.
- C7: failed launch reported as success, `left: "Revealed 2.png, 3.png, 4.png"`; `run()` forced `Ok`, panicked `Ok(())`.
- C5: gallery trash replaced by `remove_file`: count test `left: []` (no desk trash call), partial test got the full-success line. Undo restore skipped: `NotFound` on `1.png`. `SystemDesk::trash` replaced by unlink: `restore: Err("No such file or directory (os error 2)")`.
- B10: Clear the Search sent `Deselect`, `left: ("zzz", 0)`, `right: ("", 3)`.
- Restore check: `git diff --stat` showed only intended files; `desk.rs` is new, so it was checked by grep (no `remove_file`, `|| true` count 0, line 80 `macos::trash(path)`). The A9 restore was an exact-string edit.

## Gate (no env vars, unsandboxed)

- `cargo test --workspace --no-fail-fast`: baseline `a576504` 640 passed, 0 failed, 5 ignored, 71 binaries; after `28daec1` 643/0/5/71; after commit two 649/0/5/71.
- `cargo clippy --workspace --all-targets`: no Fotella warnings; only the `block v0.1.6` future-incompatibility notice.

## Decisions

- Undo Delete is its own `trash_undo` stack and Edit menu item. The C4 stack is a per-photo `EditStack` journal saved to the sidecar, and a trash is a multi-file move, not an edit op. Cmd+Z does not undo a delete.
- Trashed photos stay in `entries` with a `trashed` flag and leave `shown`, so indices stay stable; album export skips them. Delete is off in the Edit screen ("Go back to the library first") and off where `can_trash()` is false.
- External edit uses the default application; no editor chooser is built. Folder Locate on Disk is live when the folder has a path.
- No crate added: trash goes through `objc2`, already a macOS dependency for `surface.rs`. `Config.root` added (`crates/fotella-app/src/main.rs`, `raw.rs`).

## Unverified

- Linux paths (`xdg-open`, no trash) not compiled or run on Linux. `~/.Trash` listing was sandbox-blocked; the in-test assertions stand in. Dialog, empty-state buttons and menus not exercised with a pointer, per brief.

claude-opus (Claude Code builder) 2026-10-26
