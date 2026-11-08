# Fotella 1.0 Hostile Pre-Mortem and Picasa 3.9 Parity Audit (Argon)

- **Date:** 2026-11-07
- **Target commit:** `08b7d96cc09d1a36b31233e5813b0e0254187e41`
- **Reviewer:** Antigravity (Argon)
- **Verification source:** `/Users/josh/.hermes/cache/scratch/fotella-1p0/premortem/verify.log`

---

## 1. Verification Result

Quoted directly from `/Users/josh/.hermes/cache/scratch/fotella-1p0/premortem/verify.log` (started `2026-11-07 20:42:42`, finished `2026-11-07 21:02:48` with `PREMORTEM_VERIFY_DONE` at line 4457):

- **App and worker build (`scripts/build-app.sh`):**
  ```text
  built: /Users/josh/.hermes/cache/scratch/fotella-1p0/target-p7/debug/fotella
  built: /Users/josh/.hermes/cache/scratch/fotella-1p0/target-p7/debug/fotella-raw-worker
  BUILD_EXIT=0
  ```
- **Default workspace test run (`cargo test --workspace --no-fail-fast`):**
  - Exit status: `WORKSPACE_TEST_EXIT=0`
  - Summed across all 55 binary test targets and 20 doc-test targets in step 2: **1,833 passed** (1,828 unit/integration tests + 5 doc-tests), **0 failed**, **47 ignored**.
- **Ignored test run (`cargo test --workspace -- --ignored --no-fail-fast`):**
  - Exit status: `IGNORED_TEST_EXIT=101` (7 targets failed)
  - Summed across the 47 ignored tests in step 3: **7 passed**, **40 failed**, **0 ignored**.
  - Passing ignored tests (7): `thumb_bench::thumb_bench` (`fotella-app`), `display_patch_set_matches_monitor_transform` (`fotella-app --test display_e2e`), `zero_arg_empty_library` and `single_file_focuses_named_photo` (`fotella-app --test launch_gates`), `exfat_publish_succeeds_or_is_typed` (`fotella-core --test publisher`), `publish_faults::p6g_validation_read_cost` (`fotella-export`), and `measure_isolation_cost` (`fotella-image --test raw_worker`).
- **Combined sum across every `test result:` line in `verify.log` (steps 2 and 3 combined):**
  ```text
  passed=1840 failed=40 ignored=47 (summed over every test result line)
  ```
- **Literal `#[test]` attribute declarations in `crates/`:**
  ```text
  declarations=1800
  ```
  *(The 75-case gap between 1,800 literal `#[test]` attributes and 1,875 compiled unit/integration test cases comes from macro-generated test functions: 16 in `crates/fotella-image/tests/raw_corpus_rows.rs:41-58`, 9 in `crates/fotella-app/src/raw.rs:444-454`, and shared `#[path]` test modules such as `peak_rss::tests` compiled into multiple targets.)*
- **All 40 failing tests in the `--ignored` run:**
  1. `crates/fotella-edit/tests/increment6_float_reference.rs:1024`: `unported_v2_op_returns_not_in_render_version` panics unconditionally with `"no unported v2 op exists to exercise"`. Every `Op` variant has been ported to V2 (`crates/fotella-edit/src/render.rs:837-865`), making this public-API test permanently dead code that fails whenever `--ignored` is run.
  2. `crates/fotella-app/src/raw.rs:393,436` (10 failures, missing `FOTELLA_RAW_CORPUS` env var): `raw::tests::corpus_raw_families_map_to_the_isolated_worker`, `raw::tests::corpus_vendor_fujifilm_maps_to_the_isolated_worker`, `raw::tests::corpus_vendor_google_maps_to_the_isolated_worker`, `raw::tests::corpus_vendor_nikon_maps_to_the_isolated_worker`, `raw::tests::corpus_vendor_olympus_maps_to_the_isolated_worker`, `raw::tests::corpus_vendor_om_system_maps_to_the_isolated_worker`, `raw::tests::corpus_vendor_panasonic_maps_to_the_isolated_worker`, `raw::tests::corpus_vendor_pentax_maps_to_the_isolated_worker`, `raw::tests::corpus_vendor_sigma_maps_to_the_isolated_worker`, `raw::tests::corpus_vendor_sony_maps_to_the_isolated_worker`.
  3. `crates/fotella-app/tests/phase0_integrity_e2e.rs:530` (4 failures, missing `FOTELLA_RAW_CORPUS` env var): `row_0_4_dng_edit_restart_reopen_v2_editable_and_export`, `row_0_4_preview_to_export_pixel_check_dng`, `row_0_4_preview_to_export_pixel_check_raf`, `row_0_4_raf_edit_restart_reopen_v2_editable_and_export`.
  4. `crates/fotella-image/tests/raw_corpus_rows.rs:28` (16 failures, missing `FOTELLA_RAW_CORPUS` env var): `cr3_body_canon_eos_250d`, `cr3_body_canon_eos_90d`, `cr3_body_canon_eos_m50`, `cr3_body_canon_eos_m6_mark_ii`, `cr3_body_canon_eos_r`, `cr3_body_canon_eos_r10`, `cr3_body_canon_eos_r100`, `cr3_body_canon_eos_r5`, `cr3_body_canon_eos_r50`, `cr3_body_canon_eos_r5_mark_ii`, `cr3_body_canon_eos_r6`, `cr3_body_canon_eos_r6_mark_ii`, `cr3_body_canon_eos_r7`, `cr3_body_canon_eos_r8`, `cr3_body_canon_eos_rebel_sl3`, `cr3_body_canon_eos_rp`.
  5. `crates/fotella-image/tests/raw_worker.rs:296,318` (6 failures, missing `FOTELLA_RAW_CORPUS` / `FOTELLA_RAW_FULLFRAME` env vars): `arw_measured_reservation_admits_worker_decode`, `full_frame_cr3_measured_reservation_admits_worker_decode`, `nef_measured_reservation_admits_worker_decode`, `orf_measured_reservation_admits_worker_decode`, `pef_measured_reservation_admits_worker_decode`, `rw2_measured_reservation_admits_worker_decode`.
  6. `crates/fotella-print/tests/pdf_conformance.rs:998` (2 failures, missing `FOTELLA_ORACLE_PYTHON` env var): `oracle_control_passes_and_the_three_negatives_fail_through_the_real_writer`, `oracle_every_page_of_a_multi_page_document_passes`.
  7. `crates/fotella-print/tests/unix_spool.rs:388` (1 failure, missing `FOTELLA_CUPS_QUEUE` env var): `live_cups_submission_and_lookup`.
- **Contradictions with repository prose counts:**
  - `README.md:50` claims `"14 crates; 471 passing tests"` and `README.md:64-79` lists only 14 crates, omitting `fotella-core`, `fotella-gpu`, `fotella-print`, `fotella-video`, `fotella-ai-core`, and `fotella-agent`. The workspace (`Cargo.toml:3-24`) has **20 crates** and **1,833 passing tests** (plus 47 ignored).
  - `docs/TODO.md:5` claims `"Workspace state: 14 crates, 577 passing tests (12 ignored), 0 clippy warnings."` Both crate count and test counts are stale by more than 1,250 tests.

