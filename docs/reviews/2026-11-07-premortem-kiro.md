# Fotella 1.0 Hostile Pre-Mortem and Gap Audit, Kiro Seat

Date: 2026-11-07  
Audited revision: `main` at brief-provided head `08b7d96`  
Verdict: **not ready**

## Scope and method

I treated the Rust source and manifests as the product record. Repository prose supplied candidate requirements only. I did not read any other council seat's output. The desktop reachability test was strict: a capability counts as shipped only when `fotella-app` constructs it, `fotella-ui` exposes it, and a user action reaches it.

The Picasa capability list combines three sources:

- The legacy command and layout inventory in `docs/2026-10-17-legacy-ui-layout-spec.md`.
- Intended Fotella behavior named in `docs/features.md`, `docs/TODO.md`, and `docs/2026-10-15-Ratified-Design-and-Build-Plan.md`.
- General knowledge of Picasa 3.9 desktop behavior for import choices, People, Places, export resize and watermark controls, local email handoff, backup sets, movie creation, posters, wallpaper, screensaver, and the Picasa Photo Viewer. Rows that use this third source are marked `GK`.

Dead Google web services, online print ordering, forums, update checks, Web Albums transfer, and optical-disc burning are excluded by instruction or because the service no longer exists. Picnik is excluded because it closed in 2012, as the source itself records at `crates/fotella-ui/src/gallery/edit_screen.rs:49-52`. AI, cloud, and FEN features are outside the Picasa parity target, though their workspace wiring status is reported below. No other Picasa desktop capability was deliberately excluded.

Verification command:

```sh
rg -n 'Edit in Picnik|NO_WEB|No disc writer yet' crates/fotella-ui/src/gallery/edit_screen.rs crates/fotella-ui/src/gallery/shell.rs
```

## Verification result

The shared log reached `PREMORTEM_VERIFY_DONE`. Its authoritative result is:

```text
BUILD_EXIT=0
WORKSPACE_TEST_EXIT=0
IGNORED_TEST_EXIT=101
passed=1840 failed=40 ignored=47 (summed over every test result line)
declarations=1800
PREMORTEM_VERIFY_DONE
```

The normal workspace suite passed. The explicit ignored-test run failed in 7 targets. Thirty-nine failures require missing external test resources: `FOTELLA_RAW_CORPUS` accounts for 36, `FOTELLA_ORACLE_PYTHON` accounts for 2, and `FOTELLA_CUPS_QUEUE` accounts for 1. The remaining ignored test, `unported_v2_op_returns_not_in_render_version`, deliberately panics because no unported version-2 operation exists. This makes the all-ignored command non-green even on a machine with the external resources unless that test contract changes.

Every failing test named by the shared log:

```text
raw::tests::corpus_raw_families_map_to_the_isolated_worker
raw::tests::corpus_vendor_fujifilm_maps_to_the_isolated_worker
raw::tests::corpus_vendor_google_maps_to_the_isolated_worker
raw::tests::corpus_vendor_nikon_maps_to_the_isolated_worker
raw::tests::corpus_vendor_olympus_maps_to_the_isolated_worker
raw::tests::corpus_vendor_om_system_maps_to_the_isolated_worker
raw::tests::corpus_vendor_panasonic_maps_to_the_isolated_worker
raw::tests::corpus_vendor_pentax_maps_to_the_isolated_worker
raw::tests::corpus_vendor_sigma_maps_to_the_isolated_worker
raw::tests::corpus_vendor_sony_maps_to_the_isolated_worker
row_0_4_dng_edit_restart_reopen_v2_editable_and_export
row_0_4_preview_to_export_pixel_check_dng
row_0_4_preview_to_export_pixel_check_raf
row_0_4_raf_edit_restart_reopen_v2_editable_and_export
unported_v2_op_returns_not_in_render_version
cr3_body_canon_eos_250d
cr3_body_canon_eos_90d
cr3_body_canon_eos_m50
cr3_body_canon_eos_m6_mark_ii
cr3_body_canon_eos_r
cr3_body_canon_eos_r10
cr3_body_canon_eos_r100
cr3_body_canon_eos_r5
cr3_body_canon_eos_r50
cr3_body_canon_eos_r5_mark_ii
cr3_body_canon_eos_r6
cr3_body_canon_eos_r6_mark_ii
cr3_body_canon_eos_r7
cr3_body_canon_eos_r8
cr3_body_canon_eos_rebel_sl3
cr3_body_canon_eos_rp
orf_measured_reservation_admits_worker_decode
arw_measured_reservation_admits_worker_decode
nef_measured_reservation_admits_worker_decode
rw2_measured_reservation_admits_worker_decode
pef_measured_reservation_admits_worker_decode
full_frame_cr3_measured_reservation_admits_worker_decode
oracle_control_passes_and_the_three_negatives_fail_through_the_real_writer
oracle_every_page_of_a_multi_page_document_passes
live_cups_submission_and_lookup
```

Verification command:

```sh
rg -n 'PREMORTEM_VERIFY_DONE|BUILD_EXIT=|WORKSPACE_TEST_EXIT=|IGNORED_TEST_EXIT=|passed=|declarations=|\.\.\. FAILED' /Users/josh/.hermes/cache/scratch/fotella-1p0/premortem/verify.log
```

The README's 789 Linux passes and 775 Windows passes are explicitly dated 2026-11-01 and tied to older revisions at `README.md:120-121`. The same is true of `docs/features.md:163-164`. They are historical records rather than current-head counts. The live source does contradict the README's broader assertion that “the 1.0 feature set is on main” at `README.md:32`: People, Places, movie creation, video playback, backup, export resize and watermark controls, and several desktop workflows are absent or disconnected in the current Rust source.

Verification command:

```sh
rg -n '1.0 feature set|workspace test suite' README.md docs/features.md && rg -n 'not implemented yet|No movie maker yet|No backup engine yet' crates/fotella-faces/src/lib.rs crates/fotella-geo/src/lib.rs crates/fotella-ui/src/gallery/shell.rs
```

## Question 1: broken, half-wired, or unsafe

### F1. Source erasure has a pathname replacement race

**Severity: high.** The import engine checks source identity and then unlinks by pathname. It expressly records that a gap remains between comparison and unlink at `crates/fotella-app/src/import.rs:1504-1516`; the later delete is `fs::remove_file(&source.path)` at `crates/fotella-app/src/import.rs:1572-1579`. Another process can replace that directory entry after validation and before unlink, causing Fotella to delete bytes that were never imported. The guided import route reaches this code through `LibraryController::import_folder` at `crates/fotella-app/src/library_ui.rs:607-624`, and recovery may call erase again at `crates/fotella-app/src/import.rs:1675-1682`.

```sh
rg -n -C 5 'gap remains between the|remove_file\(&source\.path\)|may_erase.*any_cataloged' crates/fotella-app/src/import.rs
```

Required work: disable erase-after-import until the delete is tied to a stable file identity, or quarantine the validated file with a no-replace rename and delete that handle-bound quarantine entry. Add a race test that replaces the source after successful comparison and before deletion.

### F2. Interrupted photo moves have recovery code with no production caller

**Severity: high.** Cut and Paste are live. `Message::Paste` dispatches in `crates/fotella-ui/src/gallery.rs:5923-5927`, and the metadata adapter performs a multi-step move at `crates/fotella-app/src/metadata.rs:825-889`. A crash can stop between moving the image, moving sidecar records, and moving the index row. `recover_move` exists at `crates/fotella-app/src/metadata.rs:456-493`, but the source states that the binary and UI have no caller. Restart therefore leaves recoverable state unresolved.

```sh
rg -n 'Message::Paste|fn move_photo|No binary caller yet|pub fn recover_move' crates/fotella-ui/src/gallery.rs crates/fotella-app/src/metadata.rs
```

Required work: persist move intent, invoke idempotent recovery during library startup before normal mutation, show refused conflicts, and add process-kill tests for each completed move step.

### F3. The filesystem watcher is complete enough to test but never starts in the desktop

**Severity: high for a photo-library replacement.** `AppLibrary` owns `WatchService` and exposes `start_watch`, receive, and apply methods at `crates/fotella-app/src/library.rs:230-321`. Its module declaration says the window does not start it at `crates/fotella-app/src/library.rs:1-9`. Photos added, removed, or renamed outside Fotella can remain stale until a scan or restart.

```sh
rg -n 'does not start the watcher yet|start_watch|receive_watch_event|apply_watch' crates/fotella-app/src/library.rs crates/fotella-app/src/library_ui.rs
```

Required work: start one watcher per live root, drain events from the library tick, expose overflow and root-loss recovery, stop watchers during root removal and shutdown, and prove external add, change, rename, delete, overflow, and remount behavior in the running window.

### F4. A complete final output-journal record with a bad checksum is treated as a torn append

**Severity: medium.** `parse_journal` breaks when the checksum of the final complete frame fails at `crates/fotella-app/src/output_worker.rs:397-401`. `Journal::handle` later truncates every byte after `valid_len` at `crates/fotella-app/src/output_worker.rs:456-460`. A corrupted final outcome can disappear while an earlier spool intent remains, changing a completed or refused job into an unknown job that the user can retry. This can duplicate physical output.

```sh
rg -n -C 5 'frame_payload\(payload\) != frame|rest\.len\(\) == frame_len|truncate_to\(&self\.path' crates/fotella-app/src/output_worker.rs
```

Required work: distinguish an incomplete frame from a full frame with an invalid checksum. Refuse and preserve complete corrupt tails for diagnosis. Add a test that flips one byte in a complete final frame.

### F5. CUPS deadlines do not stop the worker or child process

**Severity: medium.** `SystemExecutor` waits in `Command::output` at `crates/fotella-print/src/spool/unix.rs:61-70`. `bounded` only times out the result receiver at `crates/fotella-print/src/spool/unix.rs:231-240`; it holds no child handle and cannot cancel or join the worker. Submission records are appended to `workers` at `crates/fotella-print/src/spool/unix.rs:274-280` and marked finished at `crates/fotella-print/src/spool/unix.rs:334-343`, with no reclamation path. A timed-out `lp` can submit later, after the UI has offered an unknown-job retry. Repeated permanent hangs retain threads, child processes, temporary PDFs, and worker records.

```sh
rg -n -C 5 'Command::new|fn bounded|recv_timeout|workers\.lock\(\).*push|finished = true' crates/fotella-print/src/spool/unix.rs
```

Required work: spawn child processes with handles, enforce a kill-and-wait deadline, remove settled worker records, and preserve the existing unknown-outcome reconciliation for the narrow interval after submission.

### F6. Separate Fotella processes can lose sidecar edits and delete each other's active temp files

**Severity: medium.** The source records the missing cross-process lock at `crates/fotella-app/src/edits.rs:11-17`. `persist` reads, clones, modifies, and renames a folder-wide `.fotella.ini` at `crates/fotella-app/src/edits.rs:527-563`. Before each save, `remove_stale_temps` deletes every matching `.fotella.ini.*.tmp` without checking PID liveness or age at `crates/fotella-app/src/sidecar.rs:154-167`. Two instances can publish from the same old snapshot, and one can unlink the other's active staged file.

```sh
rg -n -C 5 'no cross-process lock|remove_stale_temps|starts_with\(&prefix\)|rename\(&tmp, path\)' crates/fotella-app/src/edits.rs crates/fotella-app/src/sidecar.rs
```

