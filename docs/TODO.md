# fotella to-do

The running list. Newest instructions from Josh are at the top of each section, marked with the date they came in.

Milestones (updated 2026-11-20, `87a74d7` / `ad8216e`): core 1.0.0 photo management, editing, export, print/collage, guided import, isolated RAW decode, and unsigned three-OS packaging (`macOS .dmg`, `Windows .msi`, `Linux .deb` and `.AppImage`) are verified at Round 5 (`ad8216e`). All remaining unbuilt capabilities, platform parity items, and publisher signing are unified under `[1.0.1]` (**Planned for 1.0.1**).

## Planned for 1.0.1 (unified roadmap)

1. `[1.0.1]` **Video playback:** Full video decoder, playback, audio, trim, transcoding, and frame extraction in `fotella-video`, plus paired QuickTime `.MOV` motion playback and frame-stream presentation for iOS Live Photos.
2. `[1.0.1]` **Face recognition and People:** Local face detection (YuNet) and embedding/clustering (AuraFace-v1) feeding the People collection (`fotella-faces`), gated on the signed face-corpus consent and rights record.
3. `[1.0.1]` **Maps and Places:** GPS EXIF coordinate indexing and interactive map and place browsing (`fotella-geo`).
4. `[1.0.1]` **Cloud drives:** Cloud-drive folder and sync integration (`fotella-cloud`).
5. `[1.0.1]` **Direct camera and phone connections (PTP and MTP):** Direct USB import from cameras, iPhones, and Android phones alongside mounted DCIM volumes.
6. `[1.0.1]` **Colour-managed display output and RAW pipeline upgrades:** Arming `COMPOSITOR_OBSERVATIONS` and per-monitor ICC display probing on macOS, Windows, and Linux; full colour-managed RAW decode; pixel-scaled RAW memory reservations; and GPU preview kernel activation (`fotella-gpu`).
7. `[1.0.1]` **HEIC support and iOS Live Photo pairing:** Native HEIC/HEIF still decode (once the LGPL `libheif` licence gate is settled) and content-identifier UUID pairing with `.MOV` clips.
8. `[1.0.1]` **MCP server and local API layer for agentic interface support:** Wiring `fotella-agent` and `fotella-ai-core` into `fotella-app` and `fotella-ui` to expose a local MCP server and structured local API (with a user-reviewed proposal queue) so AI agents can search, inspect, tag, organize, and non-destructively edit the photo library.
9. `[1.0.1]` **Code signing, packaging, and platform parity polish:** Apple Developer ID signing and notarisation, Windows Authenticode signing, Linux Flatpak and floor-distro (Ubuntu 22.04) packaging, Windows Recycle Bin (`Delete to Trash`) parity, and Windows MSI `AllowSameVersionUpgrades`.

## Release and platform

- [ ] [1.0.1] CI on every push builds and runs the tests on Windows, macOS and Linux, with `cargo deny` as 16.5 states.
- [x] [1.0] Keep edits in `.fotella.ini`, Fotella's own per-folder store. Each save reads the current store, applies one record change, publishes durably, and leaves every other file untouched. Done 2026-10-31.
- [x] [1.0] A versioned, installable macOS artifact (an `.app` in a disk image) with the application and the RAW worker, ad-hoc signed (`codesign -s -`), verified at Round 5 (`ad8216e`: `ACCEPTANCE: PASS`, `RELEASE-SMOKE: PASS` S01-S12 on `macos-build-host`, `rawler` notices and `RAWLER-SOURCE-OFFER.txt` included).
- [ ] [1.0.1] Display probing in `crates/fotella-image/src/display.rs` for Windows and Linux and arming `COMPOSITOR_OBSERVATIONS` (currently sRGB fallback on all platforms).
- [x] [1.0] Windows desktop parity and artifact: `.msi` with static MSVC CRT (`ACCEPTANCE: PASS` including clippy, `RELEASE-SMOKE: PASS` S01-S12 on `sigmagamehostvm` at `ad8216e`).
- [x] [1.0] Linux desktop parity and artifacts: `.deb` and `.AppImage` with `tiny-skia` software-adapter fallback (`ACCEPTANCE: PASS`, `RELEASE-SMOKE: PASS` S01-S12 on `plex` Ubuntu 24.04 at `ad8216e`).
- [ ] [1.0.1] Distribution and parity polish: Developer ID, hardened runtime and notarisation on macOS; Authenticode on Windows; Linux Flatpak and Ubuntu 22.04 floor-distro packaging; Windows Recycle Bin (`Delete to Trash`) parity; Windows MSI `AllowSameVersionUpgrades`.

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

