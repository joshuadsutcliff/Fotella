# fotella to-do

The running list. Newest instructions from Josh are at the top of each section, marked with the date they came in.

Milestones (2026-10-27): every open item carries `[1.0]` or `[1.x]` after its checkbox. `[1.0]` is core photo 1.0 as defined in section 16 of `docs/2026-10-15-Ratified-Design-and-Build-Plan.md` (ratified 2026-10-27 by the section 14 vote): device and folder import, catalogue, editing, export, colour-managed RAW, interface parity, accessibility, and CI, packaging and signing, on Windows, macOS and Linux. `[1.x]` is everything else, including faces, video, AI, cloud, and optional polish. Section 16 holds the definition; this list only applies it.

Milestones amended (2026-10-28, plan 16.7): `[1.0]` ships its desktop application on macOS, with CI on all three platforms. A third tag, `[1.0.1]`, is Windows and Linux desktop parity and packaging, which ships before 1.1. Signing for 1.0 is ad-hoc, at a personal-use tier.

## Release and platform (2026-10-28, plan 16.7)

- [ ] [1.0] CI on every push builds and runs the tests on Windows, macOS and Linux, with `cargo deny` as 16.5 states. No platform-conditional path without a seam the other two targets compile against.
- [ ] [1.0] Move the edit store from the legacy sidecar to a Fotella-owned, versioned sidecar per folder (doctrine, 2026-10-20; plan 16.7). Keep the lossless writer and point it at the new file; pick and record the file name.
  - [ ] [1.0] Migration copies only Fotella's own sections (`fotella.edit:`, `fotella.undo:`, and the legacy names `sidecar.rs` reads). Atomic write, reopen and verify, idempotent retry, visible error on a conflict or an unrecognised record. Never delete, rewrite or truncate the legacy sidecar. Test an interrupted migration.
  - [ ] [1.0] Replace `an_edit_and_its_undo_survive_a_fresh_store_and_keep_legacy_keys` in `edits.rs` with a test that a save leaves the legacy sidecar byte-identical. Keep the `faces=` assertion in `crates/fotella-catalog/tests/catalog.rs` only as a writer test of unknown keys.
  - [ ] [1.0] Change the interface text that says edits live in the legacy sidecar (`gallery.rs`, `gallery/shell.rs`, `gallery/commands.rs`).
- [ ] [1.0] A versioned, installable macOS artifact (an `.app` in a disk image) with the application and the RAW worker, ad-hoc signed (`codesign -s -`), with clean-machine install and launch evidence, a test that launches the worker from the installed artifact, gate 4's artifact check, and the `rawler` notices and source offer.
- [ ] [1.0.1] The display probing in `crates/fotella-image/src/display.rs` has macOS-only paths. Give Windows and Linux their own. First item of 1.0.1.
- [ ] [1.0.1] Windows desktop parity: a live pass and an installable artifact with a SHA-256 manifest.
- [ ] [1.0.1] Linux desktop parity: a live pass and an installable artifact with a SHA-256 manifest.
- [ ] [1.x] Distribution gate, before any binary goes to another person: Developer ID, hardened runtime and notarisation on macOS; Authenticode on Windows; signed checksums on Linux.

## Interface, legacy parity

- [ ] [1.0] **Scale, alignment and sizing across the whole program** (Josh, 2026-10-17). Every element measured
      against the real legacy captures and expressed as a scalable metric, not a magic number. Must be
      user-friendly and respond dynamically to display resolution and window size.
  - [x] Layout sizes come from one `Metrics` set that is rebuilt on every window resize.
  - [ ] [1.0] Fixed pixel values still in the UI moved into the metrics: scrollbar width, tooltip gap, the
        edit-screen paddings and spacings.
  - [ ] [1.0] Every element checked against the captures.