Required work: serialize folder-sidecar writes across processes, identify temp ownership, clean only abandoned files, and test two real processes saving different photo records in the same folder.

### F7. Sidecar reads have no size bound

**Severity: medium.** `read_optional` uses `std::fs::read` at `crates/fotella-app/src/sidecar.rs:60-66`. The normal gallery and edit path calls it at `crates/fotella-app/src/edits.rs:488-505`. A large sidecar on removable or shared media can force an equally large allocation and parse outside the application's memory governor.

```sh
rg -n -C 5 'pub fn read_optional|std::fs::read\(path\)|sidecar::read_optional' crates/fotella-app/src/sidecar.rs crates/fotella-app/src/edits.rs
```

Required work: impose a documented maximum sidecar size, read through a bounded stream, reject oversized files without modification, and expose a recoverable library error.

### F8. Windows desktop actions call `xdg-open`, and Trash is macOS-only

**Severity: high on Windows, medium across the release.** `SystemDesk` uses `/usr/bin/open` only on macOS and sends every other platform through `xdg-open` at `crates/fotella-ui/src/gallery/desk.rs:43-91`. Windows therefore receives a Linux command for reveal and open. `can_trash` returns true only on macOS, and the non-macOS path refuses at `crates/fotella-ui/src/gallery/desk.rs:93-106`.

```sh
rg -n 'cfg!\(target_os = "macos"\)|xdg-open|can_trash|supported on macOS only' crates/fotella-ui/src/gallery/desk.rs
```

Required work: add Windows ShellExecute and Explorer selection adapters, Windows Recycle Bin support, and a Linux freedesktop Trash implementation. Exercise each adapter on its target OS.

### F9. User-visible command truth has drifted from live behavior

**Severity: low, with release-signaling impact.** The main Import toolbar button is always inert and says “No import engine yet” at `crates/fotella-ui/src/gallery/shell.rs:1039-1046`, while File > Import From reaches `GuidedImport` at `crates/fotella-ui/src/gallery/commands.rs:416-429` and `crates/fotella-ui/src/gallery.rs:4664-4682`. Add File, Import From, and Print have `bound: false` at `crates/fotella-ui/src/gallery/commands.rs:162-219`; `find` ignores that flag while the shortcuts window filters it at `crates/fotella-ui/src/gallery/commands.rs:284-302`. Search Options says only file names and captions at `crates/fotella-ui/src/gallery/shell.rs:764-765`, while the live store also searches keywords and album titles at `crates/fotella-app/src/metadata.rs:650-683`.

```sh
rg -n 'No import engine yet|Cmd::ImportFrom|GuidedImport|bound: false|fn find|filter\(\|c\| c.bound\)|Search Options|text_albums' crates/fotella-ui/src/gallery/shell.rs crates/fotella-ui/src/gallery/commands.rs crates/fotella-ui/src/gallery.rs crates/fotella-app/src/metadata.rs
```

Required work: route the toolbar through the working import command, enforce one meaning for `bound`, regenerate shortcut help from the actual dispatch table, and derive capability text from live state.

### F10. GPU and display-color settings overstate their effect

**Severity: medium.** The settings persist a backend choice, yet the gallery states that every operation runs on CPU at `crates/fotella-ui/src/gallery.rs:40-46`. GPU kernels remain absent in `crates/fotella-edit/src/backend.rs:46-58`. “Use Color Management” is disabled at `crates/fotella-ui/src/gallery/shell.rs:782-785`, and the composition root supplies an empty compositor-observation table that forces fallback at `crates/fotella-app/src/main.rs:454-471`.

```sh
rg -n 'every operation runs on the CPU|no GPU kernel|Use Color Management|shipped table is empty' crates/fotella-ui/src/gallery.rs crates/fotella-edit/src/backend.rs crates/fotella-ui/src/gallery/shell.rs crates/fotella-app/src/main.rs
```

Required work: label GPU as unavailable until a pixel path runs there, or implement and verify the selected kernels. Retain compositor evidence and expose a working color-management toggle before claiming that capability.

### F11. RAW support depends on a second executable whose release presence is unverified

**Severity: medium.** Startup continues when `fotella-raw-worker` is missing and disables RAW at `crates/fotella-app/src/main.rs:380-400`. The required build script passed in the shared run, which proves the development artifact can be assembled. Source does not prove that every installer or package includes the helper beside the app.

```sh
rg -n 'RAW support unavailable|fotella-raw-worker|scripts/build-app.sh' crates/fotella-app/src/main.rs scripts/build-app.sh
```

Required work: make the worker a required package payload, verify its location and version at startup, and test clean installs on each target OS.

## Desktop subsystem wiring inventory

A workspace crate counts as wired only when it lies in the shipping `fotella` dependency closure and a live app or UI call path reaches it. The closure is visible in `crates/fotella-app/Cargo.toml:10-38` and `crates/fotella-ui/Cargo.toml:15-39`.

