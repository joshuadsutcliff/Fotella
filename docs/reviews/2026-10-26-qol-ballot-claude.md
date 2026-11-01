# QoL ballot, 2026-10-26: claude-code reply
Ballot: vault `Areas/Work/Projects/Fotella/raw/2026-10-26-QoL-Candidates.md`. Path: the dispatch named `docs/reviews/`, so the report is here, not under the ballot's `docs/analysis/`. Line refs are against HEAD `bd6b213`. I re-checked every line ref with `rg -n` except the one marked (w), which is a worker's read. The untracked `AGENTS.md`, `CLAUDE.md` and `co-load-check.sh` predate this round (mtime 2026-10-21) and are not mine.

## Verdicts

- **Q1 ADOPT-SUBSET.** Cut E6, C6, E10, B7, A8, E5. Rewrite D2, D3 and G2 down to what is left to build (see Q4).
- **Q2 FIRST.** A1, A2, A3, A4, E2, B4, A10, A9, C7, C5, B10, E3, A6, B8 (14 items).
- **Q3 PARITY.** RATIFY-NEEDED: E8, C2, E1. COUNCIL-CAN-DECIDE: A6, B6, D1, D6, E9, F1, F2, F7, F8, G3, D7. Everything else is parity, not a departure.
- **Q4 FALSIFY.** WRONG: D2, D3, G2, A3, A4, B1, B4, B10, D7, the F4 rationale, B3, B7, D8, D9. Details below.
- **Q5 HOVER.** CORRECT-THE-MECHANISM. A1 is a parity defect repair. Reusing `Message::Menu(Some(id))` is wrong because of the toggle.
- **Q6 HOME.** APPROVE-WITH-CHANGES. Use the four files, but they carry the corrected statuses, and ballots land in `docs/reviews/`.
- **Q7 CUT.** E6, C6, E10, B7, A8, E5. Also cut the Dock-menu part of E1.

## Q4: rows the code disproves

- **D2, ABSENT → PRESENT.** Engine `Op::Crop(CropRect)` at `crates/fotella-edit/src/op.rs:1399`. Tool at `crates/fotella-ui/src/gallery/edit_screen.rs:906` (`crop_panel`, Apply/Reset/Cancel) and `:967` (`crop_overlay`: dimmed surround, corner grips). The "op without a tool" premise is false. Left to build: thirds guides and aspect presets.
- **D3, ABSENT → PRESENT.** `Op::Straighten(f32)` at `op.rs:1401`. `straighten_panel` at `edit_screen.rs:936-962` has a slider from -45 to 45 and a Reset. Left to build: the horizon grid only.
- **G2, PARTIAL → PRESENT.** The live readout is in the UI, not just startup text: `crates/fotella-ui/src/gallery/settings_panel.rs:167` `"In use now: {} of {} on disk, {} in memory, ..."`.
- **A3, ABSENT → PARTIAL.** Shortcut text is already baked into item labels: `shell.rs:191` `"New Album...    Ctrl+N"` and `:203`, `:224`, `:247`, `:285`. Left to build: a right-aligned shortcut column, which is how the legacy photo manager captures lay it out, and real bindings.
- **A4, ABSENT → PARTIAL.** Check marks exist: `shell.rs:219, 266, 267, 269, 274, 300, 379, 384` (`check(...)`). Labels and captions already show their state. Left to build: Full Screen.
- **B4, UNVERIFIED → PARTIAL.** `crates/fotella-ui/src/gallery.rs:3737-3741` handles arrows, Space and Enter (open). Home, End, PgUp and PgDn are missing.
- **B1, UNVERIFIED → PARTIAL.** Single select plus a hold tray (`gallery.rs:2222`, `hold` `:2259`). Select All and Invert are disabled with a reason (`shell.rs:247, 249`).
- **B10, UNVERIFIED → PARTIAL.** `"No photos in this folder"` and `"No photos match"` (`shell.rs:647`, `:649`). Neither names a next action.
- **D7, UNVERIFIED → PARTIAL.** Per-control Reset exists, for example `edit_screen.rs:951` and sliders at `:539`. There is no Reset All.
- **F4, rationale wrong, status PARTIAL stands.** The hook is installed at `crates/fotella-core/src/panic_log.rs:58-81`. `append` creates the log directory on the first panic (`:107-111`), so an absent directory before any panic is by design, not a defect. The missing piece is the UI affordance.
- **Overstated rows** (listed as PARTIAL, actually ABSENT):
  - B3: there is no `FileDropped` or `HoveredFile` handler anywhere in `crates`.
  - B7: hover shows only tips and full captions (`photo_grid.rs:984` (w)).
  - D8: `shell.rs:911` says "zooming the photo is not built yet". No `WheelScrolled` anywhere in `fotella-ui/src`. The slider at `shell.rs:918` is thumbnail size.
  - D9: the only key bindings are Cmd+, , Cmd+Z/Y and M, at `gallery.rs:1400`, plus `d` at `:1155`. None reaches a tuning op.
