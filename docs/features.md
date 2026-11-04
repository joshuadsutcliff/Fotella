# Fotella features

Fotella is pre-1.0. The version is 0.1.0 and there is no installable release. Every claim below cites where it is supported: crate source, a named test with its file and line, and a document where one exists. Claims that could not be traced to such support were left out. Line numbers refer to the tree at the time of writing and will drift.

Where a claim rests on code and a document without a named test, or on generic tests, the Support line says so.

## What works today

### Library and catalogue

- **Scan in place, SQLite index.** A folder tree is scanned where it lies and indexed in SQLite, honouring exclusions.
  Support: `crates/fotella-catalog/src/scan.rs`, `crates/fotella-catalog/src/index.rs`; test `crates/fotella-catalog/tests/catalog.rs:182` `scanner_indexes_photos_in_place_and_honours_exclusions`.
- **Library window.** A menu bar, a toolbar, a folder list, a folder-grouped thumbnail grid, a search field that narrows the grid, and a status bar.
  Support: `crates/fotella-ui/src/gallery/shell.rs`; layout spec `docs/2026-10-17-legacy-ui-layout-spec.md`; search input `crates/fotella-ui/src/gallery/shell.rs:694` (`on_input(Message::Search)`), tests `crates/fotella-ui/src/gallery.rs:7101` (a search narrows the grid) and `:10852`.
- **Delete moves to the system Trash, and Undo Delete puts it back (macOS only).** On Linux and Windows this build refuses Delete with the reason, and never unlinks the file.
  Support: `crates/fotella-ui/src/gallery/desk.rs:105` and the test at `desk.rs:295` (the real desk moves a file into the system Trash); dialog and undo tests `crates/fotella-ui/src/gallery.rs:10701-10773`; the off-macOS refusal `crates/fotella-ui/src/gallery/commands.rs:402` and test `gallery.rs:10496-10501`.
- **Thumbnail size.** A slider in the toolbar and a View menu item set the thumbnail size.
  Support: code only, `crates/fotella-ui/src/gallery/shell.rs:1172` ("Zoom: thumbnail size") and `shell.rs:465` ("Small Thumbnails"). No named test.
- **Placeholder controls.** Interface controls with no engine behind them are drawn disabled, with the reason on hover. The library window shows several, including Play, Collage, Movie, Star, Save, Share and Sync to Web.
  Support: `crates/fotella-ui/src/gallery.rs:5945-5965` (each carries the reason it is disabled); `crates/fotella-ui/src/gallery/shell.rs:1165` (one example).

### Editing

Edits are stored as data in per-folder sidecars and are non-destructive.
Support: `crates/fotella-edit/src/sidecar.rs`, `crates/fotella-app/src/edits.rs`; test `crates/fotella-app/src/edits.rs:910` `an_edit_and_its_undo_survive_a_fresh_store_and_leave_other_files_untouched`; review `docs/reviews/2026-10-16-criterion-1-real-sidecar.md`.

**History**

- **Undo and redo survive a restart.**
  Support: `crates/fotella-edit/tests/edit.rs:419` `undo_survives_a_persist_drop_reload_cycle` and `:616` `redo_survives_a_persist_drop_reload_cycle`; review `docs/reviews/2026-10-30-phase0-persistence.md`.

**Fixes and geometry** (operations in `crates/fotella-edit/src/op.rs` and `render.rs`; interface in `crates/fotella-ui/src/gallery.rs`)

- **Crop.** Tests `crates/fotella-edit/tests/edit.rs:743`; `crates/fotella-ui/src/gallery.rs:8366` `crop_apply_is_one_edit_cancel_is_none_and_reset_removes_the_crop`.
- **Straighten.** Tests `crates/fotella-edit/tests/edit.rs:772`; `gallery.rs:8434`.
- **Rotate.** Test `crates/fotella-edit/tests/edit.rs:705`.
- **Manual red eye.** Test `crates/fotella-edit/tests/basicfixes.rs:403`.
- **Retouch.** Test `crates/fotella-edit/tests/retouch.rs:186`; doc `docs/2026-10-20-retouch-op.md`.
- **Auto contrast.** Test `crates/fotella-edit/tests/basicfixes.rs:111` `auto_levels_stretches_a_low_contrast_ramp_to_the_full_range`.
- **Auto colour.** Test `crates/fotella-edit/tests/basicfixes.rs:276` `auto_color_neutralises_a_blue_cast_within_two_code_values`.
- **Neutral colour picker.** Test `crates/fotella-ui/src/gallery.rs:8132`.