| Subsystem | Runtime ruling | User-reachable call path or deciding source | One-line check |
|---|---|---|---|
| `fotella-app` | Wired | `main` constructs the production adapters and calls `gallery::run`, `crates/fotella-app/src/main.rs:193-474` | `rg -n 'fn main|gallery::run' crates/fotella-app/src/main.rs` |
| `fotella-ui` | Wired | `gallery::run` starts iced and `Gallery::update` dispatches user messages, `crates/fotella-ui/src/gallery.rs:660-694,4653-4682` | `rg -n 'pub fn run|fn update|Message::LibraryAdd' crates/fotella-ui/src/gallery.rs` |
| `fotella-catalog` | Wired | `LibraryController` opens, scans, queries, and imports through the catalog, `crates/fotella-app/src/library_ui.rs:78-171,245-346` | `rg -n 'AppLibrary::open|start_scan|CatalogIndex' crates/fotella-app/src/library_ui.rs` |
| `fotella-core` | Wired | Startup settings, memory governor, capability and output paths use it, `crates/fotella-app/src/main.rs:329-385` | `rg -n 'fotella_core::|memory_governor' crates/fotella-app/src/main.rs crates/fotella-app/src/output_worker.rs` |
| `fotella-image` | Wired | Thumbnail, preview, RAW development, export, and display profile paths call it, `crates/fotella-app/src/thumbs.rs:377-449` | `rg -n 'fotella_image::|decode_file_governed|decode_bytes' crates/fotella-app/src/thumbs.rs crates/fotella-app/src/raw.rs crates/fotella-app/src/edits.rs` |
| `fotella-gpu` | Partial | Startup opens `GpuContext`, but edits remain CPU-only, `crates/fotella-app/src/main.rs:349-364`; `crates/fotella-ui/src/gallery.rs:40-46` | `rg -n 'GpuContext|every operation runs on the CPU' crates/fotella-app/src/main.rs crates/fotella-ui/src/gallery.rs` |
| `fotella-edit` | Wired | `SidecarEdits` reads, renders, saves, and exports edit stacks, `crates/fotella-app/src/edits.rs:56-63,214-337,372-658` | `rg -n 'fotella_edit::|impl EditStore' crates/fotella-app/src/edits.rs` |
| `fotella-thumb` | Wired | `ThumbLoader` opens and drives `ThumbCache`, `crates/fotella-app/src/thumbs.rs:286-300,377-449` | `rg -n 'ThumbCache::open|fotella_thumb' crates/fotella-app/src/thumbs.rs` |
| `fotella-export` | Wired | The edit adapter invokes full-resolution export, `crates/fotella-app/src/edits.rs:61-63,372-470` | `rg -n 'fotella_export::|export_rgba' crates/fotella-app/src/edits.rs` |
| `fotella-print` | Wired | `OutputWorker::production` reaches CUPS or GDI and implements the UI output seam, `crates/fotella-app/src/output_worker.rs:642-683,1733-1815` | `rg -n 'CupsRunner|SystemGdi|impl OutputSurface' crates/fotella-app/src/output_worker.rs` |
| `fotella-agent` | Unwired from desktop | A separate MCP stdio executable exists, `crates/fotella-agent/src/main.rs:8-34`; app and UI manifests do not depend on it | `rg -n 'fotella-agent|async fn main' crates/fotella-agent/src/main.rs crates/fotella-{app,ui}/Cargo.toml` |
| `fotella-ai-core` | Unwired from desktop | Provider-neutral APIs exist at `crates/fotella-ai-core/src/lib.rs:1-20`; only the separate agent consumes them | `rg -n 'fotella_ai_core' crates/fotella-{agent,app,ui}/src --glob '*.rs'` |
| `fotella-ai-local` | Unwired stub | The crate says it is not implemented, `crates/fotella-ai-local/src/lib.rs:1-4` | `rg -n 'not implemented yet|fotella_ai_local' crates/fotella-ai-local/src crates/fotella-{app,ui}/src` |
| `fotella-ai-cloud` | Unwired stub | The crate says it is not implemented, `crates/fotella-ai-cloud/src/lib.rs:1-4` | `rg -n 'not implemented yet|fotella_ai_cloud' crates/fotella-ai-cloud/src crates/fotella-{app,ui}/src` |
| `fotella-cloud` | Unwired stub | The crate says it is not implemented, `crates/fotella-cloud/src/lib.rs:1-4` | `rg -n 'not implemented yet|fotella_cloud' crates/fotella-cloud/src crates/fotella-{app,ui}/src` |
| `fotella-faces` | Unwired stub | No face implementation; People is disabled, `crates/fotella-faces/src/lib.rs:1-4`; `crates/fotella-ui/src/gallery/shell.rs:42,755-759` | `rg -n 'not implemented yet|NO_PEOPLE|People Manager' crates/fotella-faces/src/lib.rs crates/fotella-ui/src/gallery/shell.rs` |
| `fotella-geo` | Unwired stub | No geo implementation; Places and Geotag are disabled, `crates/fotella-geo/src/lib.rs:1-4`; `crates/fotella-ui/src/gallery/shell.rs:43,755-759,879` | `rg -n 'not implemented yet|NO_PLACES|Geotag' crates/fotella-geo/src/lib.rs crates/fotella-ui/src/gallery/shell.rs` |
| `fotella-legacy` | Present and unwired | A PMP reader exists at `crates/fotella-legacy/src/lib.rs:687-714`; app and UI contain no caller | `rg -n 'read_pmp_file|fotella_legacy' crates/fotella-legacy/src/lib.rs crates/fotella-{app,ui}/src` |
| `fotella-fen` | Unwired stub | The crate says it is not implemented, `crates/fotella-fen/src/lib.rs:1-4` | `rg -n 'not implemented yet|fotella_fen' crates/fotella-fen/src crates/fotella-{app,ui}/src` |
| `fotella-video` | Present and unwired | Frame and queue contracts exist, while decoder, playback, audio, trim, transcode, and export are absent, `crates/fotella-video/src/lib.rs:1-30`; app and UI have no caller | `rg -n 'Not in this crate yet|fotella_video|capture_still' crates/fotella-video/src crates/fotella-{app,ui}/src` |

## Question 2: Picasa 3.9 parity gap

Status meanings:

- **Present and wired**: a live user action reaches the implementation.
- **Present and unwired**: implementation exists without a live desktop caller.
- **Partial**: a useful subset is wired and material Picasa behavior is missing.
- **Absent**: no implementation exists or the UI explicitly disables it.
- **Unverified**: static Rust source cannot establish the release behavior.