- [ ] [1.0] Icons to replace text buttons throughout, matching the captures.
- [x] **A1: Menu titles switch on hover while a menu is open** (parity repair, 2026-10-26). Keep click behavior. Add `Message::MenuHover(MenuId)` that sets the target only when another menu is open, the hovered title differs, and it is not the toolbar settings gear. The full-window click-away layer currently sits above the titles; the iced 0.14 hover interaction remains unverified because the sandbox blocked the registry. Put click-away below the menu bar; clicking the open title must still close it. Resolved 2026-10-26: the running proof `scripts/menu-hover-proof.py` showed the titles' hover is not starved with the click-away layer above them, so the layer stays where it is.
- [x] **Menu Escape defect** (2026-10-26). With a photo open, Escape closes the photo and leaves the menu open because the photo-open arm runs before menu state is consulted and the close path does not clear it; check the open menu before closing the photo rather than reordering the arms. Done 2026-10-26: `on_key` consults the open menu first, `close` clears it; test `escape_closes_an_open_menu_before_the_photo`.
- [x] **Edit control report defect** (2026-10-26). The script's printed control report lists Crop and Straighten as unavailable while the interface shows them enabled; correct the script output. Done 2026-10-26 in `edit_screen.rs`; test `the_control_report_lists_crop_and_straighten_as_the_tiles_draw_them`.

## Quality of life

The modern items follow in council order. A1 precedes them under Interface, legacy parity above. The first thirteen below, with A1, were increment one (`fb67e6e` to `73c1e55`, 2026-10-26 to 2026-10-27), built and verified.

- [x] `A2` Menu keyboard traversal. Done in increment one, commit fb67e6e; test `the_keyboard_walks_the_menus_and_skips_disabled_items`.
- [x] `A3` Right-aligned shortcut column and real bindings. Shortcut text already appears inline in item labels. Done in increment one, commit fb67e6e; test `every_printed_shortcut_comes_from_the_table`.
- [x] `A4` Add the remaining toggle mark for Full Screen; other toggle marks are present. Done in increment one, commit fb67e6e; test `full_screen_shows_a_check_mark`.
- [x] `E2` Standard desktop shortcut set. Done in increment one, commit fb67e6e; test `bound_shortcuts_run_their_commands`.
- [x] `A10` Keyboard shortcuts window. Done in increment one, commit fb67e6e; test `the_shortcuts_window_lists_the_bound_rows_and_escape_closes_it`.
- [x] `A9` Right-click context menus for thumbnails, folders, and rail rows. Done in increment one, commit a576504; test `right_click_menus_open_for_thumbnails_folder_headers_and_rail_rows`.
- [x] `B1` Multi-select ranges and select all; single selection and hold tray already exist. Done in increment one, commit a576504; test `shift_click_selects_a_range`.
- [x] `B4` Add Home, End, Page Up, and Page Down to grid navigation; arrows, Space, and Enter already exist. Done in increment one, commit a576504; test `home_end_and_page_keys_move_by_their_stated_amount`.
- [x] `C7` Reveal in the file manager and open in an external editor. Done in increment one, commit 6008ed1; test `reveal_and_open_act_on_the_stated_photos_and_say_when_they_fail`.
- [x] `C5` Delete to system Trash with a count and undo. Done in increment one, commit 6008ed1; test `delete_states_its_count_trashes_exactly_that_set_and_undo_restores_it`.
- [x] `B10` Add a next action to the existing empty-state messages. Done in increment one, commit 6008ed1; test `each_empty_state_has_an_action_that_performs_its_step`.
- [x] `E3` Persist window geometry, folder, and view across restarts. Done in increment one, commit 2eedbf2; test `a_launch_restores_the_last_folder_view_and_full_screen`.
- [x] `F4` Add an interface route to the panic log and full last error. The log directory is created on first write. Done in increment one, commit 2eedbf2; test `the_error_log_item_reveals_the_hook_s_file_and_states_its_last_error`.

Accepted follow-on set, with status from the council ballot:

- [ ] [1.x] `A5` Submenus (absent).
- [ ] [1.x] `A6` Recent libraries and folders (absent).
- [ ] [1.x] `B2` Rubber-band selection (absent).
- [ ] [1.x] `B3` Drag and drop (absent).
- [ ] [1.x] `B5` Selected-photo visibility, sticky headers, and inertial scrolling (partial).
- [ ] [1.x] `B6` Wheel and pinch thumbnail sizing (partial; slider exists).
- [ ] [1.x] `B8` Edited badge and missing-sidecar warning (partial; grid renders edits through `render_edits`).
- [ ] [1.0] `B9` Inline rename and caption editing (absent).
- [ ] [1.0] `C1` Star model and keyboard ratings (absent).
- [ ] [1.x] `C2` Colour labels, flags, and pick/reject keys (absent; council authority).
- [ ] [1.x] `C3` Batch operations beyond export with preview and undo (partial).
- [ ] [1.x] `C4` Visible library undo history (partial; undo and redo run with a status message).
- [ ] [1.x] `C8` Copyable properties panel (absent).
- [ ] [1.x] `C9` Compare and before/after views (absent).
- [ ] [1.x] `C10` Sort and grouping controls (absent).
- [ ] [1.x] `D1` Edit undo history with jump (absent).
- [ ] [1.x] `D2` Crop guides, aspect presets, and rotate handle (partial; crop tool is live).
- [ ] [1.x] `D3` Straighten horizon grid (partial; slider and reset are live).
- [ ] [1.x] `D4` Before/after in edit view (absent).
- [ ] [1.x] `D5` Copy and paste adjustments (absent).
- [ ] [1.x] `D6` Histogram clipping warnings and channel toggles (partial; readout exists).
- [ ] [1.x] `D7` Reset All (partial; per-control reset exists).
- [ ] [1.x] `D8` Edit zoom and pan (absent; one-to-one button and slider are disabled).
- [ ] [1.x] `D9` Tuning keyboard shortcuts (absent).
- [ ] [1.x] `E1` Native application menu roles and Dock menu (unverified; council authority).
- [ ] [1.x] `E4` Distraction-free mode (partial; native full screen works).
- [ ] [1.x] `E5` Quick Look with Space (absent; council authority).
- [ ] [1.x] `E7` Touchpad gestures (absent).
- [ ] [1.0] `E8a` Reduced motion (absent).
- [ ] [1.0] `E8b` High contrast (absent).
- [ ] [1.0] `E8c` Text scaling (absent).
- [ ] [1.0] `E8d` Follow system appearance (approved 2026-10-26; build after the first increment).
- [ ] [1.0] `E9` Accessibility labels, roles, focus order, and visible focus rings (absent).
- [ ] [1.x] `F1` Non-blocking completion notices and activity list with one-click undo (absent).
- [ ] [1.0] `F2` Cancellable operations with counts, throughput, remaining time, and consistent cancellation (absent).
- [ ] [1.0] `F3` Keep the window responsive during the initial library scan (partial; post-launch work is threaded and reports progress).
- [ ] [1.0] `F6` Explain the synchronous pre-window scan (partial; post-launch work reports progress).
- [ ] [1.x] `F7` First-run folder, sidecar, and budget onboarding (absent).
- [ ] [1.x] `F8` Bundled searchable help and release notes (absent).
- [ ] [1.x] `F9` Searchable settings and restore-all (partial; settings already share one file and panel).
- [ ] [1.x] `F10` Filesystem watching (unverified).
- [ ] [1.x] `G3` Cache location, size, and clear action (absent).
- [ ] [1.0] `G4` Measure large-library startup before choosing lazy loading or progress work (unverified).

Deferred by the council: `A8` command palette, `B7` hover preview, `C6` duplicate detection, `E6` multiple windows, and `E10` localization scaffolding. `E6` was unanimous; the other four received two votes to cut. Antigravity retained `B7` and cut only `E6` and `E10`.

Already shipped and not re-queued: `A4` toggle marks except Full Screen, `A7` contextual disabled reasons, `D10` saved indicator, `G1` backend records, and `G2` live memory budget and cache leases. `F5` stays partial: failures are stated in words and offer no action.

## Performance