**Tuning**

- **Exposure.** Test `crates/fotella-edit/tests/render_version.rs:395` `v2_exposure_matches_float_kernel`.
- **Fill light, highlights, shadows and colour temperature.** Covered by the generic neutral-operation tests, `crates/fotella-edit/tests/round11.rs:90` and `:103`. There is no test specific to each.

**Effects** (tiles in `crates/fotella-ui/src/gallery.rs:168-242`)

- **Black and white, sepia and tint.** Black and white is saturation 0.
  Support: `crates/fotella-edit/src/render.rs:310` (saturation), `:357` (sepia), `:358` (tint); generic tests `crates/fotella-edit/tests/round11.rs:103`; the README screenshots `edit.png` and `edit-sepia.png` show black and white and sepia applied in the running build.
- **Filtered black and white.** Test `crates/fotella-edit/tests/round11.rs:165`.
- **Focal black and white.** Tests `round11.rs:206`; `crates/fotella-ui/src/gallery.rs:7597` `focal_bw_bands_meet_without_a_seam`.
- **Graduated tint.** Test `round11.rs:358`.
- **Soft focus.** Test `round11.rs:250`.
- **Glow.** Test `round11.rs:297`.
- **Film grain.** Test `crates/fotella-edit/tests/increment6_float_reference.rs:405`.

**Edit view**

- **The photo keeps its size while a slider is held** (fixed at commit 4d5eb55).
  Support: `crates/fotella-ui/src/gallery.rs:124` `stage_fit`; tests `gallery.rs:9124` `stage_fit_shows_a_drag_frame_at_the_settled_frames_size`, `:9133` `stage_fit_sizes_a_settled_frame_as_before`, `:9160` `stage_fit_leaves_a_photo_smaller_than_the_room_unchanged`.

### Export

- **JPEG or PNG from the edited photo.**
  Support: `crates/fotella-export/src/lib.rs:59`; tests `lib.rs:2294` `png_decodes_to_the_exact_exported_pixels` and `:2576` `jpeg_writes_a_decodable_rgb_image`.
- **The embedded output profile describes the pixels written.**
  Support: tests `crates/fotella-export/src/lib.rs:2668` `export_profile_describes_transformed_pixels` and `:2490`; review `docs/reviews/2026-10-17-round7-icc-iptc-and-durable-strip-marks.md`.
- **Metadata.** A File menu toggle, "Keep Metadata on Export", is on by default. A per-photo command, "Mark to Strip Metadata", overrides it for that photo. Kept metadata carries EXIF, XMP and IPTC together. There is no export dialog.
  Support: `crates/fotella-ui/src/gallery/shell.rs:420`, `crates/fotella-ui/src/gallery.rs:1532`, `crates/fotella-ui/src/gallery/commands.rs:237`, `crates/fotella-export/src/lib.rs:73-80`; tests `lib.rs:2311` `carries_known_exif_and_xmp_bytes_into_both_formats` and `:2394` `strip_embeds_the_output_profile_and_omits_exif_xmp_and_iptc`.
- **Export Album** writes every photo in one pass and reports each file.
  Support: `crates/fotella-ui/src/edit.rs:86`; test `edit.rs:817` `album_export_keeps_going_past_failures_and_passes_each_choice`.

### Decode and colour

- **JPEG, PNG and TIFF decode.**
  Support: `crates/fotella-image/src/decode.rs`; tests `crates/fotella-image/tests/tiff_family.rs:41` and `:69`.
- **Untagged files are treated as sRGB**, and the assumption is recorded.
  Support: `crates/fotella-image/src/colour.rs:822` `no_profile_falls_back_to_srgb_and_records_the_assumption`.
- **Embedded ICC profiles are honoured.**
  Support: code and build report only, `crates/fotella-image/src/colour.rs`, `docs/build-reports/2026-10-23-increment8-managed-display.md`. No named test.

### RAW

