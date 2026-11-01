# Desktop quality of life spec

**Decision date: 2026-10-26.** This document records the council's accepted desktop quality-of-life set, its corrected status, and the agreed first increment. The legacy photo manager 3.9 layout and interaction reference remains [the layout spec](2026-10-17-legacy-ui-layout-spec.md). This document tracks modern additions and defects without replacing that parity authority.

## Council outcome

The roster was Claude Code, Codex, and Antigravity. Q1 was `ADOPT-SUBSET`, unanimously, with no class rejected. The five cuts are deferred: `E6` multiple windows was cut unanimously, consistent with the single-window governor; `A8` command palette, `C6` duplicate detection, `E10` localization scaffolding, and `B7` hover preview each received two votes to cut. Antigravity dissented on `B7`, retaining it, and cut only `E6` and `E10`. Q6 approved the four-document home, with the integration brief limiting this pass to its four numbered deliverables.

Hermes reported fifteen corrected candidate rows, which was wrong. The council corrected candidate statuses row by row across the integration brief's correction table. Statuses below use the corrections from the integration brief first, then the candidate table for rows the brief did not correct. `PRESENT` means shipped, `PARTIAL` means some described behavior is shipped, `ABSENT` means no implementation was found, and `UNVERIFIED` means the ballot evidence did not settle the status.

## Accepted set and corrected status

The five deferred cuts are excluded from the accepted set. Five already-built features remain recorded as shipped rather than new work: `A4`, `A7`, `D10`, `G1`, and `G2`.

