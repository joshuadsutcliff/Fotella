# Verdict: BLOCKED
- V1 BLOCKED: the planted defect run never reached the hover assertion because macOS event access failed: `PROOF post-event access preflight=False`; exit 2, `PROOF error: the app never opened File`.
- V1 outcomes: the required defect `FAIL` and restored `PASS` are unavailable. `shell.rs` was restored byte-for-byte, SHA-256 `8f8a052a437f298781c886a74443ba206d31a5500545cb86a6492c6404cdd33b`, `cmp_exit=0`.
- V2 PASS: `gallery.rs` `Message::MenuHover` gates on an open, different, non-Settings menu; tests `hovering_with_no_menu_open_opens_nothing`, `hovering_the_open_title_keeps_it_open`, and `hovering_is_ignored_for_the_gear_menu` cover all three.
- V3 PASS: `gallery.rs` `on_key` calls `menu_key` before photo close, while `close()` clears menu state; `escape_closes_an_open_menu_before_the_photo` covers the precedence.
- V4 PASS: `edit_screen.rs` enables Crop and Straighten under the same decoded-photo prerequisite used by `edit_controls`; `the_control_report_lists_crop_and_straighten_as_the_tiles_draw_them` checks the report.
- V4 marks: `shell.rs` still renders existing toggle checks, and `full_screen_shows_a_check_mark` covers the new Full Screen mark.
- V5 PASS: New Album, Add File, Import From, Open in Editor, Rename, Save, Locate on Disk, Delete from Disk, Print, E-Mail, Cut, Copy, Paste, Select All, Invert Selection, Tags, Slideshow, Timeline, and Help Contents are disabled through `off(reason)`; no scoped live-looking no-op was found.
- V6 INCOMPLETE: the run was interrupted after the access denial, so no final exit code or aggregate exists; output had already shown `carried_metadata_bomb_stays_within_budget ... FAILED`.
- Cleanup: launched Fotella PID 84315 is gone. Full process-list access was denied, so other process enumeration is unverified.
[codex 2026-10-26]