---

## 2. Question 1: What Is Broken, Half-Wired, or Unsafe

Every finding below was verified directly in the source tree at `08b7d96`.

### 2.1 Subsystem Reachability Audit (10 of 20 Workspace Crates Unreachable from the App)

#### Finding 1: Six workspace crates are 4-line empty stubs with `version = "1.0.0"`
- **Severity:** **Blocker** (for any 1.0 claim covering faces, geotagging, FEN, cloud, or AI) / **High** (packaging honesty)
- **Citations:**
  - `crates/fotella-faces/src/lib.rs:1` (`//! fotella-faces is not implemented yet.`)
  - `crates/fotella-geo/src/lib.rs:1` (`//! fotella-geo is not implemented yet.`)
  - `crates/fotella-fen/src/lib.rs:1` (`//! fotella-fen is not implemented yet.`)
  - `crates/fotella-cloud/src/lib.rs:1` (`//! fotella-cloud is not implemented yet.`)
  - `crates/fotella-ai-local/src/lib.rs:1` (`//! fotella-ai-local is not implemented yet.`)
  - `crates/fotella-ai-cloud/src/lib.rs:1` (`//! fotella-ai-cloud is not implemented yet.`)
- **Command:** `head -n 5 crates/fotella-faces/src/lib.rs crates/fotella-geo/src/lib.rs crates/fotella-fen/src/lib.rs crates/fotella-cloud/src/lib.rs crates/fotella-ai-local/src/lib.rs crates/fotella-ai-cloud/src/lib.rs`
- **Detail:** All six crates carry `version = "1.0.0"` in their `Cargo.toml` manifests (`Cargo.toml:27`) while containing zero types, zero functions, and zero tests.

#### Finding 2: Four non-empty crates (`fotella-legacy`, `fotella-video`, `fotella-ai-core`, `fotella-agent`) are completely unwired from `fotella-app` and `fotella-ui`
- **Severity:** **Blocker**
- **Citations:**
  - `crates/fotella-app/Cargo.toml:12-21` (depends only on `fotella-catalog`, `fotella-core`, `fotella-edit`, `fotella-export`, `fotella-gpu`, `fotella-image`, `fotella-print`, `fotella-thumb`, `fotella-ui`)
  - `crates/fotella-ui/Cargo.toml:8-12` (depends only on `fotella-core`, `fotella-edit`, `fotella-image`, `fotella-print`)
  - `crates/fotella-legacy/src/lib.rs:767` (`PmpDatabase::open_dir` has zero callers outside `fotella-legacy` unit tests)
  - `crates/fotella-video/src/lib.rs:17-29` (`VideoFrame`, `FrameQueue`, and `capture_still` have zero callers outside `fotella-video` tests, and lines 17-18 state: `"This crate does not decode container files or compressed bitstreams, and it does not play audio."`)
  - `crates/fotella-ai-core/src/lib.rs:1-20` (used only by `fotella-agent`, never by `fotella-app` or `fotella-ui`)
  - `crates/fotella-agent/src/main.rs:1-58` (standalone MCP stdio server binary; `scripts/build-app.sh` does not even build or bundle `fotella-agent`, and `fotella-app` has no UI or IPC to review or confirm `ProposalQueue` items)
- **Command:** `rg 'fotella_(legacy|video|ai_core|agent)' crates/fotella-app crates/fotella-ui`
- **Detail:** These crates pass their isolated unit tests (`fotella-legacy`: 6, `fotella-video`: 7, `fotella-ai-core`: 5, `fotella-agent`: 10), creating test-count inflation while contributing zero functionality to the shipped `fotella` binary.

#### Finding 3: Filesystem watcher (`WatchService` / `notify`) is built and tested in `fotella-catalog` and `AppLibrary`, but never started by `fotella-app`
- **Severity:** **High**
- **Citations:**
  - `crates/fotella-app/src/library.rs:7-8` (`"The window reaches this seam through library_ui; it does not start the watcher yet."`)
  - `crates/fotella-app/src/library.rs:245` (`pub fn start_watch(&mut self)`)
  - `crates/fotella-app/src/library.rs:273` (`pub fn apply_watch_event(&mut self, event: WatchEvent)`)
  - `crates/fotella-app/src/library_ui.rs:1-740` (zero calls to `start_watch`, `receive_watch_event`, or `apply_watch_event`)
- **Command:** `rg -n 'start_watch|receive_watch_event|apply_watch_event' crates/fotella-app/src/`
- **Detail:** 77 tests in `crates/fotella-catalog/tests/watch_and_device.rs` and 1 test in `crates/fotella-app/tests/import_crash_resume.rs:923` (`library_consumes_watcher_events_and_discovers_devices`) pass against `AppLibrary::start_watch`, yet the running application never starts the watcher or polls watch events. Files added, renamed, or deleted on disk while Fotella is open are invisible until a manual rescan or restart, and hot-plugged camera cards are never auto-detected.

#### Finding 4: GPU compute (`fotella-gpu`) is opened at startup but hardcoded off in preview, export, and thumbnails
- **Severity:** **High**
- **Citations:**
  - `crates/fotella-app/src/main.rs:360` (`fotella_gpu::GpuContext::new()`)
  - `crates/fotella-ui/src/gallery.rs:6778-6785` (`let no_gpu = format!("the application's GPU device ({}) is open, but the version 2 preview runs no GPU kernels until their GPU memory is accounted for", gpu.adapter_info().name);`)
  - `crates/fotella-ui/src/gallery.rs:6809` (`gpu: Err(&no_gpu)`)
  - `crates/fotella-app/src/edits.rs:307` and `crates/fotella-app/src/edits.rs:414` (`gpu: Err("export runs the canonical CPU kernels")`)
  - `crates/fotella-core/src/performance.rs:364` (reports that thumbnail decode and scaling have no GPU backend)
- **Command:** `rg -n 'runs no GPU kernels|export runs the canonical CPU kernels' crates/`
- **Detail:** `fotella-gpu` compiles WGSL compute shaders and passes 18 tests, and `fotella-app` opens a `wgpu` device on launch, but every render path in the application unconditionally passes `Err(...)` for the GPU context. Every edit preview, export, print, and thumbnail runs on the CPU.

#### Finding 5: Wide-gamut display colour management is compiled out of reach via an empty `COMPOSITOR_OBSERVATIONS` constant
- **Severity:** **High**
- **Citations:**
  - `crates/fotella-image/src/display.rs:347-351` (`pub const COMPOSITOR_OBSERVATIONS: &[CompositorObservation] = &[];`)
  - `crates/fotella-image/src/display.rs:356-365` (`covering()` searches `COMPOSITOR_OBSERVATIONS` and always returns `None`, forcing `resolve_with()` at line 363 to return `DisplayTarget::SrgbFallback` on every OS and monitor)
  - `crates/fotella-ui/src/gallery/shell.rs:784` (`View > Use Color Management` menu item hardcoded to `None` with `"Display colour management is not built yet"`)