- **Isolated worker.** RAW files decode in a separate `fotella-raw-worker` process with a 30 second timeout and a memory ceiling.
  Support: `crates/fotella-image/src/raw/isolated.rs`, `crates/fotella-image/src/bin/fotella-raw-worker.rs`; tests `crates/fotella-image/tests/raw_worker.rs:311` `worker_timeout_is_enforced`, `:327` `worker_memory_ceiling_is_enforced`, `:248` `worker_death_is_reported_as_decode_error`.
- **Develop in float linear light.** Levels, white balance and the camera matrix are applied in floating-point linear light.
  Support: `crates/fotella-image/src/raw/develop.rs`; tests `crates/fotella-image/tests/raw_worker.rs:166` `real_dng_decodes_with_levels_wb_and_matrix`, `crates/fotella-edit/tests/raw_develop.rs:188`; build report `docs/build-reports/2026-10-21-increment6-float-port.md`.
- **Open item.** Full colour-managed RAW decode is still open (`docs/TODO.md:130`).
- **Licence note.** The RAW engine, rawler, is LGPL-2.1. It is linked only into `fotella-raw-worker`, behind the off-by-default `rawler` feature of `fotella-image`; the `fotella` executable does not link it.
  Support: harness check licence-scope, PASS on Linux (`docs/reviews/2026-11-01-lan-linux-leg.md:110`) and Windows (`docs/reviews/2026-11-01-lan-windows-leg.md:82`); `deny.toml`; `docs/licence-gates.md`.

### Thumbnails

- **Worker threads.** Thumbnails are generated on worker threads.
  Support: `crates/fotella-thumb/src/pool.rs:90`.
- **Packed cache.** The on-disk cache is keyed by path, modification time and size, so an unchanged rescan regenerates nothing and a changed file misses.
  Support: `crates/fotella-thumb/src/gen.rs:50-61`; tests `crates/fotella-thumb/tests/pipeline.rs:37` `second_run_is_all_hits_and_regenerates_nothing` and `:115` `changed_mtime_misses_and_regenerates`.

### Settings

- **Decode thread count applies without a restart.**
  Support: `crates/fotella-ui/src/gallery.rs:1945-1953`; test `gallery.rs:7151`.
- **The thumbnail cache's memory budget applies without a restart.**
  Support: `crates/fotella-app/src/thumbs.rs:262`; test `thumbs.rs:706` `the_budget_caps_the_cache_and_a_live_change_evicts_to_fit`.

### Compute

- **CPU for editing, previews and thumbnails.** Edit, preview and thumbnail operations run on the CPU. The application opens a GPU device only for a display lookup table, which is armed on a colour-managed display.
  Support: `crates/fotella-app/src/main.rs:209-217`, `crates/fotella-ui/src/display.rs:24-33`. User-selectable CPU or GPU execution is planned (`docs/TODO.md:103`, `:106`).

## Platforms

- **macOS** is the daily development path, and the screenshots in the README were taken there. No macOS leg of record with suite counts is cited here; the macOS hardware tests are in `docs/reviews/2026-10-31-macos-hardware-tests.md`.
- **Linux:** the workspace test suite and clippy pass on a headless Ubuntu 24.04 VM on the homelab (79 targets, 789 passed, 0 failed, 11 ignored on the 2026-11-01 leg). The GUI was not launched there because the VM has no display server, so the Linux GUI is unverified. Support: `docs/reviews/2026-11-01-lan-linux-leg.md`.
- **Windows:** workspace suite passes on the homelab host; GUI unverified. The host is a Windows Server 2022 VM. In round r4 the suite ran 79 targets, 775 passed, 0 failed, 11 ignored. Clippy fails on Windows with 18 `result_large_err` errors in `fotella-thumb`; this is open. Every window attempt was headless and ended in a surface panic, so no window has been seen on Windows. Support: `docs/reviews/2026-11-01-lan-windows-leg.md`.
- **Hosted CI:** `.github/workflows/ci.yml` defines jobs for three operating systems, is triggered manually only, and has no green hosted run on record. The LAN legs above are the verification of record. Support: `docs/decisions/2026-11-01-lan-verification-of-record.md`.

The three platforms are not at parity.

## Not built yet

