# Independent verification: increment one fixes and items 10 to 12

Reviewed `28daec1` and `6008ed1` against the QoL spec and builder report. Verdicts cover code and message/state tests; on-screen behavior remains unverified.

- **A9 PASS:** Folder Rename and Delete reasons name folders; photo Rename names photos and photo Delete follows its selection and Trash availability. Folder Locate has a path-specific reason.
- **B1 PASS for selection:** Select 1 through 4, search `1`: focus, selection, tray, export, Mark Strip, Hold, Edit View and Enter target 1; the selection count derives from the pruned set. Whole-selection and whole-grid hiding, clearing, and a second search passed a temporary state test. Clearing does not restore a pruned selection.
- **B4 PASS at state level:** Home, End and page destinations passed the named test. Actual scrolling and visibility remain unverified.
- **C7 PASS at state level:** Reveal and external open receive the stated paths; failed launches produce a status. The default application determines whether it is an editor.
- **C5 PARTIAL:** The stated set goes through the Trash interface, partial failure names moved and failed files, and undo restores original paths. A real macOS Trash test passed outside the sandbox. After trashing two of four, the unselected status says `4 photos` while the grid contains two: it counts original entries, including trashed ones.
- **B10 PASS at state level:** Empty library, search and all-trashed states expose their stated actions, with a reason when unavailable.
- **Presentation rule PASS at code level for new controls:** Dialog confirmation and cancel, empty actions and new menu messages have handlers; no additional live no-op found. The stale C5 count above is an inaccurate display.
- **Scope PASS:** Diff review found no item 13 or 14, deferred E6/A8/C6/E10/B7, theme, `Cargo.toml` or `Cargo.lock` changes, and no silently disabled earlier control.

The named A9, both B1, both C7, both fake-desk C5, real-desk C5, B10 and B4 tests each passed by exact name. The real-desk test failed in the sandbox with Trash permission denied and passed outside it. The original B1 reproduction checks export status and targets, not exported file contents.

Independent plants, each run with `cargo test -p fotella-ui --lib <full test name> -- --exact`; each failed, then the restored test passed:
- A9 `folder_menus_give_folder_reasons`: folder Rename reason changed to photos; `left: ... Renaming photos ...`, `right: ... Renaming folders ...`.
- B1 `a_search_that_hides_the_focus_moves_every_target_to_the_shown_selection`: skip focus repair; `left: [4]`, `right: [1]`.
- B4 `home_end_and_page_keys_move_by_their_stated_amount`: minimum page rows 3; `left: 3`, `right: 2`.
- C7 `reveal_and_open_act_on_the_stated_photos_and_say_when_they_fail`: mask failure; `left: "Revealed 2.png, 3.png, 4.png"`, `right: "Could not reveal 2.png, 3.png, 4.png: refused 3.png"`.
- C5 `gallery::desk::tests::the_system_desk_trashes_into_the_trash_and_restores`: replace Trash with unlink; `restore: Err("No such file or directory (os error 2)")`. This test did not pass permanent deletion. The restored real test passed outside the sandbox.
- B10 `each_empty_state_has_an_action_that_performs_its_step`: Clear Search sends Deselect; `left: ("zzz", 0)`, `right: ("", 3)`.

SHA-256 before and after every plant matched; status after each matched the original three untracked bootstrap files. `gallery.rs`: `7ddcc255eb7d496ee8a0513657e65cd276b3b126abd6f8f52d3db2a09205536b`; `commands.rs`: `2be2f1ccd40456690cafe6b1672f4168aba177d8b799bc4f04bf9685e433d55e`; `desk.rs`: `aeecd6c6cc0b3b5ee686c868cc8c06502dda9adf8ec0612c0ba03d45377d3a01`; `shell.rs`: `8556b8cdbd038b26afccd5432bb0ef0382241746546a00865cd5669b740328f8`.

- `cargo test --workspace --no-fail-fast`, no environment override: a separate gate runner reported unsandboxed exit 0, **649 passed, 0 failed, 5 ignored across 71 result groups**. My own run was interrupted with 202 passed, 0 failed, 4 ignored in 22 completed groups: my worker boundary excludes the system temporary directory and bans recursive deletes, which the 100-megapixel test uses. The separate runner had authorization for test-owned fixtures.
- `cargo clippy --workspace --all-targets`, no environment override: exit 0, no Fotella warnings; `block v0.1.6` future-incompatibility notice.
- Builder report correction: tray and export combine held photos with the selection. A temporary test held 1, selected 4 and searched `4`: selection `[4]`, tray `[1, 4]`. This preserves Hold and does not contradict the selection rule, but the report's statement that those paths read only the shown selection is too broad. Its sign-off lacks the bracketed agent tag.
- Trash listing was denied inside and outside the sandbox. The successful real test restored its file and asserted the Trash path no longer exists; independent directory-wide residue inspection remains unverified. Linux behavior, actual Finder/editor launches, dialog rendering, pointer actions, scrolling and visibility were not exercised. Tests use recursive cleanup of their own scratch fixtures.
- Final HEAD `6008ed1`; final status has the three baseline untracked bootstrap files and this uncommitted report. No commit, branch, stash or push.

[codex 2026-10-26]
