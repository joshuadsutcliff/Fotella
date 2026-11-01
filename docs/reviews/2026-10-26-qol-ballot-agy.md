# Fotella Desktop Quality-of-Life Ballot: Antigravity

- **Q1 ADOPT:** `ADOPT-SUBSET`
- **Q2 FIRST:** `A1, B4, B1, B2, A9, C5, C7, C1, C8, D5, D4, E3`
- **Q3 PARITY:** `COUNCIL-CAN-DECIDE` (all except `E8`); `RATIFY-NEEDED` (`E8`)
- **Q4 FALSIFY:** `FALSIFIED` (`A3, A4, B3, B7, B8, D2, D3, D8, D9, E4, F2, F3, F4, F9, G1, G2` disproved; all `UNVERIFIED` rows settled)
- **Q5 HOVER:** `CORRECT-WITH-FIX`
- **Q6 HOME:** `APPROVE-WITH-RECONCILIATION`
- **Q7 CUT:** `CUT A7, D10, F5, G1, G2, E6, E10`

## Q1 ADOPT & Q7 CUT: Verdict `ADOPT-SUBSET` / `CUT A7, D10, F5, G1, G2, E6, E10`
Adopt the catalogue minus items already built (`A7` disabled-reason tooltips at `crates/fotella-ui/src/gallery/shell.rs:14-15, 1143-1167`, `D10` saved indicator at `crates/fotella-ui/src/gallery.rs:2515`, `F5` edit durability at `crates/fotella-app/src/edits.rs:163-204`, `G1/G2` live memory and CPU/GPU readouts at `crates/fotella-ui/src/gallery/settings_panel.rs:164-199, 249-257`) and two scope cuts: `E6` (multi-window conflicts with single-window `MemoryGovernor` state in `crates/fotella-ui/src/gallery.rs:968, 1215`) and `E10` (premature localisation scaffolding before strings settle). Add one missing defect under `D2/D3`: `crates/fotella-ui/src/gallery/edit_screen.rs:120-128` (`edit_controls`) omits `"Crop"` and `"Straighten"` from its `matches!` arm even though `basic_fixes` (`edit_screen.rs:609-621`) wires both live.

## Q2 FIRST: Verdict `A1, B4, B1, B2, A9, C5, C7, C1, C8, D5, D4, E3`
1. `A1` menu hover-to-switch (`crates/fotella-ui/src/gallery/shell.rs:138-160`); 2. `B4` finish grid keys (`Home`, `End`, `PageUp`, `PageDown` in `crates/fotella-ui/src/gallery.rs:3737-3742`); 3. `B1` multi-select (`Shift+click`, `Cmd/Ctrl+click`, `Cmd+A` replacing `selected: Option<usize>` at `gallery.rs:789`); 4. `B2` rubber-band drag selection (`crates/fotella-ui/src/photo_grid.rs:839-890`); 5. `A9` right-click context menus (`photo_grid.rs:870`, `shell.rs`); 6. `C5` safe OS Trash delete (`shell.rs:202, 238`); 7. `C7` reveal in Finder/Explorer and external editor (`shell.rs:198, 224, 312`); 8. `C1` star ratings (`fotella-catalog`, `shell.rs:480`); 9. `C8` right-hand EXIF/histogram panel (`shell.rs:297`); 10. `D5` copy/paste adjustments (`shell.rs:241-242`); 11. `D4` before/after (`A|B`) comparison (`crates/fotella-ui/src/gallery/edit_screen.rs:219-220`); 12. `E3` persist window geometry, last folder, and scroll offset (`crates/fotella-ui/src/prefs.rs:18-37`).

## Q3 PARITY: Verdict `COUNCIL-CAN-DECIDE` (all except `E8`); `RATIFY-NEEDED` (`E8`)
- **the legacy photo manager 3.9 parity (`COUNCIL-CAN-DECIDE`):** `A1-A6, A9, A10, B1-B6, B8-B10, C1, C3-C10, D2-D8, E1-E4, F1-F4, F6-F10, G3, G4`.
- **Departures under ratified doctrine (`COUNCIL-CAN-DECIDE`):** `A8` (command palette), `B7` (hover preview), `C2` (pick/reject and colour labels), `D1` (clickable undo history list), `D9` (single-key tuning shortcuts), `E5` (Quick Look on `Space`, departing from `gallery.rs:3738` where `Space` steps to the next photo), `E7` (touchpad gestures), `E9` (accessibility).
- **Requires Josh's ratification (`RATIFY-NEEDED`):** `E8` (dark/high-contrast appearance; `docs/2026-10-17-legacy-ui-layout-spec.md:75, 237` pins light neutrals and defers dark mode).
- **Presentation rule:** Keep the honesty rule (`shell.rs:14-15`). Partially built controls stay visible and disabled with a specific reason tooltip until their engine and state are complete.