| ID | Feature | Corrected status | Scope or remaining work |
|---|---|---|---|
| A1 | Switch between open top menus on hover | Parity defect | Repair to match the legacy photo manager 3.9. See the mechanism below. |
| A2 | Keyboard traversal of menus | ABSENT | Focus with Alt or F10; traverse titles and items with arrows; activate with Enter and close with Escape. |
| A3 | Shortcut column in menu items | PARTIAL | Inline shortcut text exists. Add a right-aligned column and bind the shortcuts to working commands. |
| A4 | Toggle marks | PRESENT | Toggles show a mark. Full Screen is the remaining exception. |
| A5 | Submenus | ABSENT | Nest thumbnail size, export presets, and Go To commands. |
| A6 | Recent libraries and folders | ABSENT | Reopen a recent library or folder. |
| A7 | Contextual enabled state and reason | PRESENT | Existing helpers provide it; apply the same rule to new commands. |
| A9 | Right-click context menus | ABSENT | Cover thumbnails, folders, and rail rows. |
| A10 | Keyboard shortcuts window | ABSENT | Replace the Help item's honest unbuilt state with a usable list. |
| B1 | Multi-select | PARTIAL | Single selection and hold tray exist. Add ranges, select all, and clear selection. |
| B2 | Rubber-band selection | ABSENT | Drag-select across the canvas. |
| B3 | Drag and drop | ABSENT | No file-drop or hovered-file handler exists. Support Finder import and thumbnail filing/export only when each path is wired safely. |
| B4 | Grid keyboard navigation | PARTIAL | Arrows, Space, and Enter exist. Add Home, End, Page Up, and Page Down. |
| B5 | Selected-photo visibility and scrolling | PARTIAL | Keep selection visible; assess sticky folder headers and inertial scrolling. |
| B6 | Thumbnail sizing by slider, wheel, and pinch | PARTIAL | Slider exists. Add wheel and pinch where supported. |
| B8 | Edited badge and missing-sidecar warning | PARTIAL | The grid renders edits through `render_edits`; the thumbnail is dropped when the photo is left, and `loader.rs` says rendered thumbnails are never cached. Add the badge and missing-sidecar warning. |
| B9 | Inline rename and caption editing | ABSENT | Rename files and edit captions beneath thumbnails. |
| B10 | Empty states with next actions | PARTIAL | Both empty messages exist; add an actionable next step. |
| C1 | Star ratings and keyboard entry | ABSENT | Add a star model and keyboard controls. |
| C2 | Colour labels, flags, pick and reject keys | ABSENT | Council authority; no Josh escalation was required. |
| C3 | Batch operations with preview and undo | PARTIAL | Extend beyond export to rename, move, copy, date, resize, and rotate. |
| C4 | Library undo stack and visible history | PARTIAL | Library undo and redo run with a status message. Add a history list. |
| C5 | Delete to system Trash with count and undo | ABSENT | Keep deletion recoverable and communicate scope. |
| C7 | Reveal, open externally, and edit externally | ABSENT | Bridge to the file manager and default or chosen external editor. |
| C8 | Copyable photo properties panel | ABSENT | Show EXIF, dimensions, path, and sidecar contents. |
| C9 | Compare and before/after views | ABSENT | Add split, paired, and survey views. |
| C10 | Sort and group controls | ABSENT | Add sort choices and grouping by folder or date. |
| D1 | Edit undo history with jump | ABSENT | Add history navigation to the edit stack. |
| D2 | Crop guides, aspect presets, rotate handle | PARTIAL | Interactive crop with Apply, Reset, and Cancel exists. Add guides, presets, and rotate handle. |
| D3 | Straighten horizon grid | PARTIAL | Live slider and reset exist. Add the horizon grid. |
| D4 | Before/after in edit view | ABSENT | Add held-key or split-handle comparison. |
| D5 | Copy and paste adjustments | ABSENT | Add multi-photo adjustment transfer. |
| D6 | Interactive histogram | PARTIAL | Readout exists. Add clipping warnings and channel toggles. |
| D7 | Per-control reset and Reset All | PARTIAL | Per-control resets exist and disable at neutral. Add Reset All. |
| D8 | Edit zoom gestures and pan | ABSENT | The one-to-one button and slider are hardcoded disabled. |
| D9 | Tuning keyboard shortcuts | ABSENT | No tuning operation is bound to a key. |
| D10 | Saved-to-sidecar indicator | PRESENT | Every edit sets a saved status line and the interface renders it. |
| E1 | Native application menu roles and Dock menu | UNVERIFIED | Dependency greps only; verify before treating as absent. Council authority, with a Claude Code dissent recorded below. |
| E2 | Standard desktop shortcut set | PARTIAL | Add standard open, import, search, close, quit, undo, redo, select-all, and Quick Look bindings where commands exist. |
| E3 | Window, folder, and view persistence | ABSENT | Restore geometry, full-screen state, last folder, and last view. |
| E4 | Native full screen and distraction-free mode | PARTIAL | System full screen works. Add distraction-free chrome hiding. |
| E5 | Quick Look with Space | ABSENT | Preview without entering the edit screen. Council authority, with a Claude Code dissent recorded below. |
| E7 | Touchpad gestures | ABSENT | Add two-finger photo navigation, pinch zoom, and inertial scrolling where supported. |
| E8a | Reduced motion | ABSENT | Accepted independently of system appearance. |
| E8b | High contrast | ABSENT | Accepted independently of system appearance. |
| E8c | Text scaling | ABSENT | Accepted independently of system appearance. |
| E8d | Follow system appearance | RATIFIED (2026-10-26) | Accepted work. Build after the first increment. |
| E9 | Accessibility labels, roles, focus order, and rings | ABSENT | Make the interface discoverable to screen readers and keyboard users. |
| F1 | Non-blocking completion notices and activity list | ABSENT | Include one-click undo for reversible completed work. |
| F2 | Cancellable operations with real progress | ABSENT | Add cancellation, counts, throughput, remaining time, and consistent cancellation state. |
| F3 | Keep the window responsive | PARTIAL | The initial library scan runs synchronously before the window opens. Post-launch work is threaded and reports progress. |
| F4 | Diagnostics affordance | PARTIAL | Panic logging creates its directory on first write, so no directory before a panic is expected. Add an interface route to reveal the log and show the last error. |
| F5 | Plain-language errors with an action | PARTIAL | Failures are stated in words and offer no action. |
| F6 | Loading and indexing states | PARTIAL | Post-launch work reports progress; explain the synchronous pre-window scan. |
| F7 | First-run onboarding | ABSENT | Choose a folder and explain sidecars and resource budgets. |
| F8 | Bundled searchable help and release notes | ABSENT | Keep help local and available offline. |
| F9 | Searchable settings and restore all | PARTIAL | Presentation and performance settings share one file and panel with per-item defaults. Add search and restore-all. |
| F10 | Filesystem watching | UNVERIFIED | Dependency greps only; verify before treating as absent. |
| G1 | Backend choice and honest GPU reporting | PRESENT | Live memory budget, cache leases, and per-node backend records render in the settings panel. |
| G2 | User-set memory budget with live readout | PRESENT | The interface already renders the live memory budget, cache leases, and per-node backend records. |
| G3 | Cache location, size, and clear action | ABSENT | Expose cache management to the user. |
| G4 | Startup cost that scales | UNVERIFIED | Measure large-library startup before choosing lazy loading or progress work. |

`F3` and `F6` share one startup fact: the library scan blocks first paint, while work after launch runs on a thread and reports progress. `F4` does not need directory creation repaired; the missing feature is an interface affordance. `B8` corrects the candidate's false premise: the grid renders edits, the thumbnail is dropped when the photo is left, and `loader.rs` says rendered thumbnails are never cached.

