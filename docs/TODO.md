# fotella to-do

The running list. Newest instructions from Josh are at the top of each section, marked with the date they came in.

## Interface, Picasa parity

- [ ] **Scale, alignment and sizing across the whole program** (Josh, 2026-10-17). Every element measured
      against the real Picasa captures and expressed as a scalable metric, not a magic number. Must be
      user-friendly and respond dynamically to display resolution and window size.
  - [x] Layout sizes come from one `Metrics` set that is rebuilt on every window resize.
  - [ ] Fixed pixel values still in the UI moved into the metrics: scrollbar width, tooltip gap, the
        edit-screen paddings and spacings.
  - [ ] Every element checked against the captures.
- [ ] Icons to replace text buttons throughout, matching the captures.
- [x] **A1: Menu titles switch on hover while a menu is open** (parity repair, 2026-10-26). Keep click behavior. Add `Message::MenuHover(MenuId)` that sets the target only when another menu is open, the hovered title differs, and it is not the toolbar settings gear. The full-window click-away layer currently sits above the titles; the iced 0.14 hover interaction remains unverified because the sandbox blocked the registry. Put click-away below the menu bar; clicking the open title must still close it. Resolved 2026-10-26: the running proof `scripts/menu-hover-proof.py` showed the titles' hover is not starved with the click-away layer above them, so the layer stays where it is.
- [x] **Menu Escape defect** (2026-10-26). With a photo open, Escape closes the photo and leaves the menu open because the photo-open arm runs before menu state is consulted and the close path does not clear it; check the open menu before closing the photo rather than reordering the arms. Done 2026-10-26: `on_key` consults the open menu first, `close` clears it; test `escape_closes_an_open_menu_before_the_photo`.
- [x] **Edit control report defect** (2026-10-26). The script's printed control report lists Crop and Straighten as unavailable while the interface shows them enabled; correct the script output. Done 2026-10-26 in `edit_screen.rs`; test `the_control_report_lists_crop_and_straighten_as_the_tiles_draw_them`.

## Quality of life

The modern items follow in council order. A1 precedes them under Interface, Picasa parity above.

- [ ] `A2` Menu keyboard traversal.
- [ ] `A3` Right-aligned shortcut column and real bindings. Shortcut text already appears inline in item labels.
- [ ] `A4` Add the remaining toggle mark for Full Screen; other toggle marks are present.
- [ ] `E2` Standard desktop shortcut set.
- [ ] `A10` Keyboard shortcuts window.
- [ ] `A9` Right-click context menus for thumbnails, folders, and rail rows.
- [ ] `B1` Multi-select ranges and select all; single selection and hold tray already exist.
- [ ] `B4` Add Home, End, Page Up, and Page Down to grid navigation; arrows, Space, and Enter already exist.
- [ ] `C7` Reveal in the file manager and open in an external editor.
- [ ] `C5` Delete to system Trash with a count and undo.
- [ ] `B10` Add a next action to the existing empty-state messages.
- [ ] `E3` Persist window geometry, folder, and view across restarts.
- [ ] `F4` Add an interface route to the panic log and full last error. The log directory is created on first write.

Accepted follow-on set, with status from the council ballot:

- [ ] `A5` Submenus (absent).
- [ ] `A6` Recent libraries and folders (absent).
- [ ] `B2` Rubber-band selection (absent).
- [ ] `B3` Drag and drop (absent).
- [ ] `B5` Selected-photo visibility, sticky headers, and inertial scrolling (partial).
- [ ] `B6` Wheel and pinch thumbnail sizing (partial; slider exists).
- [ ] `B8` Edited badge and missing-sidecar warning (partial; grid renders edits through `render_edits`).
- [ ] `B9` Inline rename and caption editing (absent).
- [ ] `C1` Star model and keyboard ratings (absent).
- [ ] `C2` Colour labels, flags, and pick/reject keys (absent; council authority).
- [ ] `C3` Batch operations beyond export with preview and undo (partial).
- [ ] `C4` Visible library undo history (partial; undo and redo run with a status message).
- [ ] `C8` Copyable properties panel (absent).
- [ ] `C9` Compare and before/after views (absent).
- [ ] `C10` Sort and grouping controls (absent).
- [ ] `D1` Edit undo history with jump (absent).
- [ ] `D2` Crop guides, aspect presets, and rotate handle (partial; crop tool is live).
- [ ] `D3` Straighten horizon grid (partial; slider and reset are live).
- [ ] `D4` Before/after in edit view (absent).
- [ ] `D5` Copy and paste adjustments (absent).
- [ ] `D6` Histogram clipping warnings and channel toggles (partial; readout exists).
- [ ] `D7` Reset All (partial; per-control reset exists).
- [ ] `D8` Edit zoom and pan (absent; one-to-one button and slider are disabled).
- [ ] `D9` Tuning keyboard shortcuts (absent).
- [ ] `E1` Native application menu roles and Dock menu (unverified; council authority).
- [ ] `E4` Distraction-free mode (partial; native full screen works).
- [ ] `E5` Quick Look with Space (absent; council authority).
- [ ] `E7` Touchpad gestures (absent).
- [ ] `E8a` Reduced motion (absent).
- [ ] `E8b` High contrast (absent).
- [ ] `E8c` Text scaling (absent).
- [ ] `E8d` Follow system appearance (approved 2026-10-26; build after the first increment).
- [ ] `E9` Accessibility labels, roles, focus order, and visible focus rings (absent).
- [ ] `F1` Non-blocking completion notices and activity list with one-click undo (absent).
- [ ] `F2` Cancellable operations with counts, throughput, remaining time, and consistent cancellation (absent).
- [ ] `F3` Keep the window responsive during the initial library scan (partial; post-launch work is threaded and reports progress).
- [ ] `F6` Explain the synchronous pre-window scan (partial; post-launch work reports progress).
- [ ] `F7` First-run folder, sidecar, and budget onboarding (absent).
- [ ] `F8` Bundled searchable help and release notes (absent).
- [ ] `F9` Searchable settings and restore-all (partial; settings already share one file and panel).
- [ ] `F10` Filesystem watching (unverified).
- [ ] `G3` Cache location, size, and clear action (absent).
- [ ] `G4` Measure large-library startup before choosing lazy loading or progress work (unverified).

Deferred by the council: `A8` command palette, `B7` hover preview, `C6` duplicate detection, `E6` multiple windows, and `E10` localization scaffolding. `E6` was unanimous; the other four received two votes to cut. Antigravity retained `B7` and cut only `E6` and `E10`.

Already shipped and not re-queued: `A4` toggle marks except Full Screen, `A7` contextual disabled reasons, `D10` saved indicator, `G1` backend records, and `G2` live memory budget and cache leases. `F5` stays partial: failures are stated in words and offer no action.

## Performance

- [ ] **CPU or GPU execution, user selectable** (Josh, 2026-10-17), in the manner of Adobe's applications.
- [ ] **A memory budget the user can raise or lower** (Josh, 2026-10-17), likewise.
- [ ] Settings persist across restarts and are visible in one place.
- [ ] Report honestly which operations actually run on the GPU once a backend is chosen, rather than implying
      the whole program moves.

Earlier measurement, for context: a cold pass over 1,127 photos takes about 2.0 s of wall time and 15.6 s of
user time with 9 workers, at 498 MB resident. Warm screen is about 96 ms. Cold `first_screen` did not reproduce
the figure originally claimed (622 ms against 275 to 294 ms), and that discrepancy is still unexplained.

## Engine and features

- [ ] Printing. Open council decision, not a reproduction of Picasa's 17 layouts (doctrine, 2026-10-20).
      Kiro and Argon cost and compare reproducing the old layout set against designing the equivalent
      feature as Picasa would build it today, advisors review, Josh rules.
- [x] Tuning beyond exposure: fill light, highlights, shadows, colour temperature, and neutral colour picker are wired.
- [ ] Basic Fixes tools:
  - [x] Crop: interactive tool with Apply, Reset, and Cancel. Guides, aspect presets, and rotate handle remain open.
  - [x] Straighten: live slider and reset. Horizon grid remains open.
  - [x] Auto contrast: `levels(black,white)` in linear light, from 0.5% luma percentiles; a no-op on an image that already spans its range.
  - [x] Auto colour: grey-world in linear light, stored as an ordinary `neutralbalance`, gains clamped to [0.5, 2]; a no-op within 0.02 of neutral.
  - [x] Red eye, manual: dragged regions (up to 8) and strength stored as `redeye(...)`, feathered elliptical mask.
  - [ ] Red eye, automatic detector.
  - [x] Retouch: non-destructive patch vectors under one `retouch(1;...)` key, placed in the original frame,
        rendered after red eye and before levels, flattened only at export (`docs/2026-10-20-retouch-op.md`).
        Open: a stage marker for the pending blemish, and in-place adjustment of a placed patch.
  - [ ] Text.