- **Command:** `rg -n 'COMPOSITOR_OBSERVATIONS' crates/fotella-image/src/display.rs`
- **Detail:** Even though `fotella-image` implements ICC profile parsing, monitor profile lookup on macOS, and display transforms, the gate table `COMPOSITOR_OBSERVATIONS` is empty (`&[]`). As a result, `DisplayTarget::Managed` is dead code in production builds, and Display P3 Macs always receive clamped sRGB fallback output.

#### Finding 6: Legacy `.picasa.ini` courtesy metadata seeding is disabled in production
- **Severity:** **High**
- **Citations:**
  - `crates/fotella-app/src/main.rs:316-327` (`SidecarMetadata::new(meta_index, None)`)
  - `crates/fotella-app/src/library_ui.rs:655-658` (`SidecarMetadata::new(Arc::clone(&self.index), None)`)
  - `crates/fotella-catalog/src/authority.rs:148-174` (courtesy reader logic only runs when `courtesy_file_name` is `Some(...)`)
- **Command:** `rg -n 'SidecarMetadata::new' crates/fotella-app/src/`
- **Detail:** Integration tests pass `Some(".picasa.ini")` to `SidecarMetadata::new`, proving the parser works, but both production constructors in `fotella-app` pass `None` (`"The production binary passes None for the courtesy filename"`). A Picasa 3.9 user opening an existing photo library loses all `.picasa.ini` stars, captions, and keywords unless they also had a pre-rename `.fotella.ini`.

---

### 2.2 Broken Paths, Memory Refusals, and Functional Traps in Wired Code

#### Finding 7: RAW photos cannot be printed or used in collages at all (`probe_source_file` and `compose.rs` reject all RAWs)
- **Severity:** **Blocker**
- **Citations:**
  - `crates/fotella-app/src/output_worker.rs:887-895` (`capture_source` calls `fotella_image::probe_source_file(path)`)
  - `crates/fotella-print/src/compose.rs:468-477` (`probe_sources` calls `probe_source_file(&src.path)`)
  - `crates/fotella-print/src/compose.rs:1067-1071` (`render_source` calls `decode_source_file_admitted(&src.path, self.permit)` and `.raster().ok_or_else(|| decode_error(&src.path, "not an encoded raster"))?`)
  - `crates/fotella-image/src/source.rs:740-756` (`family_of` maps only `ImageFormat::Jpeg`, `Png`, `Tiff`, and `WebP`; everything else returns `"the decoder contract enables JPEG, PNG, TIFF and WebP only"`)
- **Command:** `sed -n '740,756p' crates/fotella-image/src/source.rs && sed -n '1065,1073p' crates/fotella-print/src/compose.rs`
- **Detail:** Camera RAW files are decoded in `fotella-app` via the isolated `fotella-raw-worker` (`crates/fotella-app/src/raw.rs`), NOT via `fotella_image::probe_source_file` or `decode_source_file_admitted`. When a user selects any RAW photo (CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2, PEF) and clicks Print or Picture Collage, `output_worker::capture_source` calls `probe_source_file(path)`, which either fails immediately with `"the decoder contract enables JPEG, PNG, TIFF and WebP only"` or, for TIFF-container RAWs like DNG/CR2/NEF/ARW/PEF, misidentifies the file as a TIFF and fails inside `image::codecs::tiff` on compressed RAW CFA strips. Worse, lines `output_worker.rs:892` and `compose.rs:474` contain dead checks `if facts.family == SourceFamily::Raw` that `probe_source_file` can never return, and `compose.rs:1069` explicitly rejects `SourcePixels::LinearRaw` with `"not an encoded raster"`.

#### Finding 8: V1 export and print memory multiplier (68x to 80x RGBA8, no cache eviction, no tiling) refuses normal high-megapixel JPEGs on 8 GB and 16 GB machines
- **Severity:** **Blocker**
- **Citations:**
  - `crates/fotella-app/src/edits.rs:623-636` (`export_reported` holds `_decode_lease` = `4 * W * H` bytes while calling `apply_v1_export_governed`)
  - `crates/fotella-edit/src/render.rs:212-238` (`V1_EXPORT_WORKING_MULTIPLIER = 16`, so `apply_v1_export_governed` requests `64 * W * H` bytes in a single `governor.try_acquire(lease_bytes)` call without calling `governor.relieve_pressure()`)
  - `crates/fotella-print/src/compose.rs:527-535` and `crates/fotella-print/src/compose.rs:1121-1136` (`v1_source_plan` and `render_v1` hold `v1_export_lease_bytes` = `64 * W * H` plus `linear_image_bytes` = `16 * W * H` simultaneously = **80 bytes per pixel**, capped at 3/4 of the memory budget by `plan_document` at `compose.rs:342`)
  - `crates/fotella-core/src/performance.rs:393-410` (`default_memory_budget_mb` defaults to 1/8 of system RAM: 1,024 MiB on an 8 GB Mac, 2,048 MiB on a 16 GB Mac)
- **Command:** `sed -n '212,240p' crates/fotella-edit/src/render.rs`
- **Detail:** Every standard JPEG, PNG, TIFF, and WebP photo uses a V1 `EditStack` unless the user combines Crop and Straighten to trigger V3 migration. Because V1 export demands `68 * W * H` bytes (`4 * W * H` decode + `64 * W * H` working) in one contiguous reservation and never calls `relieve_pressure()` to evict cached thumbnails or stage previews:
  - On an **8 GB machine** (1,024 MiB budget, minus up to 256 MiB retained thumbnails and stage previews), exporting a V1 JPEG fails above **11.8 to 15.7 MP**, and printing a V1 JPEG fails above **10.0 MP** (`768 MiB / 80 bytes/px = 10.06 MP`). That rejects standard 12 MP iPhone photos on print and 24 MP camera JPEGs on both export and print.
  - On a **16 GB machine** (2,048 MiB budget), exporting a V1 JPEG fails above **23.6 to 31.5 MP**, and printing fails above **20.1 MP**. That rejects 24 MP JPEGs on print and 45 MP/48 MP camera and phone JPEGs on both export and print.

#### Finding 9: RAW editing and V3 records disable 12 editing tools, refuse Library Rotate, and always fail default Export
- **Severity:** **Blocker**
- **Citations:**
  - `crates/fotella-app/src/edits.rs:670-681` (`load_record` promotes any unedited RAW to `StackRecord::V3(FinalCropStack::default())`)
  - `crates/fotella-ui/src/gallery.rs:2581` (`pub fn v1_editable(&self) -> bool { self.record_version == 1 && !self.journal_flagged && !self.edit_unreadable }`)
  - `crates/fotella-ui/src/gallery/edit_screen.rs:124-135,636,668-677,1133,1272,1282,1328` (gates controls on `lb.v1_editable()`)
  - `crates/fotella-edit/src/version.rs:100-110` (`FinalCropStack::from_parts` refuses non-identity `Retouch` with `EditError::NotInRenderVersion`)
  - `crates/fotella-ui/src/gallery.rs:7702,7886` (Library-view Rotate refuses V2/V3 records and unedited RAWs)
  - `crates/fotella-ui/src/gallery.rs:3467` (`keep_metadata: true` by default) and `crates/fotella-app/src/edits.rs:260-268,738-758` (`RawExportRefusal::KeepMetadata` refuses every RAW export when `keep_metadata` is true)