Requirement source keys: `L` legacy layout and command inventory; `F` `docs/features.md`; `P` ratified plan; `T` TODO; `GK` general knowledge of Picasa 3.9.

| Capability | Source | Status | Deciding code evidence | Check |
|---|---|---|---|---|
| Persistent folder library and root manager | L, F, P | Present and wired | `main` restores roots and injects `LibraryController`, `crates/fotella-app/src/main.rs:260-321,397-418` | V01 |
| Initial scan and SQLite catalogue | F, P, T | Present and wired | Background scan and sidecar projection, `crates/fotella-app/src/library_ui.rs:245-346` | V02 |
| Continuous filesystem watch | F, T, GK | Present and unwired | Watch API exists; window does not start it, `crates/fotella-app/src/library.rs:1-9,238-321` | V03 |
| Camera and folder import | L, T, GK | Partial | Mounted DCIM works; direct PTP and MTP are unsupported, `crates/fotella-app/src/library_ui.rs:548-624` | V04 |
| Folder rename, move, hide, remove, and delete workflows | L, GK | Partial | Root manager can remove a root, while menu operations remain disabled, `crates/fotella-ui/src/gallery/shell.rs:789-811` | V05 |
| Thumbnail generation, cache, and size controls | L, F | Present and wired | Live cache and toolbar sizes, `crates/fotella-app/src/thumbs.rs:286-449`; `crates/fotella-ui/src/gallery/shell.rs:744-754` | V06 |
| Folder-grouped grid and timeline | L, F, GK | Present and wired | Live shell and capture-month timeline, `crates/fotella-ui/src/gallery/shell.rs:81-239`; `crates/fotella-ui/src/gallery/timeline.rs:60-104` | V07 |
| Virtual albums | L, P, T, GK | Present and wired | Create, select, edit, and persist albums, `crates/fotella-ui/src/gallery/albums.rs:45-190`; `crates/fotella-app/src/albums.rs:120-191` | V08 |
| People and face recognition | L, P, T, GK | Absent | Face crate is a stub and People is disabled, `crates/fotella-faces/src/lib.rs:1-4`; `crates/fotella-ui/src/gallery/shell.rs:42,755-759` | V09 |
| Keywords and Tags manager | L, T, GK | Partial | Keyword chips persist; Tags command has no model, `crates/fotella-ui/src/gallery/meta.rs:43-60,277-300`; `crates/fotella-ui/src/gallery/commands.rs:458` | V10 |
| Places, GPS editing, and map view | L, P, T, GK | Partial | GPS override fields exist without geo engine or UI, `crates/fotella-edit/src/sidecar.rs:61-71`; `crates/fotella-geo/src/lib.rs:1-4`; `crates/fotella-ui/src/gallery/shell.rs:43,879` | V11 |
| Search and filters | L, F, GK | Partial | File, caption, keyword, album, star, hidden, and duplicate filters exist; People, Places, rich date, media-type, and compound facets do not, `crates/fotella-app/src/metadata.rs:650-683`; `crates/fotella-ui/src/gallery/meta.rs:132-202` | V12 |
| Stars, hidden state, captions, and capture-date override | L, T, GK | Present and wired | Metadata actions persist through the app store, `crates/fotella-app/src/metadata.rs:943-979`; dispatch at `crates/fotella-ui/src/gallery.rs:5712-5875` | V13 |
| Broad metadata properties and editing | L, P, T, GK | Partial | Properties and date adjustment exist; broad EXIF/IPTC editing and copyable metadata do not, `crates/fotella-ui/src/gallery/properties.rs:34-223` | V14 |
| Single-photo viewer | F, GK | Present and wired | File launch opens a chromeless sibling viewer, `crates/fotella-ui/src/gallery/viewer.rs:1-70`; `crates/fotella-app/src/main.rs:397-418` | V15 |
| Slideshow | L, F, GK | Present and wired | Async crossfade, pause, dwell, navigation, and failure skipping are live, `crates/fotella-ui/src/gallery/slideshow.rs:1-35,292-476` | V16 |
| Multi-select and photo tray | L, F, GK | Present and wired | Selection and tray feed export, print, and collage, `crates/fotella-ui/src/gallery.rs:3460-3492`; `crates/fotella-ui/src/gallery/commands.rs:321-330` | V17 |
| Basic fixes, tuning, text, retouch, and legacy effects | L, P, T, GK | Present and wired | Edit controls expose crop, straighten, red-eye, retouch, text, tuning, and effects, `crates/fotella-ui/src/gallery/edit_screen.rs:36-168` | V18 |
| Multi-photo batch edit | L, GK | Partial | Copy and Paste All Effects exist; general Batch Edit is disabled, `crates/fotella-ui/src/gallery/batch.rs:105-343`; `crates/fotella-ui/src/gallery/shell.rs:823` | V19 |
| Undo, redo, and restart-persistent history | L, T, GK | Present and wired | Undo and redo journals persist in sidecars and commands dispatch, `crates/fotella-edit/src/record.rs:131-219`; `crates/fotella-edit/src/sidecar.rs:20-58,120-137`; `crates/fotella-ui/src/gallery/commands.rs:467-486` | V20 |
| Duplicate discovery and handling | P, T, GK | Partial | Exact-hash groups and filter exist; import decisions, near-duplicate review, and merge do not, `crates/fotella-catalog/src/index.rs:842-914`; `crates/fotella-app/src/import.rs:13-18` | V21 |
| Picasa database and metadata migration | P, GK | Present and unwired | PMP parser exists without app or UI caller, `crates/fotella-legacy/src/lib.rs:687-714` | V22 |
| Edited JPEG and PNG export with metadata choice | P, T, GK | Present and wired | Full-resolution export, no overwrite, and metadata carry or strip exist, `crates/fotella-export/src/lib.rs:49-91,130-219`; `crates/fotella-ui/src/gallery/shell.rs:674-705` | V23 |
| Export resize, quality selection, and watermark | GK | Absent | Export has fixed JPEG quality 90 and no dimensions or watermark options, `crates/fotella-export/src/lib.rs:59-69`; `crates/fotella-ui/src/edit.rs:65-87` | V24 |
| Print and contact sheets | L, T, GK | Present and wired | Templates and production spool route are wired, `crates/fotella-ui/src/print_view.rs:122-283`; `crates/fotella-app/src/output_worker.rs:642-683` | V25 |
| Local email handoff | L, GK | Absent | E-Mail is disabled through the generic no-web refusal, `crates/fotella-ui/src/gallery/commands.rs:434-435`; `crates/fotella-ui/src/gallery/shell.rs:698-705` | V26 |
| Picture collage | L, P, GK | Present and wired | Create command opens a live collage workspace and output engine, `crates/fotella-ui/src/gallery/commands.rs:321-330`; `crates/fotella-print/src/collage.rs:30-66,142-220` | V27 |
| Poster creation | L, GK | Absent | Create > Make a Poster has no engine, `crates/fotella-ui/src/gallery/shell.rs:847` | V28 |
| Movie creation | L, P, GK | Absent | Movie is disabled and video has no decoder or export, `crates/fotella-ui/src/gallery/shell.rs:846`; `crates/fotella-video/src/lib.rs:17-21` | V29 |
| RAW decoding and development | P, T, F | Partial | Isolated worker path exists, with incomplete format and packaging proof, `crates/fotella-app/src/raw.rs:1-31,171-220`; `crates/fotella-app/src/main.rs:380-400` | V30 |
| Still-image format coverage | P, F, GK | Partial | JPEG, PNG, TIFF, and WebP decode; many admitted formats are recognition-only, `crates/fotella-image/src/ext.rs:18-55` | V31 |
| Video playback and still capture from video | P, T, F, GK | Absent | Scanner can catalogue undecoded video; video crate lacks decoder, playback, audio, trim, transcode, and export, `crates/fotella-catalog/src/scan.rs:286-353`; `crates/fotella-video/src/lib.rs:17-21` | V32 |
| Library backup and restore | L, GK | Absent | Back Up Pictures is disabled with no engine, `crates/fotella-ui/src/gallery/shell.rs:871` | V33 |
| Wallpaper and screensaver | L, GK | Absent | Desktop and screensaver commands are disabled, `crates/fotella-ui/src/gallery/shell.rs:848-869` | V34 |
| File associations, reveal, open, Trash, and restore | L, GK | Partial | macOS routes exist; Windows receives `xdg-open`; Trash is macOS-only, `crates/fotella-ui/src/gallery/desk.rs:43-106` | V35 |
| Display color management and compute backend choice | P, T | Partial | LUT and GPU device plumbing exist; live edits use CPU and the menu toggle is disabled, `crates/fotella-ui/src/gallery.rs:40-46`; `crates/fotella-ui/src/gallery/shell.rs:782-785` | V36 |
| Preferences, help, and configuration | L, GK | Partial | A performance panel exists; Help and the full Options dialog are disabled, `crates/fotella-ui/src/gallery/commands.rs:528`; `crates/fotella-ui/src/gallery/shell.rs:884-885` | V37 |
| Local HTML gallery export | L, GK | Absent | Folder > Export as HTML Page has no engine, `crates/fotella-ui/src/gallery/shell.rs:811` | V38 |
| Clean install and native package behavior | P, T | Unverified | Rust source cannot prove installer contents, registration, clean launch, or bundled RAW worker; startup tolerates a missing helper, `crates/fotella-app/src/main.rs:380-400` | V39 |