## Q4 FALSIFY: Verdict `FALSIFIED`
- **`A3` (`ABSENT` -> `PARTIAL`):** `crates/fotella-ui/src/gallery/shell.rs:191-263, 274-286, 364, 389` already renders shortcut text on menu labels; right-aligned column layout and platform `Cmd`/`Ctrl` normalisation are absent.
- **`A4` (`ABSENT` -> `PRESENT`):** `shell.rs:1170-1176` (`fn check`) renders `✓` on `Keep Metadata` (`:219`), `Library/Small/Normal/Edit View` (`:266-274`), `Thumbnail Caption` (`:300`), `Show Button Labels` (`:379`), and `Show File Names` (`:384`), while `Full Screen` toggles its label (`:294`).
- **`B3` (`PARTIAL` -> `ABSENT`):** `crates/fotella-ui/src/gallery.rs:4162-4187` handles zero `FileHovered`/`FileDropped` window events.
- **`B4` (`UNVERIFIED` -> `PARTIAL`):** `gallery.rs:3737-3742` wires `ArrowLeft`, `ArrowRight`, `Space`, `ArrowUp`, `ArrowDown`, and `Enter` with `scroll_to_reveal` (`:3786`); only `Home`, `End`, `PageUp`, and `PageDown` are absent.
- **`B7` (`PARTIAL` -> `ABSENT`):** `crates/fotella-ui/src/photo_grid.rs:232-252, 645-890` only draws disabled-header tooltips on hover; thumbnail hover preview is absent.
- **`B8` (`ABSENT` -> `PARTIAL`):** Hermes' claim that the grid does not show edits is false: `crates/fotella-ui/src/loader.rs:252-272` (`render_edits`) applies `EditStack` to every grid thumbnail, and `gallery.rs:3820-3823, 3945-3947` calls `drop_thumb` on save. Only a corner badge and missing-sidecar warning are absent.
- **`B10` (`UNVERIFIED` -> `PARTIAL`):** `shell.rs:620-654` renders `"No photos in this folder"` / `"No photos match"` and a `"Show all"` reset button (`Message::ShowAll`).
- **`C4` (`UNVERIFIED` -> `PARTIAL`):** `gallery.rs:3005-3033` (`library_history`) runs Undo/Redo from Library (`Cmd+Z`/`Cmd+Shift+Z` at `:1406-1409`, `Edit` menu at `shell.rs:234-235`) and writes `"Undid <op> on <photo>"` to the status bar.
- **`D2` (`ABSENT` -> `PARTIAL`):** Interactive Crop is built and live at `crates/fotella-ui/src/gallery/edit_screen.rs:610, 906-933, 967-1014, 1353-1362` and `gallery.rs:2638-2685`. Only rule-of-thirds guides and aspect-ratio presets are absent.
- **`D3` (`ABSENT` -> `PARTIAL`):** Straighten panel (`-45°` to `+45°` slider and Reset) is built and live at `edit_screen.rs:611, 936-963` and `gallery.rs:1742-1761`. Only a live horizon grid overlay on the stage is absent.
- **`D7` (`UNVERIFIED` -> `PARTIAL`):** `edit_screen.rs:539-554, 769, 862, 922, 950, 1057, 1156` provide per-control `Reset` buttons disabled at `AT_NEUTRAL` with numeric readouts; only a single Reset All button is absent.
- **`D8` (`PARTIAL` -> `ABSENT`):** Edit zoom (`1:1` button and slider in `shell.rs:895-912`) is hardcoded disabled (`off_slider`).
- **`D9` (`PARTIAL` -> `ABSENT`):** `gallery.rs:1399-1418, 3718-3744` binds zero tuning operations to keys.
- **`D10` (`UNVERIFIED` -> `PRESENT`):** `gallery.rs:2515` sets `lb.status = format!("Saved {label}")` on every edit, rendered in `edit_screen.rs:293` and `shell.rs:742`.
- **`E4` (`PARTIAL`, claim falsified):** `gallery.rs:1923-1931` calls `iced::window::set_mode(id, window::Mode::Fullscreen)`, which uses the native OS fullscreen state; only distraction-free chrome hiding is absent.
- **`F2` (`PARTIAL` -> `ABSENT`):** `crates/fotella-app/src/main.rs:333`, `gallery.rs:3149-3169`, and `loader.rs:151-244` have no cancel token, cancel button, or throughput/ETA.
- **`F3` & `F6` (`PARTIAL`, claim refined):** `main.rs:182` runs `scan_and_index` synchronously before `gallery::run` opens the window (`:267`); post-launch work runs on background threads and reports live progress in `shell.rs:693-698`.
- **`F4` (`UNVERIFIED` -> `PARTIAL`):** Hermes' claim that the panic log fails for a missing directory is false: `crates/fotella-core/src/panic_log.rs:108-115` calls `std::fs::create_dir_all(dir)?` before writing. Only a UI reveal button is absent.
- **`F9` (`PARTIAL`, split claim falsified):** `crates/fotella-core/src/performance.rs:109-195` (`Settings`), `crates/fotella-ui/src/prefs.rs:64-95`, and `crates/fotella-ui/src/gallery/settings_panel.rs:28-326` already unify presentation and performance settings in one `settings.json` and one panel with per-item `"Default"` buttons (`:81-84`).
- **`G1` & `G2` (`PARTIAL` -> `PRESENT`):** `settings_panel.rs:164-199, 249-257` and `gallery.rs:1227-1262` render live memory budgets, cache leases, and per-node CPU/GPU execution records inside the Settings UI panel.
- **Remaining `UNVERIFIED` rows confirmed `ABSENT`:** `A2` (`gallery.rs:1399`), `A6` (`main.rs:128`), `A9` (`photo_grid.rs:870`), `B1` (`gallery.rs:789`), `B2` (`photo_grid.rs:870`), `B9` (`shell.rs:201`), `C7` (`shell.rs:198, 224`), `C9` (`edit_screen.rs:219`), `C10` (`shell.rs:310`), `D1` (`edit_screen.rs:282`), `D4` (`edit_screen.rs:219`), `D5` (`shell.rs:241`), `E1` (`gallery.rs:345`), `F10` (`crates/fotella-catalog/src/scan.rs:1-261`), `G4` (`main.rs:182`).