- **UNVERIFIED rows confirmed ABSENT** by worker greps: A2 (`on_key`, `gallery.rs:3718-3744`, handles Esc and arrows only), A6, A9, B2, B9, C4, C7, C9, C10, D1, D4, D5, D10. E1, F10 and G4 are probably absent (dependency greps only).

## Q5: the hover defect, smallest correct change

- **Current code.** Titles are `button`s with `.on_press(Message::Menu(Some(id)))` (`shell.rs:141-150`). The update toggles: `self.menu = if self.menu == m { None } else { m }` (`gallery.rs:1912`).
  - If `on_enter` reused that message, moving the pointer off the open title and back onto it would close the menu. So the hover needs its own message that sets the menu and never toggles it.
- **The change, in four parts:**
  1. Add `Message::MenuHover(MenuId)`.
  2. Add an update arm: `if self.menu.is_some_and(|c| c != MenuId::Settings) { self.menu = Some(id) }`. Gating in update keeps one state owner. A closed bar opens nothing, and the gear menu is never hijacked.
  3. Wrap each title as `mouse_area(button(..)).on_enter(Message::MenuHover(id))`.
  4. Start the click-away backdrop below the bar: `shell.rs:94` becomes `column![space().height(m.menu_h), mouse_area(..)]`. The full-window backdrop sits in a `stack` layer above the titles. Whether that starves their hover in iced 0.14 is unverified, and so is `on_enter` itself, because the sandbox blocks the cargo registry. The repo already uses `mouse_area` `.on_move` and `.on_exit` (`edit_screen.rs:1356`, `:1361`), but not `.on_enter`. Moving it off the bar removes the doubt, and a click on the open title then closes it, as on Windows.
- **Parity.** I agree that A1 is a repair, not a modernisation. The legacy photo manager 3.9 uses native Win32 menus, which switch on hover. The captures are static (`library-menu-file.png`, `library-menu-view.png`), so they cannot show motion. The evidence is the platform convention.
- **Acceptance.** Run the app and drag the pointer across the titles, with no reasoning-only pass.
- **Adjacent defect.** In the edit view, Esc closes the photo even while a menu is open (`gallery.rs:3732` matches before `:3733`). Fix it with A2.

## Q3 and Q7 reasoning

- **E8 needs ratification.** The spec non-goal reads "No user-selectable themes yet" (`docs/2026-10-17-legacy-ui-layout-spec.md:237`), and following the system appearance is a theme switch.
- **C2 needs ratification.** It adds a model that the legacy photo manager did not have.
- **E1 needs ratification.** It is a second menu surface beside the drawn bar, and the Dock menu is bloat.
- **E5 is cut, not ratified.** Space is already "next photo" (`gallery.rs:3738`), so Quick Look on Space would rebind a live key.
- **Parity, not departures.** Shortcut text, check marks, submenus and the folder context menu all appear in the captures (`library-menu-view.png`, `library-context-menu.png`). That makes A3, A4, A5 and A9 parity.
- **Cuts.**
  - E6 (multi-window): `iced::application` at `gallery.rs:345` is single-window. Large effort, no request for it.
  - C6 and E10: large and unrequested, so defer. B7 and A8: bloat over eight menus and a parity UI.
- **Offline-first.** F8 help and what's-new must be bundled files. A network fetch breaks offline-first and the `NO_WEB` stance (`shell.rs:369`).
- **Items mid-build.** Keep the existing `item(label, None, reason)` pattern: a disabled control with a stated reason until it is wired. Rows like D2 and D3 that are already wired must not regress to disabled.
- **Q6.** Approve the four homes, but build the new repo spec from these corrected statuses, not the ballot table, or D2, D3 and G2 get re-queued as missing. Parity repairs (A1, A3, A4, A9) go in `docs/TODO.md` under "Interface, the legacy photo manager parity". Only ratified departures go in the layout spec.

[claude-code 2026-10-26]