- [ ] [1.0] **CPU or GPU execution, user selectable** (Josh, 2026-10-17), in the manner of Adobe's applications.
- [ ] [1.0] **A memory budget the user can raise or lower** (Josh, 2026-10-17), likewise.
- [ ] [1.0] Settings persist across restarts and are visible in one place.
- [ ] [1.0] Report honestly which operations actually run on the GPU once a backend is chosen, rather than implying
      the whole program moves.

Earlier measurement, for context: a cold pass over 1,127 photos takes about 2.0 s of wall time and 15.6 s of
user time with 9 workers, at 498 MB resident. Warm screen is about 96 ms. Cold `first_screen` did not reproduce
the figure originally claimed (622 ms against 275 to 294 ms), and that discrepancy is still unexplained.

## Engine and features

- [ ] [1.0] Printing. Open council decision, not a reproduction of the legacy photo manager's 17 layouts (doctrine, 2026-10-20).
      Kiro and Argon cost and compare reproducing the old layout set against designing the equivalent
      feature as the legacy photo manager would build it today, advisors review, Josh rules.
- [x] Tuning beyond exposure: fill light, highlights, shadows, colour temperature, and neutral colour picker are wired.
- [ ] [1.0] Basic Fixes tools:
  - [x] Crop: interactive tool with Apply, Reset, and Cancel. Guides, aspect presets, and rotate handle remain open.
  - [x] Straighten: live slider and reset. Horizon grid remains open.
  - [x] Auto contrast: `levels(black,white)` in linear light, from 0.5% luma percentiles; a no-op on an image that already spans its range.
  - [x] Auto colour: grey-world in linear light, stored as an ordinary `neutralbalance`, gains clamped to [0.5, 2]; a no-op within 0.02 of neutral.
  - [x] Red eye, manual: dragged regions (up to 8) and strength stored as `redeye(...)`, feathered elliptical mask.
  - [ ] [1.x] Red eye, automatic detector.
  - [x] Retouch: non-destructive patch vectors under one `retouch(1;...)` key, placed in the original frame,
        rendered after red eye and before levels, flattened only at export (`docs/2026-10-20-retouch-op.md`).
        Open: a stage marker for the pending blemish, and in-place adjustment of a placed patch.
  - [ ] [1.0] Text.
- [ ] [1.0] RAW decode with colour management.
- [ ] [1.x] Video playback.
- [ ] [1.x] Face recognition, local, with named faces feeding the People collection.
- [ ] [1.0] Albums as virtual groupings, feeding the Albums collection.
- [ ] [1.x] Places, feeding the Places collection.
- [ ] [1.x] Cloud drives.

## Device and folder import

Import means bringing photos in from devices and folders, not from the legacy photo manager. The legacy photo manager is not a source (doctrine,
2026-10-20). Model the behaviour on how the legacy photo manager handled device import, which is the behaviour bar.

- [ ] [1.0] Device detection and a guided import flow: show the source, the shoot grouping and the count before
      anything is copied.
- [ ] [1.0] Per-photo selection, with star and caption during import rather than afterwards.
- [ ] [1.0] A destination rule the user sets once and can override per import: a dated folder pattern plus a
      per-device subfolder.
- [ ] [1.0] Content-based duplicate detection against the library, by content rather than by filename.
- [ ] [1.0] Optional erase from the source only after a verified copy, never by default.
- [ ] [1.0] Cancellable progress that never leaves a half-imported, half-erased card.
- [ ] [1.0] Update the library index from the imported files, with no second copy of the pixels.
- [ ] [1.x] Optional one-way legacy sidecar courtesy read for stars and captions on imported photos. Never a
      format Fotella writes.
- [ ] [1.x] Confirm the licence of the exact YuNet and AuraFace-v1 weights files at a pinned revision, at adoption. Narrowed 2026-10-27: the upstream licence files read MIT (YuNet model directory, copyright 2020 Shiqi Yu) and Apache-2.0 (AuraFace-v1), so no noncommercial term blocks it. Attaches to the 1.1 faces release. (Carried over; not import-specific.)

## Phase 0 carry-forward (2026-10-30)

