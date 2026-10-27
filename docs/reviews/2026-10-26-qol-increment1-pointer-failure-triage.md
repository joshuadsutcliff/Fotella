# QoL increment one: pointer-proof failure triage

Run under triage: `scripts/pointer-proof.py` at `b1efa1a`, 8 passes and 5 failures. Builds on `docs/reviews/2026-10-26-qol-increment1-count-fix-items13-14-pointer-script.md`.

## Root cause shared by four failures
The first `pointer` report runs in the `Back` step's `script_idle` chain, before the rebuilt grid has drawn and sent `Message::Visible`, so `visible.width` is 0. `print_pointer` laid the `thumbs=` points out at that width (`gallery.rs` b1efa1a:1222-1229), and `GridSpec::columns(0.0)` is 1 (`grid.rs:22-25`). The report placed all four thumbnails in one column (x=289.4 each, y stepping by the 168 row height) while the window drew 4 columns. Thumb 3 sat at y=743 in a 700-point window.

## Per failure
- **thumb-menu: app defect in the report, not in `ContextTarget`.** The press at (289.4, 407) is row 1, column 0 of the drawn 4-column grid, position 4, so `target=thumb:4` was what the user pressed. Both use grid positions (`pos_of`, `gallery.rs` print_pointer). The `thumbs=` list was wrong; the script's `thumb:1` expectation was right. Fix: new `Gallery::grid_width`, the reported width or before the first report the body's layout (window less `content_x` and a gutter), used by the report.
- **shift-range: unproven by this run, no modifier defect shown.** The Shift click went to thumb 3 at window y=743, below the 700-point window, so it pressed whatever lay under the window: selection stayed `0`. The modifier path was never exercised. App Shift handling unchanged (`Press::Select` reads `self.modifiers`, set from `ModifiersChanged`; `shift_click_selects_a_range` green). Script hardening: the Shift click's mouse events now carry `kCGEventFlagMaskShift`, as a hardware click with Shift held does.
- **end, page-down, page-up: script stimulus defect caused by the bad report, no handler defect.** All three run after the off-window click, which took key focus from the app; Escape, posted before it, passed. `commands.rs` binds none of End, Home, PageUp, PageDown, so they reach `on_key` (`gallery.rs` `(Named::End, false) => self.jump(true)` and the page arms). No key state is rejected. `home` passed only because focus was already 0: unproven, not green.
- **empty-action: app defect in the reported point.** The "before" report is taken after `search=zzz`, so `empty=Clear_the_Search` is correct. With a search, `grid_area` puts the "Showing ..." banner above the empty state (`shell.rs:836-858`); `empty_at` centred the state in the whole area, so it was high by half the banner, `pad / 2` above the button's top edge (348.3 against a button at 350.3 to 367.9). Fix: `Gallery::empty_action_at` adds the banner height (body line plus `pad * 1.5`) when a search is set and centres x on the grid area, which starts a gutter before `content_x`.

## Script changes a re-run depends on
- `wait=2500` before the first `pointer`, so target points come from the drawn grid's reported width.
- `inside()` precondition: every thumb, header, rail and `empty_at` point must lie inside the window, else `PROOF error` and exit 2, instead of cascading failures. Self-tested on a 4-column row (pass) and the b1efa1a list (refused).
- Shift click carries the Shift flag. No verdict changed.

## Tests, break and restore (`crates/fotella-ui/src/gallery.rs`)
- `the_pointer_report_places_thumbnails_on_the_drawn_grid`: on b1efa1a logic failed `thumb 1 at (289.4,407) left: Some(4) right: Some(1)`, reproducing the live run; fixed, ok. Break `grid_width` to `visible.width >= 0.0`: same failure; restored, ok.
- `the_empty_action_point_lies_on_the_button_under_the_search_banner`: before fix failed `empty_at y 348.3 misses the button 350.30002..367.90002`; fixed, ok. Break the banner term to 0: same failure; restored, ok.
- Self-test: 28 `PROOF PASS`, exit 0. Forced `v_home` to return True: `PROOF FAIL self-test home fail case: verdict True`, exit non-zero. Forced `inside` to drop the height bound: `PROOF FAIL self-test inside fail case: verdict True`, exit non-zero. Both restored: 28 `PROOF PASS`, exit 0.

## Gates
- Baseline on the untouched tree, `cargo test --workspace --no-fail-fast`: 658 passed, 0 failed, 5 ignored, 71 `test result:` lines.
- After: 660 passed, 0 failed, 5 ignored, 71 lines (the two new tests). `cargo clippy --workspace --all-targets`: no Fotella warning; one third-party future-incompatibility note for `block v0.1.6`.

## Not confirmed
- No live pointer run; event access is denied here. The banner height is arithmetic from iced's default 1.3 line height and the widget padding, not a measured layout.
- Whether winit reads Shift off the mouse event: the toolkit source was unreadable here; the flagged click covers it either way.
- `scripts/pointer-proof.sh` is still mode 644; `chmod +x` was refused by this environment.
- `folder_scroll_y` keeps its own fallback width; unifying it with `grid_width` is outside these five failures.

[claude-opus 2026-10-27]