## Q5 HOVER: Verdict `CORRECT-WITH-FIX`
`A1` is the legacy photo manager 3.9 parity (`the reverse-engineering dossier in the vault (library-menu screenshots)`). However, `Message::Menu(Some(id))` in `crates/fotella-ui/src/gallery.rs:1911-1914` toggles `self.menu` to `None` when `self.menu == Some(id)`, and `self.menu` also stores `MenuId::Settings` (`shell.rs:433`). Wrapping each button in `crates/fotella-ui/src/gallery/shell.rs:140-152` with `mouse_area` must gate `.on_enter_maybe` on `self.menu.is_some_and(|open| open != id && open != MenuId::Settings).then_some(Message::Menu(Some(id)))` so re-entering the active menu title does not toggle it shut and an open toolbar gear menu does not trigger top-bar hover switching.

## Q6 HOME: Verdict `APPROVE-WITH-RECONCILIATION`
Approve Hermes' four destinations (`docs/2026-10-26-desktop-quality-of-life-spec.md`, `docs/2026-10-17-legacy-ui-layout-spec.md`, `docs/TODO.md`, and the vault decision record), provided `docs/2026-10-17-legacy-ui-layout-spec.md:229-231` and `docs/TODO.md:31-36` are updated in the same pass to mark `Crop`, `Straighten`, `Tuning`, and the five Round 12 effects (`Sepia`, `B&W`, `Warmify`, `Film Grain`, `Tint`) as shipped (`edit_screen.rs:59-63, 609-621`).

Signed: [antigravity 2026-10-26]