- [ ] RAW decode with colour management.
- [ ] Video playback.
- [ ] Face recognition, local, with named faces feeding the People collection.
- [ ] Albums as virtual groupings, feeding the Albums collection.
- [ ] Places, feeding the Places collection.
- [ ] Cloud drives.

## Device and folder import

Import means bringing photos in from devices and folders, not from Picasa. Picasa is not a source (doctrine,
2026-10-20). Model the behaviour on how Picasa handled device import, which is the behaviour bar.

- [ ] Device detection and a guided import flow: show the source, the shoot grouping and the count before
      anything is copied.
- [ ] Per-photo selection, with star and caption during import rather than afterwards.
- [ ] A destination rule the user sets once and can override per import: a dated folder pattern plus a
      per-device subfolder.
- [ ] Content-based duplicate detection against the library, by content rather than by filename.
- [ ] Optional erase from the source only after a verified copy, never by default.
- [ ] Cancellable progress that never leaves a half-imported, half-erased card.
- [ ] Update the library index from the imported files, with no second copy of the pixels.
- [ ] Optional one-way `.picasa.ini` courtesy read for stars and captions on imported photos. Never a
      format Fotella writes.
- [ ] Confirm the YuNet and AuraFace-v1 model licences. (Carried over; not import-specific.)

## Known defects

- [ ] Untested: whether Picasa itself tolerates a Unix-ended sidecar. All three voters agreed this can wait.
- [ ] Parity note, not a bug: a neutral Filtered B&W does not match the plain B&W (saturation 0) result, because Filtered B&W is linear-light Rec.709 and the legacy saturation kernel is gamma-encoded Rec.601. This stays true until the legacy tile migrates behind sidecar versioning.

## Closed

- [x] Film grain seeded from the op's input buffer: fixed in `7c6ccf0`, which seeds it from
      `render.rs::source_fingerprint` (path and length) at every call site; pinned by
      `film_grain_follows_the_source_not_the_buffer`.
- [x] `.picasa.ini` line endings: unanimous council decision, CRLF for new content.
- [x] Redo, persisting across restarts.
- [x] Export metadata carry or strip, per photo.
- [x] Select-to-strip album export, mixed per photo.
- [x] Exports routed to a scanner-excluded subfolder.
- [x] ICC colour profiles preserved under both export policies; IPTC carry.
- [x] Strip marks persisted to the sidecar.
- [x] Picasa library shell: menu bar, toolbar, left rail, grid headers, bottom bar.
- [x] Edit screen with five left-hand tabs.
- [x] The twelve effects. All twelve have real ops and none is missing: Sharpen, Sepia, B&W, Warmify, Film
      Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint.
- [x] Effect tiles preview the current photo for all twelve.
- [x] **Palette matches Picasa** (Josh, 2026-10-17). The captures are pale grey with a blue selection, a muted
      blue strip and green primary actions. fotella is currently dark, which is the largest remaining visual
      difference.
- [x] **Icon buttons by default, text togglable** (Josh, 2026-10-17). Picasa uses icons. A toolbar settings menu
      toggles the labels on.
- [x] **Filename captions off by default** (Josh, 2026-10-17), togglable in the same toolbar settings menu.
- [x] **Toolbar settings menu.** The home for the two toggles above, and for performance settings.
- [x] Folder rows carry their per-folder icon, per the capture.
- [x] Grid should not show file-name captions by default, per the capture.
- [x] Selecting a folder should scroll the grid to it, as Picasa does, rather than filter to it.
- [x] Grid thumbnails render edits through `render_edits`; the thumbnail is dropped when the photo is left, and `loader.rs` says rendered thumbnails are never cached.
- [x] The label on a stripped export does not mention the colour profile was kept.
- [x] Opening `fotella-exports` itself as a library root nests another export directory inside it.
- [x] A metadata-read failure under Keep leaves an empty export directory behind.
- [ ] Crop is applied before straighten in render order, so the crop tool cannot trim the transparent corners
      straighten exposes. Fixing it needs an engine order change or an auto-fit, and either changes sidecar semantics.
