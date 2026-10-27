# QoL increment one: items 7 to 9 (A9, B1, B4)

Spec: `docs/2026-10-26-desktop-quality-of-life-spec.md`. Builds on `docs/reviews/2026-10-26-qol-increment1-menu-and-commands.md`.

## Per item
- **A9 right-click menus: landed.** A right press on a thumbnail, on a folder's header band in the grid, or on a folder's row in the rail opens `MenuId::Context(target)`, so the existing menu list, click-away, `Pick`, Escape and Up/Down/Enter traversal serve it. Entries are `PHOTO_CONTEXT` and `FOLDER_CONTEXT` in `crates/fotella-ui/src/gallery/commands.rs`, each a table row rendered through the shared `cmd_entry`, so label, shortcut and enabled state match the menu bar. Unbuilt entries stay disabled with the table's reason. Grid hit testing adds `Sections::header_at` in `crates/fotella-ui/src/grid.rs` and two `Press` variants in `crates/fotella-ui/src/photo_grid.rs`. Tests: `right_click_menus_open_for_thumbnails_folder_headers_and_rail_rows`, `header_at_finds_the_band_under_a_point_and_nothing_on_rows`.
- **B1 multi-select: landed.** Shift-click selects the shown range from the last plain click; Select All (Cmd+A, Edit menu, photo menu) is bound and live; Clear Selection empties the set. The grid outlines every selected cell; the facts strip adds "N photos selected". Flows: the tray (Export Picture to Folder, Hold) and Mark Strip take every selected photo; Edit View, Enter and double-click open the focused photo. Rotate and the library's Undo and Redo are disabled with a reason while several are selected. No out-of-scope item was needed. Tests: `shift_click_selects_a_range`, `select_all_selects_every_shown_photo`, `clear_selection_empties_the_selection`, `a_two_photo_selection_reaches_the_tray_export`.
- **B4 grid keys: landed.** Home and End select the first and last shown photo; Page Up and Page Down move by the whole rows the viewport shows (at least one), row by row through `Sections::vertical`, keeping the column and stopping at the ends. Library only. Tests: `home_end_and_page_keys_move_by_their_stated_amount`, `the_selected_photo_is_visible_after_each_page_key`.

## Deliberate breaks (each restored byte-identical, checked by `filecmp` and `git hash-object`)
- `header_at` `y < p.body` to `<=`: `header_at_finds...` failed `left: Some(0) right: None`; restored, green.
- `open_context` set no menu: `right_click_menus...` failed `left: None right: Some(Context(Thumb(2)))`; restored, green.
- `cmd_entry` dropped the reason: `right_click_menus...` failed `left: ("     Edit View", true, "") right: (..., "Select a photo first")`; restored, green.
- Shift ignored: `shift_click_selects_a_range` failed `left: [4] right: [1, 2, 3, 4]`; restored, green.
- Select All took one photo: `select_all_selects_every_shown_photo` failed `left: [1] right: [0, 1, ..., 11]`; restored, green.
- Clear kept the range: `clear_selection_empties_the_selection` failed `assertion failed: g.selected_set().is_empty() && g.selection.is_empty()`; restored, green.
- Tray took the focus only: `a_two_photo_selection_reaches_the_tray_export` failed `left: [2] right: [1, 2]`; restored, green.
- Page moved one row too far: `home_end_and_page_keys...` failed `two rows of five left: Some(15) right: Some(10)`; End one short failed `left: Some(38) right: Some(39)`; restored, green.
- Scroll not recorded: `the_selected_photo_is_visible...` failed `End: Some(39) at top 0`; restored, green.

## Gates (no environment variables set)
- `cargo test --workspace --no-fail-fast`: exit 0; 640 passed, 0 failed, 5 ignored over 71 binaries (baseline 633/0/5; 7 net new tests).
- `cargo clippy --workspace --all-targets`: exit 0; no Fotella warnings; the known future-incompatibility note for the dependency `block v0.1.6`.

## Decisions
- "Folder rows" are the grid's folder header bands; "rail rows" are the rail's folder rows. Folder menus are all disabled: no folder command has an engine. Rotate and Export are not in the photo menu because they are not table rows.
- "Visible" for Select All means the search-filtered grid, not the viewport. A search prunes hidden photos from the set.
- Shift is read from the keyboard listener's `ModifiersChanged`. A right press on a selected photo keeps the set and focuses it; on another photo it selects that one.
- The rail menu opens beside the row at the rail's right edge (iced's `mouse_area` gives no pointer position), offset by the rail's tracked scroll.
- `move_to` records the scroll it requests in `visible.top`, as `scroll_to_folder` already does. The selection survives opening a photo; commands in the Edit screen act on the open photo alone.
- Rewritten tests: `select_all_is_disabled_and_its_key_does_nothing` became `select_all_selects_every_shown_photo`; the shortcuts-window test now expects Select All listed and Invert Selection not. The Invert Selection and Batch Edit reasons were reworded to stay true. No new dependencies.

## Not verified
Pointer-level behaviour was not run (`scripts/menu-hover-proof.sh` excluded by the brief): the right-click menu's on-screen placement, the grid's content-to-window conversion, Shift arriving through `keyboard::listen` on macOS, and the multi-cell outline drawing are proven only at the message and state level.

[claude-opus-worker 2026-10-26]