- **Command:** `sed -n '2575,2584p' crates/fotella-ui/src/gallery.rs && sed -n '668,678p' crates/fotella-ui/src/gallery/edit_screen.rs`
- **Detail:** Opening any RAW photo in Fotella puts it on `StackRecord::V3`. Because `v1_editable()` is `false` for `record_version == 3`, the Edit screen disables **Rotate Left/Right**, **I'm Feeling Lucky**, **Auto Contrast**, **Auto Color**, **Retouch**, **Neutral Color Picker**, **Tint colour swatches**, **Filtered B&W colour swatches**, **Graduated Tint colour swatches**, and the **shape sliders for Focal B&W, Soft Focus, Glow, and Graduated Tint** on every RAW photo (and on any JPEG/PNG migrated to V3 by cropping and straightening together). Then, when the user clicks Export with default settings (`keep_metadata: true`), the export fails with `"Fotella cannot copy camera metadata from a RAW file yet"`.

#### Finding 10: Guided Import lacks duplicate detection, per-photo selection, destination choice, and a Cancel button
- **Severity:** **High**
- **Citations:**
  - `crates/fotella-app/src/import.rs:14-15` (`"Duplicate detection (intent -> duplicate, staged -> duplicate) is deferred: this engine never records duplicate."`)
  - `crates/fotella-app/src/library_ui.rs:30,524` (`IMPORT_DEST_DIR = "Imported Photos"`; always imports into `<first_available_root>/Imported Photos/<shoot_name>`)
  - `crates/fotella-ui/src/gallery/shell.rs:321-394` (`guided_import_panel` renders only source pickers, an `Erase from card after confirmed import` checkbox, and `Import All`; there is no photo grid, no per-photo checkbox, and no Cancel button while `import.running` is true)
- **Command:** `sed -n '10,20p' crates/fotella-app/src/import.rs`
- **Detail:** Re-inserting an SD card that still has previously imported photos on it causes `DestinationExists` failures on filename collisions instead of skipping already-imported photos (`ImportState::Duplicate` exists in the journal schema at `crates/fotella-catalog/src/import_journal.rs:73`, but `import.rs` never emits it). Because any non-cataloged entry blocks card erase (`import_journal.rs:1461`), any collision also prevents `Erase after import`. And once `Import All` is clicked on a large card, the UI provides no button to trigger the `CancelToken` wired in `library_ui.rs:514`.

#### Finding 11: Contradictory UI controls, unbound menu shortcuts, and false user-facing copy
- **Severity:** **Medium**
- **Citations:**
  - `crates/fotella-ui/src/gallery/shell.rs:1041-1045`: Toolbar `Import` button is hardcoded disabled (`None`, `"No import engine yet; fotella reads the folder it was opened on"`), directly contradicting `File > Import From...` (`crates/fotella-ui/src/gallery/commands.rs:416-420`), which opens the Guided Import modal.
  - `crates/fotella-ui/src/gallery/shell.rs:804-806`: `Folder > Locate on Disk` and `Folder > Remove from Library` in the top menu bar are hardcoded disabled (`None`), even though right-clicking a folder (`commands.rs:293-300,351-363`) enables `Locate on Disk` (`Message::RevealPath`) and `Tools > Folder Manager...` removes roots.
  - `crates/fotella-ui/src/gallery.rs:9354-9360`: Every folder section header in the grid shows disabled `Collage` (`"Use Create > Picture Collage... on the photo tray"`) and `Star` (`"Stars have no model yet"`) buttons, even though both features are built.
  - `crates/fotella-ui/src/gallery/shell.rs:999-1003`: The top-toolbar Date Filter slider is disabled with `"Date filter: no photo dates are read yet, so there is nothing to filter by"`, contradicting `View > Timeline` (`shell.rs:765`), which reads and groups by photo capture dates.
  - `crates/fotella-ui/src/gallery/commands.rs:176,183,219,394`: `Cmd+O` (`AddFile`), `Cmd+M` (`ImportFrom`), and `Cmd+P` (`Print`) are printed right-aligned in the `File` menu, but their `ShortcutRow` entries have `bound: false` (`commands.rs:394` filters `.filter(|s| s.bound)`), so pressing `Cmd+O`, `Cmd+M`, or `Cmd+P` does nothing.
  - `crates/fotella-ui/src/gallery/shell.rs:139`: The `About Fotella` dialog states `"Fotella is a photo organiser with no database"`, contradicting `library.sqlite` (`crates/fotella-app/src/main.rs:254`).
  - `crates/fotella-ui/src/gallery/shell.rs:767`: The `Edit > Find` menu item states `"Search matches file names and captions only"`, contradicting `crates/fotella-ui/src/metadata.rs:112`, which searches file names, captions, keywords, and album titles.
- **Command:** `sed -n '1040,1046p;800,808p;138,142p' crates/fotella-ui/src/gallery/shell.rs`

#### Finding 12: Platform-specific deletion omission, silent Trash-undo loss, and undeletable Albums
- **Severity:** **Medium**
- **Citations:**
  - `crates/fotella-ui/src/gallery/desk.rs:90-102`: `SystemDesk::can_trash` is `cfg!(target_os = "macos")`, and `trash()` on `#[cfg(not(target_os = "macos"))]` returns `Err("moving to the Trash is only built for macOS")`. On Windows and Linux, users cannot delete photos from within Fotella at all.
  - `crates/fotella-ui/src/gallery.rs:3792-3795`: `Gallery::replace_library` unconditionally calls `self.trash_undo.clear()`. Any background scan tick or folder refresh that replaces the library snapshot silently wipes the user's ability to undo a Trash deletion via `Edit > Undo Delete from Disk`.
  - `crates/fotella-ui/src/metadata.rs:160-183` and `crates/fotella-ui/src/gallery/albums.rs:240-282`: `MetadataStore` defines `albums`, `album_members`, `create_album`, `describe_album`, `add_to_album`, and `remove_from_album`, but has no `delete_album` method, and the UI has no control to delete an album once created.
  - `crates/fotella-ui/src/gallery.rs:116`: `ROTATE_ONE = "Select a single photo to rotate"`; Library-view rotation refuses multi-photo selections (`selection.len() == 1` gate at `gallery.rs:7702`), forcing users to rotate shoots one photo at a time.
- **Command:** `sed -n '90,103p' crates/fotella-ui/src/gallery/desk.rs && sed -n '3790,3797p' crates/fotella-ui/src/gallery.rs`

---

## 3. Question 2: The Picasa 3.9 Parity Gap

### 3.1 How the Parity Baseline Was Constructed and What Was Excluded