### Parity verification command key

```sh
# V01
rg -n 'LibraryController::open|add_root_path|gallery::run' crates/fotella-app/src/main.rs
# V02
rg -n 'start_scan|spawn_scan|project_all' crates/fotella-app/src/library_ui.rs
# V03
rg -n 'does not start the watcher yet|start_watch|receive_watch_event' crates/fotella-app/src/library.rs
# V04
rg -n 'Discovery::Dcim|DirectProtocol::Ptp|DirectProtocol::Mtp|import_folder' crates/fotella-app/src/library_ui.rs
# V05
rg -n 'Remove from Library|Hide Folder|Move Folder|Delete Folder' crates/fotella-ui/src/gallery/shell.rs
# V06
rg -n 'ThumbCache::open|Small Thumbnails|Normal Thumbnails' crates/fotella-app/src/thumbs.rs crates/fotella-ui/src/gallery/shell.rs
# V07
rg -n 'folder-grouped|capture_months|TimelineOpen' crates/fotella-ui/src/gallery/shell.rs crates/fotella-ui/src/gallery/timeline.rs
# V08
rg -n 'create_album|change_membership|fotella-albums.ini' crates/fotella-ui/src/gallery/albums.rs crates/fotella-app/src/albums.rs crates/fotella-app/src/metadata.rs
# V09
rg -n 'not implemented yet|NO_PEOPLE|People Manager' crates/fotella-faces/src/lib.rs crates/fotella-ui/src/gallery/shell.rs
# V10
rg -n 'add_keywords|Cmd::Tags|NO_TAGS' crates/fotella-ui/src/gallery/meta.rs crates/fotella-ui/src/gallery/commands.rs
# V11
rg -n 'KEY_GPS|not implemented yet|NO_PLACES|Geotag' crates/fotella-edit/src/sidecar.rs crates/fotella-geo/src/lib.rs crates/fotella-ui/src/gallery/shell.rs
# V12
rg -n 'fn search|text_albums|StarredOnly|duplicates_only' crates/fotella-app/src/metadata.rs crates/fotella-ui/src/gallery/meta.rs
# V13
rg -n 'set_capture_date|ToggleStar|ToggleHidden|Caption' crates/fotella-app/src/metadata.rs crates/fotella-ui/src/gallery.rs
# V14
rg -n 'Properties|AdjustDate|camera|capture date' crates/fotella-ui/src/gallery/properties.rs
# V15
rg -n 'single-file viewer|struct Viewer|viewer:' crates/fotella-ui/src/gallery/viewer.rs crates/fotella-app/src/main.rs
# V16
rg -n 'struct Slideshow|toggle_pause|change_dwell|SlideshowStart' crates/fotella-ui/src/gallery/slideshow.rs crates/fotella-ui/src/gallery/commands.rs
# V17
rg -n 'selection|tray\(|collage_offer|ExportTray' crates/fotella-ui/src/gallery.rs crates/fotella-ui/src/gallery/commands.rs
# V18
rg -n 'const BASIC|const TUNING|EFFECTS|Redeye|Retouch|Text' crates/fotella-ui/src/gallery/edit_screen.rs crates/fotella-ui/src/gallery.rs
# V19
rg -n 'paste_adjustments|Batch Edit' crates/fotella-ui/src/gallery/batch.rs crates/fotella-ui/src/gallery/shell.rs
# V20
rg -n 'journal: Vec|redo: Vec|UNDO_SECTION_PREFIX|REDO_SECTION_PREFIX|Cmd::Undo' crates/fotella-edit/src/record.rs crates/fotella-edit/src/sidecar.rs crates/fotella-ui/src/gallery/commands.rs
# V21
rg -n 'exact_duplicates|duplicates_only|never records.*duplicate' crates/fotella-catalog/src/index.rs crates/fotella-ui/src/gallery/meta.rs crates/fotella-app/src/import.rs
# V22
rg -n 'read_pmp_file|fotella_legacy' crates/fotella-legacy/src/lib.rs crates/fotella-{app,ui}/src
# V23
rg -n 'ExportFormat|MetadataPolicy|Export Picture|Export Album' crates/fotella-export/src/lib.rs crates/fotella-ui/src/gallery/shell.rs
# V24
rg -n 'quality of 90|fn export\(|watermark|resize' crates/fotella-export/src/lib.rs crates/fotella-ui/src/edit.rs
# V25
rg -n 'TEMPLATES|ContactSheet|OutputWorker::production' crates/fotella-ui/src/print_view.rs crates/fotella-app/src/output_worker.rs
# V26
rg -n 'Cmd::Email|E-Mail|NO_WEB' crates/fotella-ui/src/gallery/commands.rs crates/fotella-ui/src/gallery/shell.rs
# V27
rg -n 'collage_offer|layout_collage|Picture Collage' crates/fotella-ui/src/gallery/commands.rs crates/fotella-print/src/collage.rs crates/fotella-ui/src/gallery/shell.rs
# V28
rg -n 'Make a Poster|No poster engine' crates/fotella-ui/src/gallery/shell.rs
# V29
rg -n 'No movie maker|Not in this crate yet' crates/fotella-ui/src/gallery/shell.rs crates/fotella-video/src/lib.rs
# V30
rg -n 'isolated worker|RAW support unavailable|WorkerLimits' crates/fotella-app/src/raw.rs crates/fotella-app/src/main.rs crates/fotella-image/src/raw/isolated.rs
# V31
rg -n 'DECODABLE_EXTENSIONS|RASTER_EXTENSIONS|recognition-only' crates/fotella-image/src/ext.rs
# V32
rg -n 'VideoUndecoded|no video decoder|Not in this crate yet' crates/fotella-catalog/src/scan.rs crates/fotella-video/src/lib.rs
# V33
rg -n 'Back Up Pictures|No backup engine' crates/fotella-ui/src/gallery/shell.rs
# V34
rg -n 'Set as Desktop|Screensaver|Configure Screensaver' crates/fotella-ui/src/gallery/shell.rs
# V35
rg -n 'xdg-open|can_trash|file association' crates/fotella-ui/src/gallery/desk.rs crates/fotella-ui/src/gallery/shell.rs
# V36
rg -n 'every operation runs on the CPU|Use Color Management|no GPU kernel' crates/fotella-ui/src/gallery.rs crates/fotella-ui/src/gallery/shell.rs crates/fotella-edit/src/backend.rs
# V37
rg -n 'HelpContents|No help pages|Options\.\.\.' crates/fotella-ui/src/gallery/commands.rs crates/fotella-ui/src/gallery/shell.rs
# V38
rg -n 'Export as HTML Page|No HTML export' crates/fotella-ui/src/gallery/shell.rs
# V39
rg -n 'RAW support unavailable|fotella-raw-worker' crates/fotella-app/src/main.rs scripts/build-app.sh
```