- [ ] [1.0.1] `A5` Submenus (absent).
- [ ] [1.0.1] `A6` Recent libraries and folders (absent).
- [ ] [1.0.1] `B2` Rubber-band selection (absent).
- [ ] [1.0.1] `B3` Drag and drop (absent).
- [ ] [1.0.1] `B5` Selected-photo visibility, sticky headers, and inertial scrolling (partial).
- [ ] [1.0.1] `B6` Wheel and pinch thumbnail sizing (partial; slider exists).
- [ ] [1.0.1] `B8` Edited badge and missing-sidecar warning (partial; grid renders edits through `render_edits`).
- [x] [1.0] `B9` Inline rename (`F2`, `File > Rename...`, Batch Rename) and caption editing.
- [x] [1.0] `C1` Star model (menu/toolbar). Keyboard ratings remain `[1.0.1]`.
- [ ] [1.0.1] `C2` Colour labels, flags, and pick/reject keys (absent; council authority).
- [x] [1.0] `C3` Batch Edit, Batch Rename, and Export Album with undo.
- [ ] [1.0.1] `C4` Visible library undo history (partial; undo and redo run with a status message).
- [x] [1.0] `C8` Picture Properties panel.
- [x] [1.0] `C9` Compare (`AB`, `AA`, `Hold Before`).
- [x] [1.0] `C10` Folder sorting and Date Filter range slider (further custom sort/group modes `[1.0.1]`).
- [ ] [1.0.1] `D1` Edit undo history with jump (absent).
- [x] [1.0] `D2` Crop tool with aspect presets.
- [x] [1.0] `D3` Straighten tool with auto-zoom.
- [x] [1.0] `D4` Before/after in edit view (`AB`, `AA`, `Hold Before`).
- [x] [1.0] `D5` Copy and paste adjustments and Batch Edit.
- [ ] [1.0.1] `D6` Histogram clipping warnings and channel toggles (partial; RGB histogram exists).
- [x] [1.0] `D7` Reset All.
- [ ] [1.0.1] `D8` Edit zoom and pan (partial).
- [ ] [1.0.1] `D9` Tuning keyboard shortcuts (absent).
- [ ] [1.0.1] `E1` Native application menu roles and Dock menu (unverified; council authority).
- [ ] [1.0.1] `E4` Distraction-free mode (partial; native full screen works).
- [ ] [1.0.1] `E5` Quick Look with Space (absent; council authority).
- [ ] [1.0.1] `E7` Touchpad gestures (absent).
- [x] [1.0] `E8a` Reduced motion (Settings).
- [ ] [1.0.1] `E8b` High contrast (absent).
- [ ] [1.0.1] `E8c` Text scaling (absent).
- [x] [1.0] `E8d` Follow system appearance (Settings).
- [ ] [1.0.1] `E9` Accessibility labels, roles, focus order, and visible focus rings (absent).
- [ ] [1.0.1] `F1` Non-blocking completion notices and activity list with one-click undo (absent).
- [x] [1.0] `F2` Cancellable operations (guided import and output jobs have cancellable progress).
- [ ] [1.0.1] `F3` Keep the window responsive during the initial library scan (partial; post-launch work is threaded and reports progress).
- [ ] [1.0.1] `F6` Explain the synchronous pre-window scan (partial; post-launch work reports progress).
- [x] [1.0] `F7` First-run Setup Wizard onboarding.
- [ ] [1.0.1] `F8` Bundled searchable help and release notes (absent).
- [ ] [1.0.1] `F9` Searchable settings and restore-all (partial; settings already share one file and panel).
- [x] [1.0] `F10` Live filesystem watching (`watcher_wiring`).
- [ ] [1.0.1] `G3` Cache location, size, and clear action (absent).
- [ ] [1.0.1] `G4` Measure large-library startup before choosing lazy loading or progress work (unverified).

