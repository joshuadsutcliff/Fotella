# Fotella QoL ballot: Codex

Q1 ADOPT-SUBSET: cut A8, C2, C6, and E6.
Q2 FIRST: A1, E2, A3, A4, A2, A10, B1, B4, A9, C7, C5, B10, E3, F4.
Q3 RATIFY-NEEDED / COUNCIL-CAN-DECIDE: Josh must ratify E8's theme clause; the council can decide every other modern departure.
Q4 FALSIFIED: A3, A4, D2, and D3 are stated too strongly.
Q5 CONFIRM-WITH-GUARD: add hover switching only for a different title while a menu is open.
Q6 REHOME: keep departures in the new QoL spec and leave the layout spec as the parity authority with one link.
Q7 CUT: remove A8, C2, C6, and E6; require measurement before work on G4.

## Scope and first increment

A8 duplicates the menu bar plus A10 at the present command count. C2 creates overlapping ratings, labels, flags, and pick states before the star model exists. C6 expands the doctrine's import-time duplicate check into a separate library-cleanup product. E6 spends L effort on a second comparison route while C9 already owns side-by-side review.

The first increment establishes one command path, exposes it through menus and keys, then builds selection-dependent actions. A1 lands first as Josh's reported defect. E2 supplies the command bindings used by A3, A2, and A10. B1 precedes grid movement, context menus, reveal, and Trash. E3 and F4 close the increment with recoverable state and support evidence.

E5 means a local, cross-platform Space preview. It does not require a macOS-only Quick Look dependency. F8 stays bundled and searchable without a network call. No retained item conflicts with offline-first.

## Parity ruling

RATIFY-NEEDED: E8's follow-system-appearance clause can introduce a dark theme before the layout spec permits it. `docs/2026-10-17-legacy-ui-layout-spec.md:71-77,291` puts the legacy photo manager's light palette first and defers selectable themes. Split that clause from reduced motion, high contrast, and text scaling, which the council can approve.

COUNCIL-CAN-DECIDE: A6 and A8; B5's sticky and inertial parts, B6's wheel and pinch parts, B7-B10; C2, C4-C6, and C9's survey mode; D1, D6-D8, and D10; E1-E10 apart from E8's theme clause; F1, F3-F4, F6-F7, and F9; G1-G4. These are modern additions or platform conventions. The doctrine authorizes the legacy photo manager's features and behaviour plus modern work at `Areas/Work/Projects/Fotella/Design/2026-10-20-Fotella-Doctrine.md:15-22`. Items omitted from this list are parity work or close extensions of captured the legacy photo manager behaviour.

## Status falsification

- A3 is PARTIAL. Shortcut text already appears in menu rows at `crates/fotella-ui/src/gallery/shell.rs:191-201,234-249`.
- A4 is PARTIAL. Toggle checks render through `check()` at `shell.rs:1170-1175` and are used at `shell.rs:218-220,266-274,299-302,379-385`.
- D2 is PARTIAL. Crop is wired at `crates/fotella-ui/src/gallery/edit_screen.rs:610,638-640`, with Apply, Reset, and Cancel at `edit_screen.rs:904-932`. Guides, presets, and a rotate handle remain.
- D3 is PARTIAL. Straighten is wired at `edit_screen.rs:611,641-642`, with a live slider and reset at `edit_screen.rs:935-962`. The horizon grid remains.

B4 resolves from UNVERIFIED to PARTIAL: arrows and Enter work at `crates/fotella-ui/src/gallery.rs:3737-3742`; Home, End, and page movement remain. D10 resolves to PARTIAL: the edit status is visible at `edit_screen.rs:293`, and sidecar save results are written at `gallery.rs:2495-2519`. The other ABSENT and PARTIAL rows survived the repository scan.

## Hover repair

The current titles bind only `.on_press(Message::Menu(Some(id)))` at `crates/fotella-ui/src/gallery/shell.rs:138-151`. Wrap each existing button in `mouse_area`. Add `.on_enter(Message::Menu(Some(id)))` only when `self.menu.is_some() && self.menu != Some(id)`. Keep the click binding. The different-id guard matters because `gallery.rs:1911-1913` toggles the same menu closed.

Iced 0.14.2 exposes `MouseArea::on_enter` in `iced_widget-0.14.2/src/mouse_area.rs:104-109`. The legacy photo manager captures show the open top menus, shortcut labels, submenus, and context menus. A still capture cannot prove pointer transitions. Josh's observed the legacy photo manager behaviour supplies that part of the parity evidence.

## Documentation home

Create `docs/2026-10-26-desktop-quality-of-life-spec.md` for the accepted set, departures, priorities, and staged states. Add referenced work items to `docs/TODO.md`. Record the ballot outcome in a vault decision note. Keep `docs/2026-10-17-legacy-ui-layout-spec.md` focused on captured parity and add one link to the QoL spec instead of a departures section.

G4 starts with a cold-start benchmark and a budget. Lazy loading follows only if the measurement fails the budget. Partially built controls stay disabled with a reason until their whole action is honest, as required by `docs/2026-10-17-legacy-ui-layout-spec.md:113`.

[codex 2026-10-26]