- [ ] [1.x] Version 3 records are read-only in the gallery. The planned preview and export path and the
      gallery's version 1 tools predate the straighten-before-final-crop semantics, so editing a V3 record as V2
      would reinterpret its crop frame. Revisit when a user path needs editing a migrated record; that needs
      `Lightbox::float()` and `Candidate` to carry a `FinalCropStack`.
- [ ] [1.0] Dead-code warning: `with_fault` in `crates/fotella-app/src/edits.rs` is never used outside tests.
- [ ] [1.0] Dead-code warning: `no_fault` in `crates/fotella-app/src/sidecar.rs` is never used outside tests.
- [x] Encoder contracts: preview and thumbnails encode with `LinearImage::to_srgb8` (direct sRGB transfer),
      while V2 and V3 export encode through the ICC transform in `fotella-export`. The two can differ by one
      level at a rounding boundary, so tests compare preview with preview and export with export, never across.
      The `crates/fotella-image/src/linear.rs:336` doc comment that named export as a `to_srgb8` sink is corrected.

## Known defects

- [ ] [1.x] Untested: whether the legacy photo manager itself tolerates a Unix-ended sidecar. All three voters agreed this can wait.
- [ ] [1.x] Parity note, not a bug: a neutral Filtered B&W does not match the plain B&W (saturation 0) result, because Filtered B&W is linear-light Rec.709 and the legacy saturation kernel is gamma-encoded Rec.601. This stays true until the legacy tile migrates behind sidecar versioning.

## Closed

- [x] Film grain seeded from the op's input buffer: fixed in `7c6ccf0`, which seeds it from
      `render.rs::source_fingerprint` (path and length) at every call site; pinned by
      `film_grain_follows_the_source_not_the_buffer`.
- [x] Legacy sidecar line endings: unanimous council decision, CRLF for new content.
- [x] Redo, persisting across restarts.
- [x] Export metadata carry or strip, per photo.
- [x] Select-to-strip album export, mixed per photo.
- [x] Exports routed to a scanner-excluded subfolder.
- [x] ICC colour profiles preserved under both export policies; IPTC carry.
- [x] Strip marks persisted to the sidecar.
- [x] Legacy library shell: menu bar, toolbar, left rail, grid headers, bottom bar.
- [x] Edit screen with five left-hand tabs.
- [x] The twelve effects. All twelve have real ops and none is missing: Sharpen, Sepia, B&W, Warmify, Film
      Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint.
- [x] Effect tiles preview the current photo for all twelve.
- [x] **Palette matches the legacy photo manager** (Josh, 2026-10-17). The captures are pale grey with a blue selection, a muted
      blue strip and green primary actions. Shipped: `crates/fotella-ui/src/theme.rs` samples the captures
      (canvas `0xe2e2e2`, toolbar and rail `0xe8e8e8`, blue selection). The earlier sentence here saying
      fotella was still dark was stale and is corrected (2026-10-27).
- [x] **Icon buttons by default, text togglable** (Josh, 2026-10-17). The legacy photo manager uses icons. A toolbar settings menu
      toggles the labels on.
- [x] **Filename captions off by default** (Josh, 2026-10-17), togglable in the same toolbar settings menu.
- [x] **Toolbar settings menu.** The home for the two toggles above, and for performance settings.
- [x] Folder rows carry their per-folder icon, per the capture.
- [x] Grid should not show file-name captions by default, per the capture.
- [x] Selecting a folder should scroll the grid to it, as the legacy photo manager does, rather than filter to it.
- [x] Grid thumbnails render edits through `render_edits`; the thumbnail is dropped when the photo is left, and `loader.rs` says rendered thumbnails are never cached.
- [x] The label on a stripped export does not mention the colour profile was kept.
- [x] Opening `fotella-exports` itself as a library root nests another export directory inside it.
- [x] A metadata-read failure under Keep leaves an empty export directory behind.
- [ ] [1.0] Crop is applied before straighten in render order, so the crop tool cannot trim the transparent corners
      straighten exposes. Fixing it needs an engine order change or an auto-fit, and either changes sidecar semantics.