Deferred by the council: `A8` command palette, `B7` hover preview, `C6` duplicate detection, `E6` multiple windows, and `E10` localization scaffolding. `E6` was unanimous; the other four received two votes to cut. Antigravity retained `B7` and cut only `E6` and `E10`.

Already shipped and not re-queued: `A4` toggle marks except Full Screen, `A7` contextual disabled reasons, `D10` saved indicator, `G1` backend records, and `G2` live memory budget and cache leases. `F5` stays partial: failures are stated in words and offer no action.

## Performance

- [x] [1.0] **CPU or GPU execution, user selectable** (Automatic, CPU, GPU in Settings).
- [x] [1.0] **A memory budget the user can raise or lower** (Settings).
- [x] [1.0] Settings persist across restarts in `settings.json` and are visible in one place.
- [x] [1.0] Per-node compute report listing whether each preview and export node ran on CPU or GPU (`fotella-gpu` kernels stay off in preview pending GPU memory accounting; activating GPU preview kernels is `[1.0.1]`).

Earlier measurement, for context: a cold pass over 1,127 photos takes about 2.0 s of wall time and 15.6 s of
user time with 9 workers, at 498 MB resident. Warm screen is about 96 ms. Cold `first_screen` did not reproduce
the figure originally claimed (622 ms against 275 to 294 ms), and that discrepancy is still unexplained.

## Engine and features

- [x] [1.0] Print and collage engine: PDF, raster, and system-printer spool (CUPS/GDI, unverified on physical hardware) for Single, Multi-Up, Contact Sheet, and Picture Collage, plus HTML Web Gallery (`Create > Web Page...`) and Poster (`Create > Make a Poster...`).
- [x] Tuning beyond exposure: fill light, highlights, shadows, colour temperature, and neutral colour picker are wired.
- [x] [1.0] Basic Fixes tools:
  - [x] Crop: interactive tool with aspect presets, Apply, Reset, and Cancel.
  - [x] Straighten: live slider with auto-zoom and reset.
  - [x] Auto contrast: `levels(black,white)` in linear light, from 0.5% luma percentiles; a no-op on an image that already spans its range.
  - [x] Auto colour: highlight-based (top 10 % by luminance) Bradford gains at half strength in linear light (`V6` parity pipeline), stored as an ordinary `neutralbalance`, gains clamped to [0.5, 2]; a no-op within 0.02 of neutral.
  - [x] Red eye, manual and automatic: dragged regions (up to 8) and automatic detection stored as `redeye(...)`.
  - [x] Retouch: non-destructive patch vectors under one `retouch(1;...)` key, placed in the original frame, rendered after red eye and before levels, flattened only at export (`docs/2026-10-20-retouch-op.md`).
  - [x] Text: height-scaled non-destructive text overlay.
  - [x] Flip Horizontal/Vertical (`Cmd+Shift+H`/`V`).
- [ ] [1.0.1] RAW decode with full colour management and pixel-scaled memory reservations (isolated linear-light RAW worker with startup handshake ships in 1.0).
- [ ] [1.0.1] Video playback (full decoder, audio, trim, transcoding, frame extraction, and paired `.MOV` motion for Live Photos).
- [ ] [1.0.1] Face recognition, local, with named faces feeding the People collection (YuNet + AuraFace-v1, gated on signed face-corpus consent).
- [x] [1.0] Albums as virtual groupings (create, delete, orphan-token recovery), feeding the Albums collection.
- [ ] [1.0.1] Places (GPS EXIF indexing and interactive map), feeding the Places collection.
- [ ] [1.0.1] Cloud drives.
- [ ] [1.0.1] HEIC still decode (pending LGPL `libheif` gate) and iOS Live Photo UUID pairing.
- [ ] [1.0.1] MCP server and local API layer (`fotella-agent` and `fotella-ai-core` wired into `fotella-app` and `fotella-ui` with a user-reviewed proposal queue).

## Device and folder import

Import brings photos in from mounted-volume DCIM folders (direct PTP/MTP connections are `[1.0.1]`).