To avoid grading Fotella against an invented checklist, the Picasa 3.9 capability table below was assembled from four explicit sources:
1. `docs/2026-10-17-legacy-ui-layout-spec.md` (measured directly against Picasa 3.9.141.259 on Windows and macOS: 8 top-level menus, 10 top-toolbar items, 4 left-rail collections, folder section header strip, bottom tray, 5 edit tabs, 24 effects, properties pane, keyboard shortcuts).
2. `docs/features.md` (the repository's user-facing feature list across Phases 1 through 9).
3. `docs/2026-10-15-Ratified-Design-and-Build-Plan.md` (ratified scope for `fotella-legacy`, `fotella-faces`, `fotella-geo`, `fotella-video`, `fotella-fen`, `fotella-cloud`, and `fotella-ai-*`).
4. **General knowledge of Picasa 3.9.141.259** (explicitly marked `[GK]` in the table where a Picasa 3.9 desktop capability is not detailed line-by-line in the repo specs, such as Batch Edit / Rename / F2 inline file rename, Screensaver integration, Poster / multi-page banner printing, Gift CD, HTML web page export, and Side-by-Side 2-photo comparison of distinct photos).

**Defended Exclusions:**
- **Defunct Google Web Services** (Picasa Web Albums, Google+ Photos sync, Blogger publishing, Google Earth KML/GE6 direct upload, Shop / Order Prints online): excluded per the review brief because the remote Google endpoints no longer exist.
- **Optical Disc Burning** (`Create > Create a Gift CD...`): excluded per the review brief because optical media authoring is obsolete on modern hardware.
- **Picasa Photo Viewer OS File-Association Hijack & Screensaver `.scr` System Plugin** `[GK]`: system-wide OS registry file-association takeover and Windows `.scr` screensaver binaries are excluded as OS-invasive legacy artifacts, though Fotella's in-app Quick View (`--view`, `crates/fotella-ui/src/gallery/viewer.rs:1`) is graded below.

### 3.2 Picasa 3.9 Feature Parity Matrix

Status key:
- **`present and wired`**: Implemented and reachable end-to-end in the running `fotella` binary.
- **`present and unwired`**: Code and tests exist in the workspace, but the running `fotella` binary does not call or expose it.
- **`partial`**: Reachable in the UI, but missing Picasa 3.9 sub-features, gated off on major file types (such as RAW/V3), or crippled by a bug.
- **`absent`**: Stubbed or not built anywhere in the workspace.

| # | Picasa 3.9 Capability | Status | Code Citation & Evidence |
|---|---|---|---|
| **A. Library, Folders & Ingestion** | | | |
| 1 | Multi-root Folder Manager (`Tools > Folder Manager...`: Scan Always / Scan Once / Remove) | `partial` | `crates/fotella-ui/src/gallery/shell.rs:256-318`, `crates/fotella-app/src/library_ui.rs:241-370`. Multi-root add/remove/relocate works, but Picasa's per-folder **Scan Always** (watched) vs **Scan Once** toggle is absent because the watcher is never started (`library.rs:7-8`). |
| 2 | Live filesystem watching (`notify` auto-indexing of external creates/renames/deletes) | `present and unwired` | `crates/fotella-catalog/src/watch.rs:1`, `crates/fotella-app/src/library.rs:7-8,245`. Implemented and tested (77 tests), never called by `fotella-app`. |
| 3 | Hot-plugged removable volume / SD card auto-detection (`DeviceMonitor`) | `present and unwired` | `crates/fotella-catalog/src/device.rs:1`, `crates/fotella-app/src/library.rs:226`. Only manually polled when opening Guided Import (`library_ui.rs:502`). |
| 4 | Guided Import (`File > Import From...`: camera/card/folder to destination with erase option) | `partial` | `crates/fotella-app/src/import.rs:14-15`, `crates/fotella-ui/src/gallery/shell.rs:321-394`. Crash-safe journal works, but **toolbar Import button is disabled** (`shell.rs:1041`), **`Cmd+M` is unbound** (`commands.rs:183`), **duplicate detection is unimplemented** (`import.rs:14`), destination is hardcoded to `"Imported Photos"` (`library_ui.rs:30`), no per-photo preview/checkbox selection, and no Cancel button in UI. Direct MTP/PTP cameras (`gphoto2`/`WIA`) return `Unsupported` (`device.rs:53`). |
| 5 | Add Single File to Library (`File > Add File to Library...`) | `partial` | `crates/fotella-ui/src/gallery/commands.rs:176,412`, `crates/fotella-app/src/library_ui.rs:425`. Menu item works for files inside an existing watched root, but refuses files outside watched roots and **`Cmd+O` is unbound** (`commands.rs:176`). |
| 6 | Folder tree vs Flat folder list (`View > Folder View > Tree View / Flat List`) | `absent` | `crates/fotella-ui/src/gallery/shell.rs:885-980`. Only a single indented folder tree is rendered; no Tree vs Flat mode toggle exists. |
| 7 | Folder section header strip (Date, title, count, Share, Play, Collage, Star, Select) | `partial` | `crates/fotella-ui/src/gallery.rs:9340-9365`. Play and Select work; **Collage** (`gallery.rs:9354`) and **Star** (`gallery.rs:9358`) header buttons are hardcoded disabled (`live: false`). |
| 8 | File operations: Cut, Copy, Paste between folders; Duplicate (`Cmd+D`); Reveal on Disk | `partial` | `crates/fotella-ui/src/gallery/commands.rs:451-530`, `crates/fotella-ui/src/gallery/shell.rs:804-806`. Cut/Copy/Paste and context-menu Locate work; `Folder > Locate on Disk` and `Folder > Remove from Library` in the top menu bar are hardcoded disabled (`shell.rs:804-806`); `Edit > Duplicate` (`Cmd+D`) is absent. |
| 9 | Delete to Trash / Recycle Bin + Undo Delete | `partial` | `crates/fotella-ui/src/gallery/desk.rs:90-102`, `crates/fotella-ui/src/gallery.rs:3792-3795`. Works on macOS only (`can_trash` is `false` on Windows/Linux), and `replace_library` wipes `trash_undo`. |
| 10 | Inline File Rename (`F2` / `File > Rename...`) `[GK]` | `absent` | `crates/fotella-ui/src/gallery/commands.rs:165-380`. No file rename command or dialog exists anywhere in `fotella-ui`. |
| **B. Collections, Metadata, Search & Legacy Migration** | | | |
| 11 | Albums (Green book icons: create, add/remove members, description, persistent `.alb` / SQLite) | `partial` | `crates/fotella-ui/src/gallery/albums.rs:1-310`, `crates/fotella-app/src/albums.rs:1-260`. Create, describe, and add/remove members work; **deleting an album is not implemented** (`metadata.rs:160-183`), and drag-and-drop reordering within an album is absent. |
| 12 | Starred photos (star toggle, `Starred Photos` filter chip, `.fotella.ini` persistence) | `present and wired` | `crates/fotella-ui/src/gallery/meta.rs:1-120`, `crates/fotella-ui/src/gallery/shell.rs:985`. (Except the folder-header Star button at `gallery.rs:9358`.) |
| 13 | Captions & Keywords / Tags (`View > Tags`, Properties panel, `.fotella.ini` + SQLite FTS) | `present and wired` | `crates/fotella-ui/src/gallery/properties.rs:1-260`, `crates/fotella-catalog/src/authority.rs:1-140`. |
| 14 | Adjust Capture Date/Time (`Tools > Adjust Date and Time...` + Revert override) | `present and wired` | `crates/fotella-ui/src/gallery/properties.rs:180-250`, `crates/fotella-catalog/src/timestamp.rs:1-180`. |
| 15 | Properties & EXIF Inspector (`View > Properties`, `Alt+Enter`, camera/exposure/size/date) | `present and wired` | `crates/fotella-ui/src/gallery/properties.rs:1-260`, `crates/fotella-app/src/thumbs.rs:180-260`. |
| 16 | Live Search bar (`Edit > Find`, `Cmd+F` across filenames, captions, keywords, albums) | `present and wired` | `crates/fotella-ui/src/metadata.rs:112`, `crates/fotella-catalog/src/index.rs:1060-1140`. |
| 17 | Exact Duplicate Finder (`Tools > Experimental > Show Duplicate Files`) | `present and wired` | `crates/fotella-catalog/src/index.rs:1145-1190`, `crates/fotella-ui/src/gallery/shell.rs:1005`. Groups byte-identical files by BLAKE3 hash. |
| 18 | Date Filter slider in top toolbar (`docs/2026-10-17-legacy-ui-layout-spec.md:107`) | `absent` | `crates/fotella-ui/src/gallery/shell.rs:999-1003`. Drawn as a disabled stub (`"Date filter: no photo dates are read yet"`). |
| 19 | Colour filter chip in top toolbar (`docs/2026-10-17-legacy-ui-layout-spec.md:107`) | `absent` | `crates/fotella-ui/src/gallery/shell.rs:980-1015`. Not drawn or implemented. |
| 20 | People / Face Detection & Recognition (`People` collection, face clustering, name tags) | `absent` | `crates/fotella-faces/src/lib.rs:1`, `crates/fotella-ui/src/gallery/shell.rs:924` (`"People (0)"` disabled stub: `"Face recognition is not built yet"`). |
| 21 | Places / Geotagging (`View > Places`, GPS map pin panel, reverse geocoding) | `absent` | `crates/fotella-geo/src/lib.rs:1`, `crates/fotella-ui/src/gallery/shell.rs:782` (`View > Places` disabled stub: `"Geotagging is not built yet"`). |
| 22 | Legacy `.picasa.ini` courtesy read (edits, text, stars, captions, keywords) | `partial` | `crates/fotella-edit/src/sidecar.rs:1-90` (legacy text seeded one-way), `crates/fotella-app/src/main.rs:316-327` and `library_ui.rs:655-658` (**pass `None` for `.picasa.ini` courtesy metadata in production**). |
| 23 | Legacy Picasa `.pmp` (`db3/*.pmp`) database import | `present and unwired` | `crates/fotella-legacy/src/lib.rs:767` (`PmpDatabase::open_dir`). 1,491 lines of tested `.pmp` column-store reader, completely unwired from `fotella-app` and `fotella-ui`. |
| **C. Photo Tray & Viewing Modes** | | | |
| 24 | Bottom Photo Tray (hold selection, pin/clear, Export, Print, Collage, zoom slider) | `present and wired` | `crates/fotella-ui/src/gallery/shell.rs:1060-1180`. |
| 25 | Full-screen Slideshow (`View > Slideshow`, `Cmd+4`, dwell timer, crossfade, keyboard nav) | `present and wired` | `crates/fotella-ui/src/gallery/slideshow.rs:1-380`. |
| 26 | Chronological Timeline View (`View > Timeline`, `Cmd+3`, month/year scrubber) | `present and wired` | `crates/fotella-ui/src/gallery/timeline.rs:1-290`. |
| 27 | Small Pictures filter (`View > Small Pictures`) & Hidden Photos toggle (`View > Hidden Pictures`) | `present and wired` | `crates/fotella-ui/src/gallery/shell.rs:770-776`, `crates/fotella-ui/src/gallery.rs:4120-4160`. |
| 28 | Standalone Quick Viewer (`fotella --view <file>`, borderless overlay, arrow-key sibling step) | `present and wired` | `crates/fotella-ui/src/gallery/viewer.rs:1-240`, `crates/fotella-app/src/main.rs:180-220`. |
| 29 | Zoom (Fit, 1:1, 100%-400% wheel/slider), Pan, and Before/After Split & Hold Compare | `partial` | `crates/fotella-ui/src/gallery/viewport.rs:1-320`, `crates/fotella-ui/src/gallery/compare.rs:1-210`. Single-photo Before/After split and hold compare work; Picasa's **two-photo A/B comparison** of two different selected photos in the lightbox `[GK]` is absent. |
| 30 | Theme Presets (Classic Light, Classic Dark, High Contrast, Auto OS, `.fotella-theme.toml`) | `present and wired` | `crates/fotella-ui/src/theme.rs:1-600`, `crates/fotella-ui/src/gallery/shell.rs:200-255`. |
| **D. Non-Destructive Editing (Basic Fixes, Tuning, Effects Rounds 1 & 2)** | | | |
| 31 | Tab 1 (Basic Fixes): Crop (with aspect presets), Straighten, Red Eye, I'm Feeling Lucky, Auto Contrast, Auto Color, Retouch, Text tool, Copy/Paste Adjustments & Text | `partial` | `crates/fotella-ui/src/gallery/edit_screen.rs:600-980`, `crates/fotella-edit/src/lib.rs:1-500`. Fully wired on **V1 records**, but **I'm Feeling Lucky, Auto Contrast, Auto Color, Retouch, and Rotate are disabled on all V2 and V3 records (including all RAW photos)** (`gallery.rs:2581`, `edit_screen.rs:668-677`). Library-view Rotate also refuses multi-photo selections (`gallery.rs:116`) and V2/V3/RAW records (`gallery.rs:7702`). |
| 32 | Tab 2 (Tuning): Fill Light, Highlights, Shadows, Color Temperature, Neutral Color Picker, RGB Histogram | `partial` | `crates/fotella-ui/src/gallery/edit_screen.rs:985-1155`. Sliders and histogram work on V1/V2/V3, but **Neutral Color Picker is disabled on V2/V3/RAW** (`edit_screen.rs:1133`), and **Auto Tuning button is permanently disabled** (`edit_screen.rs:1141`, `"Auto Tuning has no engine op"`). |
| 33 | Tab 3 (Effects Round 1, 12 tiles): Sharpen, Sepia, B&W, Warmify, Film Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint | `partial` | `crates/fotella-ui/src/gallery/edit_screen.rs:1160-1360`, `crates/fotella-edit/src/ops.rs:1-900`. All 12 kernels exist in V1/V2/V3, but **on V2 (`record_version == 2`) all 12 Effect tiles are disabled** (`edit_screen.rs:124-135`), and **on V3 (including all RAWs) colour swatches and shape sliders for Tint, Filtered B&W, Focal B&W, Soft Focus, Glow, and Graduated Tint are disabled** (`edit_screen.rs:1272,1282,1328`). |
| 34 | Tabs 4 & 5 (Effects Round 2, 12 tiles from `docs/2026-10-17-legacy-ui-layout-spec.md:191-198`): Infrared Film, Lomo-ish, Holga-ish, HDR-ish, Cinemascope, Orton-ish, 1960's, Invert Colors, Heat Map, Cross Process, Posterize, Duo-tone (plus Vignette, Sketch, Comic Book, Neon, Borders, Polaroid, Museum Matte, Drop Shadow, Tilt-Shift, Focal Zoom, Face Movie) | `absent` | `crates/fotella-ui/src/gallery/edit_screen.rs:75-110`, `crates/fotella-app/tests/p4_i4.rs:1114` (`test effects_two_and_three_are_gone ... ok`). Tabs 4 and 5 were explicitly removed; none of the 12 Round 2 effects exist in `fotella-edit`. |
| 35 | Batch Edit (`Tools > Batch Edit`: apply I'm Feeling Lucky, Auto Contrast, Auto Color, or Rename across selection) `[GK]` | `absent` | `crates/fotella-ui/src/gallery/commands.rs:165-380`. Only Copy/Paste Adjustments exists (`commands.rs:212-216`); batch auto-fix and batch rename are absent. |
| **E. RAW, Colour Management, Video & Output** | | | |
| 36 | Camera RAW decode & linear development (`fotella-raw-worker`, `rawler`, DNG/CR2/CR3/NEF/ARW/RAF/ORF/RW2/PEF) | `partial` | `crates/fotella-image/src/raw/mod.rs:1`, `crates/fotella-app/src/raw.rs:1-380`. Thumbnails and stage previews decode via the isolated worker, but **RAW editing disables 12 tools** (Finding 9), **RAW export fails by default unless metadata is stripped** (`edits.rs:260-268`), and **RAW print/collage fails completely** (Finding 7). |
| 37 | Modern container formats (HEIC/HEIF, AVIF, JPEG XL) (`docs/2026-10-15-Ratified-Design-and-Build-Plan.md:45`) | `absent` | `crates/fotella-image/src/ext.rs:62-95` (`RecognisedUnsupported`: `.heic`, `.heif`, `.avif`, `.jxl`, `.psd` are recognised by header/extension only to refuse them with a clear message). |
| 38 | End-to-end Colour Management (ICC profile read, linear working space, wide-gamut display transform) | `partial` | `crates/fotella-image/src/colour.rs:1`, `crates/fotella-image/src/display.rs:347-365`. Source ICC profiles are converted on decode and sRGB/DisplayP3 ICC profiles are embedded on export/PDF, but **live monitor colour management is hardcoded off** via `COMPOSITOR_OBSERVATIONS = &[]` (Finding 5). |
| 39 | Video support (index, thumbnail, playback with audio, Extract Still Frame, Movie Maker / video export) | `partial` | `crates/fotella-catalog/tests/admission.rs:1375` (admits `.mp4`/`.mov`/`.avi`/`.mkv`/`.m4v`/`.wmv`/`.3gp`/`.webm`/`mpg` into catalog), `crates/fotella-video/src/lib.rs:17-29` (`fotella-video` has no container/bitstream decoder, no audio, and is **unwired** from `fotella-app`/`fotella-ui`). Selecting a video in Fotella cannot play it, cannot generate a video thumbnail, and cannot capture a still frame. |
| 40 | Export to Folder (`File > Export Picture to Folder...`, `Cmd+Shift+S`, JPEG/PNG, metadata carry/strip, atomic publish) | `partial` | `crates/fotella-export/src/lib.rs:1-450`, `crates/fotella-app/src/edits.rs:250-780`. Atomic verified JPEG/PNG export works, but **V1 export refuses high-MP photos on 8-16 GB machines** (Finding 8), **RAW export fails with default `keep_metadata: true`** (Finding 9), and Picasa's **Export resize (pixel edge slider) and JPEG quality slider** `[GK]` are absent from the Export flow. |
| 41 | Print & Contact Sheet (`File > Print...`, single/multi-up/contact-sheet templates, PDF export, CUPS/Winspool) | `partial` | `crates/fotella-print/src/lib.rs:1-120`, `crates/fotella-ui/src/print_view.rs:1-420`. Layout, PDF, and spooler work for small/medium rasters, but **`Cmd+P` is unbound** (`commands.rs:219`), **RAW files always fail** (Finding 7), and **V1 edited photos require 80 bytes/pixel** (Finding 8). Picasa's **Create Poster** (multi-page tiled banner print) `[GK]` is absent. |
| 42 | Picture Collage (`Create > Picture Collage...`, Grid / Mosaic / Contact Sheet, PDF/PNG/JPEG) | `partial` | `crates/fotella-print/src/collage.rs:1-380`, `crates/fotella-ui/src/collage_view.rs:1-390`. Grid, Mosaic, and Contact Sheet work for rasters, but **RAW files always fail** (Finding 7), and Picasa's **Picture Pile, Frame Mosaic, and Multiple Exposure** collage modes (`docs/2026-10-15-Ratified-Design-and-Build-Plan.md:107`) are absent. |

**Parity Tally across 42 Capabilities:**
- **`present and wired`**: **12** (28.6%)
- **`present and unwired`**: **3** (7.1%: filesystem watcher, device hot-plug monitor, legacy `.pmp` reader)
- **`partial`**: **17** (40.5%: folder manager, guided import, add file, folder headers, file ops, trash/undo, albums, `.picasa.ini` courtesy read, compare mode, editing tabs 1-3, RAW support, colour management, video, export, print, collage)
- **`absent`**: **10** (23.8%: tree/flat toggle, inline file rename, toolbar date filter, toolbar colour filter, People/faces, Places/geotagging, Effects Round 2, batch edit/rename, HEIC/AVIF/JXL decode, poster/pile/multi-exposure modes)

---

## 4. The Pre-Mortem Proper: Six Months After Declaring 1.0

Assume it is May 2027. We tagged `08b7d96` as Fotella 1.0 in November 2026, announced it as a 1:1 native Rust successor to Picasa 3.9 with full RAW and colour-managed support, and the release failed in the field. Every failure mode below is traced to specific code at `08b7d96`, ranked from highest to lowest likelihood.

1. **Failure Mode 1 (Certain): RAW photographers hit a wall across Edit, Export, and Print on day one.**
   - **What happened:** Users opened folders of Canon CR2/CR3, Nikon NEF, Sony ARW, Fujifilm RAF, and DNG files. Every unedited RAW was promoted to `StackRecord::V3` (`crates/fotella-app/src/edits.rs:670-681`). In the Edit screen, `Lightbox::v1_editable()` returned `false` (`crates/fotella-ui/src/gallery.rs:2581`), greying out Rotate, I'm Feeling Lucky, Auto Contrast, Auto Color, Retouch, Neutral Color Picker, and every effect colour swatch and shape slider (`crates/fotella-ui/src/gallery/edit_screen.rs:636,668-677,1133,1272,1282,1328`). When users clicked Export with default settings (`keep_metadata: true`, `gallery.rs:3467`), every RAW export failed with `RawExportRefusal::KeepMetadata` (`edits.rs:260-268`). When users tried to Print a RAW or add it to a Collage, `output_worker::capture_source` called `fotella_image::probe_source_file` (`crates/fotella-app/src/output_worker.rs:887`), which rejected every RAW file because `probe_source_file` only enables JPEG, PNG, TIFF, and WebP (`crates/fotella-image/src/source.rs:740-756`).
2. **Failure Mode 2 (Certain): Standard 12-48 MP JPEG exports and prints failed with `MemoryGovernor` refusals on 8 GB and 16 GB Macs.**
   - **What happened:** Users on 8 GB and 16 GB Apple Silicon Macs edited normal JPEGs (V1 `EditStack`) and clicked Export or Print. Because `apply_v1_export_governed` (`crates/fotella-edit/src/render.rs:212-238`) demands `16x` RGBA8 (`64 * W * H` bytes) while `edits.rs:623-636` holds the `4 * W * H` decode lease (68 bytes/pixel total) without calling `relieve_pressure()`, and `fotella-print` (`crates/fotella-print/src/compose.rs:527-535,1121-1136`) holds `80 bytes/pixel` under a 3/4 budget cap, 8 GB Macs refused to print 12 MP iPhone JPEGs or export 24 MP camera JPEGs, and 16 GB Macs refused to export 45-48 MP JPEGs.
3. **Failure Mode 3 (Very High): Picasa 3.9 migrants lost their metadata and albums on migration.**
   - **What happened:** Users migrating from Picasa 3.9 pointed Fotella at their existing photo folders. Because `crates/fotella-app/src/main.rs:326` and `crates/fotella-app/src/library_ui.rs:657` pass `None` to `SidecarMetadata::new(meta_index, None)`, Fotella ignored every `.picasa.ini` star, caption, and keyword in production. Because `fotella-legacy` (`crates/fotella-legacy/src/lib.rs:767`) is never called by `fotella-app`, none of their Picasa `db3/*.pmp` albums, face tags, or database fields were imported.
4. **Failure Mode 4 (Very High): Live folders appeared frozen and SD card re-imports failed on collisions.**
   - **What happened:** Users dropped new photos into watched folders from Finder/Explorer or tethered capture tools, and nothing appeared in Fotella because `AppLibrary::start_watch` (`crates/fotella-app/src/library.rs:7-8,245`) is never called by the app. Users who imported from an SD card via `File > Import From...` and later re-inserted the same card with new photos hit `DestinationExists` errors on every previously imported file because `crates/fotella-app/src/import.rs:14-15` deferred duplicate detection, which also blocked `Erase after confirmed import`.
5. **Failure Mode 5 (High): Users reported that Fotella 1.0 felt like an unfinished prototype due to broken shortcuts and contradictory disabled buttons.**
   - **What happened:** Users pressed `Cmd+P` to print, `Cmd+M` to import, or `Cmd+O` to add a file (all printed in the `File` menu) and nothing happened because `bound: false` was left on those `ShortcutRow` entries (`crates/fotella-ui/src/gallery/commands.rs:176,183,219`). Clicking the top-toolbar Import button showed `"No import engine yet"` (`shell.rs:1041`) while `File > Import From...` worked. Clicking `Folder > Locate on Disk` in the menu bar did nothing (`shell.rs:804`) while right-clicking the folder worked. Windows and Linux users discovered they could not delete photos to the Recycle Bin/Trash at all (`crates/fotella-ui/src/gallery/desk.rs:90-102`).
6. **Failure Mode 6 (High): Wide-gamut Display P3 users and GPU-accelerated editing users discovered both subsystems were switched off.**
   - **What happened:** Reviewers inspecting colour accuracy on Apple XDR / Display P3 panels found that `COMPOSITOR_OBSERVATIONS` is `&[]` (`crates/fotella-image/src/display.rs:347-351`), forcing every monitor into `DisplayTarget::SrgbFallback`, and that `fotella-gpu` is bypassed with `Err(...)` in both preview (`crates/fotella-ui/src/gallery.rs:6778-6785`) and export (`crates/fotella-app/src/edits.rs:307,414`).

---

## 5. Verdict on Claiming 1.0

**Verdict: `not ready`**

Claiming 1.0 at commit `08b7d96` is indefensible. While the low-level durability primitives (crash-safe journals, atomic staged publishing, SQLite schema migrations, and tiled float/RAW kernels) are well-engineered and backed by 1,833 passing tests, the shipped application binary (`fotella-app` + `fotella-ui`) has severe integration gaps and functional blockers on core photography workflows:

1. **Core photography workflows fail on RAW and high-MP raster files (Findings 7, 8, 9):** RAW photos cannot be printed or used in collages at all (`probe_source_file` and `compose.rs:1069` reject all RAWs); RAW and V3 records disable 12 editing tools in the Edit screen (`gallery.rs:2581`) and fail default Export (`RawExportRefusal::KeepMetadata`); and V1 JPEG/PNG/TIFF export and print require 68 to 80 bytes per pixel in a single contiguous lease without evicting cached thumbnails (`render.rs:212-238`, `compose.rs:527-535`), causing `MemoryGovernor` refusals on normal 12-48 MP photos on 8 GB and 16 GB machines.
2. **Half the workspace (10 of 20 crates) and multiple advertised subsystems are unwired or hardcoded off in production (Findings 1 through 6):** Six crates are 4-line stubs (`fotella-faces`, `fotella-geo`, `fotella-fen`, `fotella-cloud`, `fotella-ai-local`, `fotella-ai-cloud`), four tested crates (`fotella-legacy`, `fotella-video`, `fotella-ai-core`, `fotella-agent`) have zero callers in `fotella-app`/`fotella-ui`, the filesystem watcher (`library.rs:7-8`) is never started, `.picasa.ini` courtesy metadata seeding is passed `None` in production (`main.rs:326`), GPU compute is hardcoded off in preview and export (`gallery.rs:6778`, `edits.rs:307`), and live monitor colour management is gated off by `COMPOSITOR_OBSERVATIONS = &[]` (`display.rs:347`).
3. **User-visible UI contradictions and Picasa 3.9 parity gaps (Findings 10, 11, 12 & Section 3):** Only 12 of 42 Picasa 3.9 capabilities are fully present and wired; menu-printed shortcuts `Cmd+O`, `Cmd+M`, and `Cmd+P` are unbound (`commands.rs:176,183,219`); toolbar buttons (`Import`, `Date Filter`, folder header `Collage`/`Star`) are disabled with stale placeholder reasons; Guided Import lacks duplicate detection and a Cancel button; Albums cannot be deleted; and Trash deletion is macOS-only.