- No dark or OLED theme.
- No albums, stars, keywords or quick tags.
- No video playback. The video crate defines the frame format and frame capture only; there is no decoder.
- No face recognition, maps or places, cloud drives, collages or printing.
- No device import.
- No user choice between CPU and GPU execution. See Compute above.
- The optional AI layer is off by default and runs no model. It and a read-only MCP server exist as libraries and are not wired into the application: `crates/fotella-app` and `crates/fotella-ui` have no `fotella-agent` dependency in their `Cargo.toml`.
- Many interface controls have no engine behind them yet. They are drawn disabled, with the reason on hover.

## Planned for 1.0

Each item carries its line in `docs/TODO.md`.

- A macOS application bundle in a disk image, ad-hoc signed, with the RAW worker (`docs/TODO.md:13`).
- CI on every push on three operating systems, with `cargo deny` (`docs/TODO.md:11`).
- Device and folder import with shoot grouping, content-based duplicate detection, erase only after a verified copy, and cancellable progress (`docs/TODO.md:142-149`).
- Colour-managed RAW decode (`docs/TODO.md:130`).
- Albums as virtual groupings (`docs/TODO.md:133`).
- Star model and keyboard ratings (`docs/TODO.md:61`).
- Inline rename and caption editing (`docs/TODO.md:60`).
- Accessibility: reduced motion, high contrast, text scaling, follow system appearance, and labels, roles and focus order (`docs/TODO.md:81-85`).
- User-selectable CPU or GPU execution, and an honest report of which operations ran where (`docs/TODO.md:103`, `:106`).
- Cancellable operations, and a responsive window during the initial scan (`docs/TODO.md:87-88`).

## Planned for 1.0.1

Required by Josh on 2026-11-03: iOS Live Photos, presented as a short video, a stream of frames, or both.

**What a Live Photo is on disk.** A still (HEIC or JPEG) in the camera roll, paired with a QuickTime `.MOV` holding roughly three seconds of motion and sound. The two share a base file name in DCIM and are linked by Apple's content identifier, a UUID written into each file's maker note. The shared name alone is not a reliable link, because names are reused; the identifier is what proves the pair.

**Why a Live Photo shows nothing today.** Both halves are refused for decode, for two different reasons.

- The still is HEIC, which is recognised and not decoded. The HEIC gate in `docs/licence-gates.md` lists the licence as unverified, with `libheif` carrying LGPL terms, and `heic*` is absent from `Cargo.lock`. The owner of that gate is Phase 7.
- The `.MOV` is video, and `crates/fotella-video/src/lib.rs` states that a decoder, playback, audio, trim, transcoding and export are not in the crate yet. Video is scoped to Phase 6B at 1.1.
- Capability is keyed to the extension rather than the detected kind, so a recognised-but-undecodable file currently produces no reason a consumer reads.

So the pair is not half-working today. Neither half displays, and nothing groups them.

**Prerequisites, in order.**

1. HEIC decode, with the licence gate in `docs/licence-gates.md` settled. Without it the still does not display and the feature has no anchor image.
2. A frame and video decoder for the paired `.MOV`. Note that all three presentations Josh named need this: a short video needs playback, and a stream of frames needs frames extracted from the movie. There is no presentation of the motion that avoids decoding it.
3. Pairing by content identifier, with the base name as a hint only, so a reused name cannot attach the wrong movie to a still.
4. A presentation decision, and a statement of what a user sees when the pair is incomplete, which is common: a still whose movie was deleted, or a movie whose still was converted.

**The minimum that could ship at 1.0.1** is the still displayed and the pair recognised and grouped, with the motion indicated and not playable. That is reachable once item 1 lands. The full goal needs item 2, which is the phase 6B video stack.

**Scheduling note.** The 1.0.1 release is currently the packaging release only: Developer ID signing, notarisation, Authenticode and Flatpak, all of which are low risk because they add no runtime surface. Live Photos makes it a media increment and makes it depend on Phase 6B, which the plan scopes to 1.1. Either Live Photos moves to 1.1 and 1.0.1 stays packaging-only, or the video decoder is pulled forward into 1.0.1. This is recorded as an open scheduling decision rather than assumed.

[claude-code 2026-11-03]
