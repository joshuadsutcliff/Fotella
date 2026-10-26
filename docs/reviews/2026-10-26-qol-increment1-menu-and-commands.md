# QoL increment one: menu and command layer (items 1 to 6)

Brief: vault `Areas/Work/Projects/Fotella/raw/2026-10-26-QoL-Increment1-Brief.md`. Spec: `docs/2026-10-26-desktop-quality-of-life-spec.md`.

## Per item
- **A1 hover switching: landed.** `Message::MenuHover(MenuId)` switches only an already-open menu-bar menu, never to or from the Settings gear; click binding kept; titles wrapped in `mouse_area(..).on_enter`. The click-away layer stays above the titles: the running proof shows it does not starve hover, so the below-the-bar arrangement was not built. A negative control (title `on_enter` removed) failed the proof, run once during the build.
- **A2 keyboard traversal: landed.** F10 (not Alt: Option is a typing modifier on macOS) opens File; Left/Right wrap titles, Up/Down wrap enabled items and skip disabled ones, Enter picks, Escape or F10 closes. Escape fix: the open menu is consulted before the photo closes, and `close()` clears the menu.
- **A3 shortcut column: landed.** One table, `crates/fotella-ui/src/gallery/commands.rs` (27 rows), drives the right-aligned column, key dispatch and A10. Printed shortcuts on disabled items stay disabled with their reasons. Mark Strip `M` now works in both screens; it was a live item whose key only worked in the library.
- **A4 Full Screen mark: landed.** Label fixed as "Display Mode: Full Screen" with the standard check mark.
- **E2 standard set: landed with gaps.** Bound: undo Cmd+Z, redo Cmd+Shift+Z (Cmd+Y kept, unprinted), focus search Cmd+F (new `SEARCH_ID`, disabled in the Edit screen), close Cmd+W (closes the open photo; disabled with a reason when none is open, as the library is the only window), quit Cmd+Q on File > Exit. Not bound: open a library (no such command exists; Add Folder is disabled by design) and Select All (disabled with reason, needs B1, item 8). Modifier text is "Cmd+" on macOS and "Ctrl+" elsewhere, spelled once in `COMMAND_KEY`.
- **A10 shortcuts window: landed.** Help > Keyboard Shortcuts is live and lists the table's bound rows by menu. Modal; closes on Escape, Close or a click, like About. Escape order: menu, shortcuts window, About, pending retouch, photo.
- **Script report defect: fixed.** The report's live-tile list in `edit_controls` omitted Crop and Straighten; it now matches `basic_fixes`, with a test.

## Hover proof
`cargo build -p fotella-app && python3 scripts/menu-hover-proof.py` (or `bash scripts/menu-hover-proof.sh`). It runs over a scratch index and cache, moves the real pointer with HID-level `CGEventPost`, and kills only its own PID. Final run, after all six items: `PROOF PASS hover: hovering the Edit title switched File to Edit`, `PROOF PASS click: clicking the open title closed it`, exit 0.

## Gates (no environment variables set)
- `cargo test --workspace --no-fail-fast`: exit 0; 633 passed, 0 failed, 5 ignored over 71 suites (baseline 619/0/5; 14 new tests).
- `cargo clippy --workspace --all-targets`: exit 0; zero lint warnings; one future-incompatibility notice for the dependency `block v0.1.6`.
- No fotella instance running before or after.

## Files touched
`crates/fotella-app/src/main.rs`, `crates/fotella-ui/src/edit.rs`, `crates/fotella-ui/src/gallery.rs`, `crates/fotella-ui/src/gallery/shell.rs`, `crates/fotella-ui/src/gallery/edit_screen.rs`, `crates/fotella-ui/src/gallery/commands.rs` (new), `scripts/menu-hover-proof.py` and `.sh` (new), `docs/TODO.md` (three lines only: Escape, click-away layer, control report). No goldens or render version touched; no commits.

## Left undone
Unverified whether winit's default macOS app menu takes Cmd+Q first and quits without Exit's save step. The A3 column, A4 mark and A10 window are proven by tests on the menu entries, not by screenshot. A click on a different title while a menu is open closes the menu (unchanged). Items 7 to 14 not started.

[claude-code 2026-10-26]