- [x] [1.0] Device detection and a guided import flow (`Cmd+M`, toolbar Import button, `File > Import From...`): show the source, the shoot grouping and the count before anything is copied.
- [x] [1.0] Per-photo selection during import.
- [x] [1.0] A destination rule the user sets once and can override per import: a dated folder pattern plus a per-device subfolder.
- [x] [1.0] Content-based duplicate detection against the library (`Detect duplicates while importing`), by content rather than by filename.
- [x] [1.0] Optional erase from the source only after a verified copy, never by default.
- [x] [1.0] Cancellable progress that never leaves a half-imported, half-erased card.
- [x] [1.0] Update the library index from the imported files, with no second copy of the pixels.
- [x] [1.0] One-way legacy `.picasa.ini` courtesy read for metadata/filter seeding plus `File > Import Picasa Library...` (preview, apply, undo). Never a format Fotella writes.
- [ ] [1.0.1] Confirm the licence of the exact YuNet and AuraFace-v1 weights files at a pinned revision, at adoption. Narrowed 2026-10-27: the upstream licence files read MIT (YuNet model directory, copyright 2020 Shiqi Yu) and Apache-2.0 (AuraFace-v1), so no noncommercial term blocks it. Attaches to the 1.0.1 faces release. (Carried over; not import-specific.)

## Phase 0 carry-forward (2026-10-30)

- [ ] [1.0.1] Version 3 records (`V1`->`V3` straighten-before-final-crop semantics) read-only editing revisit if a user path needs editing a migrated record (`Lightbox::float()` and `Candidate` carrying `FinalCropStack`).
- [ ] [1.0.1] Dead-code cleanup: `with_fault` in `crates/fotella-app/src/edits.rs` and `no_fault` in `crates/fotella-app/src/sidecar.rs` (used only in tests).
- [x] Encoder contracts: preview and thumbnails encode with `LinearImage::to_srgb8` (direct sRGB transfer),
      while V2 and V3 export encode through the ICC transform in `fotella-export`.

## Known defects

- [ ] [1.0.1] Untested: whether the legacy app itself tolerates a Unix-ended sidecar. All three voters agreed this can wait.
- [ ] [1.0.1] Parity note, not a bug: a neutral Filtered B&W does not match the plain B&W (saturation 0) result, because Filtered B&W is linear-light Rec.709 and the legacy saturation kernel is gamma-encoded Rec.601. This stays true until the legacy tile migrates behind sidecar versioning.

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
- [x] Edit screen tabs and 36 Effects (`Tabs 1-3`: 12 effects; `Tab 4`: 12 effects; `Tab 5`: 12 effects), all with live preview tiles.
- [x] **Palette matches the legacy app** (Josh, 2026-10-17). The captures are pale grey with a blue selection, a muted
      blue strip and green primary actions. Shipped: `crates/fotella-ui/src/theme.rs` samples the captures
      (canvas `0xe2e2e2`, toolbar and rail `0xe8e8e8`, blue selection). The earlier sentence here saying
      fotella was still dark was stale and is corrected (2026-10-27).
- [x] **Icon buttons by default, text togglable** (Josh, 2026-10-17). The legacy app uses icons. A toolbar settings menu
      toggles the labels on.
- [x] **Filename captions off by default** (Josh, 2026-10-17), togglable in the same toolbar settings menu.
- [x] **Toolbar settings menu.** The home for the two toggles above, and for performance settings.
- [x] Folder rows carry their per-folder icon, per the capture.
- [x] Grid should not show file-name captions by default, per the capture.
- [x] Selecting a folder should scroll the grid to it, as the legacy app does, rather than filter to it.
- [x] Grid thumbnails render edits through `render_edits`; the thumbnail is dropped when the photo is left, and `loader.rs` says rendered thumbnails are never cached.
- [x] The label on a stripped export does not mention the colour profile was kept.
- [x] Opening `fotella-exports` itself as a library root nests another export directory inside it.
- [x] A metadata-read failure under Keep leaves an empty export directory behind.
- [x] [1.0] Straighten with auto-zoom and `V1`->`V3` straighten-before-crop promotion shipped in v1.0.0 (`V3` interactive re-editing remains `[1.0.1]`).