## First increment

Seven items appear in all three proposed orders and six more appear in two. Their order below follows that agreement. Antigravity dissented, preferring photo-facing work first: `B4`, `B1`, `B2`, `A9`, `C5`, `C7`, `C1`, `C8`, `D5`, `D4`, `E3`. It would also include stars, the properties panel, before/after, and copy-adjustments in its first increment. The council majority ordered command and navigation work first.

1. `A1` Menu hover switching, a unanimous first choice and parity repair.
2. `A2` Menu keyboard traversal.
3. `A3` Right-aligned shortcut column and real bindings.
4. `A4` Remaining toggle mark for Full Screen.
5. `E2` Standard shortcut set.
6. `A10` Keyboard shortcuts window.
7. `A9` Right-click context menus.
8. `B1` Multi-select, ranges, and select all.
9. `B4` Home, End, Page Up, and Page Down in the grid.
10. `C7` Reveal in the file manager and open in an external editor.
11. `C5` Delete to system Trash with a count and undo.
12. `B10` Empty states that name the next action.
13. `E3` Window, folder, and view state across restarts.
14. `F4` Diagnostics affordance for the log the panic hook already writes.

## Legacy parity repair: A1 menu hover

The legacy photo manager 3.9 switches menus on hover. `A1` is a parity repair against the captures, not a modern departure. Keep the click binding and add a distinct `Message::MenuHover(MenuId)`. Its update arm sets `self.menu = Some(id)` only when a menu is already open, the target differs from the open title, and the target is not the toolbar settings gear. Each menu title gets a `mouse_area` whose `on_enter` emits this message. Reusing `Message::Menu(Some(id))` is incorrect because that click message toggles the same title closed.

The click-away layer doubt is closed by measurement. It was recorded here as open because the sandbox blocked the iced registry and hover starvation could not be tested. The increment one build tested it against the running application with a real pointer: the layer stays above the titles and hovering a different title still switches the open menu, so the below-the-bar arrangement was not needed. Clicking the open title still closes it.

## Parity findings and ratification

The council found `E8` unanimous. All three members referred `E8d` to Josh because following system appearance switches themes while the layout spec deferred user-selectable themes. Josh ratified it on 2026-10-26. It is accepted work scheduled after the first increment. Reduced motion, high contrast, and text scaling are separate accepted work and do not wait on that theme decision.

Claude Code alone would also have referred `C2`, `E1`, and `E5` to Josh. The majority left those decisions with the council. This spec records that dissent and uses the council ruling. `A1` remains parity work. Other accepted items are modern additions or accessibility work; none changes the layout spec's role as the visual authority.

## Defects found during the ballot

- The script's printed control report lists Crop and Straighten as unavailable while the interface shows them enabled; correct the script output.
- With a photo open, Escape closes the photo and leaves the menu open because the photo-open arm runs before menu state is consulted and the close path does not clear it; check the open menu before closing the photo rather than reordering the arms.
- The layout spec's wired list and the TODO describe Crop, Straighten, Tuning, and five Round 12 effects as unbuilt although those controls are shipped. Corrected status is recorded in the layout spec and TODO.

## Presentation rule

Every visible control must be wired end to end. During staged work, a control whose path is incomplete stays disabled and gives the user a reason. A partially built feature may appear enabled only when its complete supported path works; mark unsupported paths clearly. Do not present a live-looking control that does nothing. `A4`, `A7`, and `D10` are already shipped, as are `G1` and `G2`; preserve their working state. `F5` remains partial because failures are stated in words and offer no action.

## Deferred cuts

- `E6` Multiple windows and open in a new window. Unanimously cut; the single-window governor defines the design.
- `A8` Searchable command palette. Two of three votes to cut.
- `C6` Content-based duplicate detection. Two of three votes to cut.
- `E10` Localization scaffolding and locale-aware dates and numbers. Two of three votes to cut.
- `B7` Thumbnail hover preview. Two of three votes to cut; Antigravity dissented and retained it.

## Evidence basis

Council outcome and corrected statuses: vault [[2026-10-26-QoL-Integration-Brief]] and [[2026-10-26-QoL-Candidates]]. Parity reference: [Legacy UI layout spec](2026-10-17-legacy-ui-layout-spec.md). The ballot reports are `docs/reviews/2026-10-26-qol-ballot-claude.md`, `docs/reviews/2026-10-26-qol-ballot-codex.md`, and `docs/reviews/2026-10-26-qol-ballot-agy.md`.