Matrix size: **39 capabilities**. Current distribution is **14 present and wired, 2 present and unwired, 13 partial, 9 absent, and 1 unverified**. This is a sizeable application with a working editing and library spine. It is not a one-for-one Picasa replacement because 25 of 39 audited capability groups remain incomplete, disconnected, absent, or unverified.

## Exact engineering work remaining for 1:1 replacement

1. Close destructive-operation safety first: fix the import erase identity race, journal photo moves and run recovery at startup, lock folder sidecars across processes, bound sidecar input, distinguish corrupt output records from torn writes, and cancel timed-out spool children. Evidence: F1 through F7.
2. Wire continuous library maintenance: start watchers for every root, apply events on the UI tick, and prove overflow, disconnect, rename, and remount recovery. Evidence: V03.
3. Complete acquisition: add PTP and MTP, per-photo import selection, duplicate decisions, destination naming and folder rules, metadata entry during import, and a safe erase confirmation flow. Evidence: V04 and V21.
4. Build People: face detection, embeddings or another local identity representation, clustering, labels, manual correction, People search, People Manager, durable metadata, and Picasa name-tag migration. Evidence: V09 and V22.
5. Build Places: ingest EXIF GPS, index coordinates, provide map and manual geotag controls, support coordinate correction and removal, and choose a maintained map source that does not depend on dead Google services. Evidence: V11.
6. Finish organization: add a Tags manager, richer metadata editing, date and media filters, compound search, folder descriptions and sort modes, and reviewed duplicate resolution. Evidence: V05, V10, V12, V14, and V21.
7. Finish media coverage: decode every advertised still format or stop cataloguing it as displayable, package and version the RAW helper, then add video decode, playback, audio, trim, still capture, transcoding, and movie export. Evidence: V29 through V32.
8. Match output workflows: add export dimensions, JPEG quality, watermarking, local mail-client handoff, posters, HTML gallery export, and the missing general batch editor. Evidence: V19, V24, V26, V28, and V38.
9. Add local continuity and desktop integration: library backup sets and restore, wallpaper, screensaver, Photo Viewer registration, Windows shell and Recycle Bin adapters, and Linux Trash. Evidence: V33 through V35.
10. Make performance and color claims true: implement GPU kernels for selected operations or remove the choice, retain compositor measurements, and expose verified display color management. Evidence: V36.
11. Wire the existing Picasa PMP reader into an import and migration workflow with preview, conflict handling, idempotence, and rollback. Evidence: V22.
12. Prove release artifacts on clean macOS, Windows, and Linux machines, including the RAW worker, icons, file associations, first launch, upgrade, uninstall, and damaged-config recovery. Evidence: V39.

## Six-month pre-mortem

Assume Fotella 1.0 was declared ready on 2026-11-07 and failed by 2027-05-07.

| Rank | Failure mode | Likelihood x impact | Code-grounded causal chain |
|---:|---|---|---|
| 1 | Users rejected the parity claim after finding familiar Picasa workflows missing | High x high | People and geo crates are stubs, movie and backup commands are disabled, video lacks playback, and export controls are incomplete: `crates/fotella-faces/src/lib.rs:1-4`; `crates/fotella-geo/src/lib.rs:1-4`; `crates/fotella-ui/src/gallery/shell.rs:841-879`; `crates/fotella-video/src/lib.rs:17-21`; `crates/fotella-export/src/lib.rs:59-69` |
| 2 | Libraries drifted from disk and users stopped trusting the catalogue | High x high | A full watcher seam exists but the window never starts it: `crates/fotella-app/src/library.rs:1-9,238-321` |
| 3 | A destructive workflow lost or stranded user data | Medium x critical | Erase validates then deletes by pathname, and move recovery has no production caller: `crates/fotella-app/src/import.rs:1504-1579`; `crates/fotella-app/src/metadata.rs:456-493,825-889` |
| 4 | Windows reviews reported broken basic shell behavior | High x medium | Reveal and Open invoke `xdg-open` outside macOS, and Trash refuses every non-macOS platform: `crates/fotella-ui/src/gallery/desk.rs:43-106` |
| 5 | Concurrent sessions overwrote edits or failed saves unpredictably | Medium x high | Folder-wide sidecars have no cross-process lock and cleanup can unlink another process's staged file: `crates/fotella-app/src/edits.rs:11-17,527-563`; `crates/fotella-app/src/sidecar.rs:154-167` |
| 6 | Release packages silently lacked RAW support | Medium x high | Startup accepts a missing worker and disables RAW: `crates/fotella-app/src/main.rs:380-400` |
| 7 | Printing produced duplicates or accumulated stuck resources | Medium x medium | CUPS timeouts abandon live workers, while corrupt final journal records can be truncated and restored as unknown: `crates/fotella-print/src/spool/unix.rs:231-343`; `crates/fotella-app/src/output_worker.rs:397-460` |
| 8 | Performance and color-management claims damaged credibility | High x medium | The selected GPU backend performs no edit work, the color toggle is disabled, and compositor coverage is empty: `crates/fotella-ui/src/gallery.rs:40-46`; `crates/fotella-ui/src/gallery/shell.rs:782-785`; `crates/fotella-app/src/main.rs:454-471` |

Verification commands for the ranked causes are F1 through F11 and V03, V09, V11, V24, V29, V33, V35, and V36 above.

First-order effects of a premature 1.0 declaration would include support requests for disabled menu commands, stale libraries, platform-specific failures, and migration loss. The next effect would be pressure to patch compatibility and safety while preserving a public 1.0 contract. That pressure would slow the missing feature work and make sidecar, index, and packaging changes harder to reverse. Over time, users would treat green unit tests as disconnected from desktop reliability because the tests cover many library contracts without proving that the UI starts those subsystems.

## Verdict

**Not ready.** Three findings decide the ruling:

1. Core Picasa capabilities remain absent or disconnected. People, Places, video and movie creation, backup and restore, full import behavior, and several output and desktop workflows are not shipped.
2. User-reachable destructive paths carry unresolved data-integrity hazards. Import erasure has a check-to-unlink race, interrupted photo moves have no startup recovery caller, and cross-process sidecar writes can lose edits.
3. Passing workspace tests cannot establish product parity or release readiness while the watcher is unwired, platform shell behavior is incomplete, RAW packaging is unproved, and multiple GUI and corpus checks depend on ignored execution.

A future readiness review should require all P0 safety work, every parity row moved to Present and wired or explicitly removed from the product's parity claim, clean-install passes on each target OS, and live GUI scenarios for import, external file changes, edit persistence, export, print, crash recovery, and restart.
