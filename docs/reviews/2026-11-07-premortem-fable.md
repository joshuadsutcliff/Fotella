
# Pre-mortem and Picasa 3.9 parity audit, seat `fable`, head `08b7d96`

Seat: `fable` (Claude Code conductor, Opus 5.5, with four read-only researcher workers whose claims were re-checked where they decide a finding). Audited head `08b7d96cc09d1a36b31233e5813b0e0254187e41` of `main` in `/Users/josh/Github/fotella`. No other seat's note was read. All paths are relative to the repository root; commands run from it.

Ruling key for severity: **S1** can lose or corrupt user data, or blocks the 1.0 definition outright; **S2** a stated 1.0 capability is missing, unwired or misleading; **S3** defect or debt that does not by itself block 1.0.

## 1. Verification result (shared log)

Source: `/Users/josh/.hermes/cache/scratch/fotella-1p0/premortem/verify.log`, head line `08b7d96cc09d1a36b31233e5813b0e0254187e41`, started 2026-11-07 20:42:42, finished 21:02:48, `PREMORTEM_VERIFY_DONE` present.

| Step | Quoted result |
|---|---|
| `scripts/build-app.sh` | `BUILD_EXIT=0`; `built: .../target-p7/debug/fotella` and `built: .../target-p7/debug/fotella-raw-worker` |
| `cargo test --workspace --no-fail-fast` | `WORKSPACE_TEST_EXIT=0` |
| `cargo test --workspace -- --ignored --no-fail-fast` | `IGNORED_TEST_EXIT=101` |
| Summed result lines | `passed=1840 failed=40 ignored=47` |
| Declarations | `declarations=1800` |

The log's sum spans both passes. Split by pass (`awk` over `test result` lines between the section markers): the default pass is **1833 passed, 0 failed, 47 ignored**; the ignored pass is **7 passed, 40 failed**.

**The 40 failing tests, all in the `--ignored` pass:**

- 36 need `FOTELLA_RAW_CORPUS`, which was not set:
  - `fotella-app` `raw::tests::corpus_vendor_{sony,panasonic,om_system,sigma,google,fujifilm,olympus,pentax,nikon}_maps_to_the_isolated_worker` and `corpus_raw_families_map_to_the_isolated_worker` (10, panic at `crates/fotella-app/src/raw.rs:436`).
  - `fotella-app` `phase0_integrity_e2e`: `row_0_4_dng_edit_restart_reopen_v2_editable_and_export`, `row_0_4_preview_to_export_pixel_check_dng`, `row_0_4_preview_to_export_pixel_check_raf`, `row_0_4_raf_edit_restart_reopen_v2_editable_and_export` (4).
  - `fotella-image` `raw_corpus_rows`: `cr3_body_canon_eos_{r5_mark_ii,m50,90d,250d,r100,r5,r10,r50,r,m6_mark_ii,r6,r6_mark_ii,r7,r8,rebel_sl3,rp}` (16).
  - `fotella-image` `raw_worker`: `{orf,arw,nef,rw2,pef}_measured_reservation_admits_worker_decode`, `full_frame_cr3_measured_reservation_admits_worker_decode` (6).
- 2 need `FOTELLA_ORACLE_PYTHON`: `fotella-print` `pdf_conformance` `oracle_control_passes_and_the_three_negatives_fail_through_the_real_writer`, `oracle_every_page_of_a_multi_page_document_passes`.
- 1 needs `FOTELLA_CUPS_QUEUE`: `fotella-print` `unix_spool` `live_cups_submission_and_lookup`.
- 1 is a stale test: `fotella-edit` `increment6_float_reference` `unported_v2_op_returns_not_in_render_version` panics "no unported v2 op exists to exercise" (`crates/fotella-edit/tests/increment6_float_reference.rs:1024`). It cannot pass by construction any more and should be deleted or rewritten.

**Ruling.** The default suite is green. The 39 environmental failures are not product defects, but they mean **this measurement proves nothing about real-camera RAW decode, PDF conformance against the oracle, or a real print job**. Every corpus row for Canon CR3, Sony, Nikon, Fujifilm and the rest failed for want of the corpus, so RAW on real files is unverified at this head. A 1.0 claim needs that pass run with the corpus set.

**Count findings.**

- The test-result total (1880 in the default pass) exceeds the 1800 `#[test]` declarations. That is consistent with doc tests and macro-generated rows (16 CR3 bodies fail as 16 tests); `rg -c '#\[ignore' crates` gives 32 lines, 29 real attributes, against 47 ignored results. I did not attribute the difference test by test: **unverified**.
- **Prose contradicts the log.** `README.md:120-121` and `docs/features.md:163-164` cite 789 passed (Linux) and 775 passed (Windows), each with 11 ignored. Those are dated 2026-11-01 legs, and the head now runs 1833 passed with 47 ignored. The figures are stale, and both files present them as the state of the suite.

## 2. Question 1: what is broken, half-wired or unsafe

### 2.1 Wiring: what the running binary can reach

The binary is `fotella` from `crates/fotella-app/src/main.rs`. Its crate graph decides the outer boundary of what a user can reach.

`cargo tree -p fotella-app -e normal --prefix none | grep -o '^fotella-[a-z-]*' | sort -u` prints exactly: `fotella-app, catalog, core, edit, export, gpu, image, print, thumb, ui`.

| Crate | Reachable | Entry from app or ui | Command |
|---|---|---|---|
| fotella-core | yes | `crates/fotella-app/src/main.rs:208` panic log; `:646` `Settings::try_load` | `rg -n 'fotella_core::' crates/fotella-app/src/main.rs` |
| fotella-catalog | yes | `crates/fotella-app/src/main.rs:322` `CatalogIndex::open`; `crates/fotella-app/src/library_ui.rs:293` `spawn_scan` | `rg -n 'CatalogIndex::open\|spawn_scan' crates/fotella-app/src` |
| fotella-thumb | yes | `crates/fotella-app/src/thumbs.rs:291` `ThumbCache::open_with_governor` | `rg -n 'ThumbCache::open' crates/fotella-app/src/thumbs.rs` |
| fotella-image | yes | `crates/fotella-app/src/thumbs.rs:382` `decode_file_governed` | `rg -n 'fotella_image::' crates/fotella-app/src/thumbs.rs` |
| fotella-edit | yes | `crates/fotella-app/src/edits.rs:372` `read_record`, `:598` `write_record`; open a photo via `crates/fotella-ui/src/gallery.rs:5839` `Message::Edit` | `rg -n 'fotella_edit::(read\|write)_record' crates/fotella-app/src/edits.rs` |
| fotella-export | yes | `crates/fotella-app/src/edits.rs:602` `export`; File > Export Picture to Folder, `crates/fotella-ui/src/gallery.rs:5528` | `rg -n 'Message::Export' crates/fotella-ui/src/gallery.rs` |
| fotella-print | yes | `crates/fotella-app/src/output_worker.rs:1137` `write_pdf_observed`; File > Print, `crates/fotella-ui/src/gallery.rs:10251` `print_open` | `rg -n 'fotella_print' crates/fotella-app/src/output_worker.rs` |
| fotella-gpu | device only | `crates/fotella-app/src/main.rs:360` `GpuContext::new`; no pixel kernel ever dispatched (2.2 F5) | `rg -n 'fotella_gpu::' crates/fotella-app/src crates/fotella-ui/src` |
| fotella-legacy | **no** | none | `rg -n 'fotella_legacy' crates/fotella-app crates/fotella-ui` prints nothing |
| fotella-video | **no** | none | same command with `fotella_video`, prints nothing |
| fotella-agent, fotella-ai-core | **no** | none | same command, prints nothing |
| fotella-faces, geo, cloud, fen, ai-local, ai-cloud | **no**, and empty | each `src/lib.rs` is 4 lines, "is not implemented yet" | `cat crates/fotella-faces/src/lib.rs` |

**Finding W1 (S2). Four closed, tested crates have no caller.** Their tests are not coverage of the product.

- `crates/fotella-legacy/src/lib.rs:1` is a read-only reader of the legacy application's `db3/*.pmp` column store (`imagedata`, `catdata`, `albumdata`; `read_pmp_file` at `:697`, `KNOWN_PMP_COLUMNS` at `:814`). It is the only migration path from a real Picasa library, and nothing in the File menu reaches it. 6 tests. It does not read per-folder `.picasa.ini` either: `rg -n '\.ini\|\.picasa' crates/fotella-legacy/src/lib.rs` prints nothing. (The app has a separate legacy INI hook; `crates/fotella-app/src/main.rs:316-318` sets the legacy courtesy file name to `None`, so that path is off as well.)
- `crates/fotella-video/src/lib.rs:17` states it has no decoder, playback, audio, trim, transcoding or export. 7 tests.
- `crates/fotella-agent` (MCP server, own `src/main.rs`) and `crates/fotella-ai-core` (provider traits, no model runtime). 15 tests between them.

**Finding W2 (S2). The filesystem watcher is built and never started.** `crates/fotella-catalog/src/watch.rs:19` implements it; `crates/fotella-app/src/library.rs:245` `start_watch` has no product caller and the module doc at `crates/fotella-app/src/library.rs:8` says "it does not start the watcher yet". Command: `rg -n 'start_watch' crates/fotella-app/src crates/fotella-ui/src` returns only the definition. A file added, renamed or deleted outside Fotella is invisible until a rescan. Picasa's defining behaviour is that watched folders stay current.

**Finding W3 (S3). Folder exclusion exists in the scanner and has no caller.** `crates/fotella-catalog/src/scan.rs:207` `pub fn exclude`; `rg -n '\.exclude\(' crates --glob '!**/tests/**'` prints nothing. `docs/features.md` lists "honouring exclusions" under what works; a user cannot set one.

**Finding W4 (S3). `recover_move` has no binary caller.** `crates/fotella-app/src/metadata.rs` near line 495 carries `#[allow(dead_code)] // no binary caller yet`. A crash between the hard link and the unlink of a Cut+Paste move (`crates/fotella-app/src/metadata.rs:845-851`) leaves two directory entries that only a test seam repairs. Command: `rg -n 'no binary caller' crates/fotella-app/src/metadata.rs`.

### 2.2 Broken or unsafe in code that is reached

**F1 (S1). Erase-from-card does not re-check the destination copy.** `crates/fotella-app/src/import.rs:1517-1602` `Importer::erase` checks that erase was requested, that the shoot is eligible, that each entry is `Cataloged`, and that the *source* is unchanged (re-stat, BLAKE3 when ambiguous). It takes only the source from the intent, `let (source, _) = self.intent_of(shoot, entry)?;` at `:1533`, and then unlinks the source at about `:1575`. Nothing re-reads or even stats the imported file. Erase is a separate, later user step (`crates/fotella-app/src/library_ui.rs:628`). If the destination copy is deleted, moved or damaged between import and erase (another app, a sync client, a failing disk), the card original is unlinked anyway. Command: `sed -n 1517,1602p crates/fotella-app/src/import.rs | rg -n 'dest|remove_file'` shows one `remove_file(&source.path)` and no destination check. This is the one path in the code that removes a user's only copy of a photo. Read from code, not reproduced.

**F2 (S1, plausible). Two sidecar writers share no lock.** `SidecarMetadata::write` at `crates/fotella-app/src/metadata.rs:270-280` is load, modify, publish with no lock spanning the three steps (the only `Mutex` in the file guards the index, `:78`). `SidecarEdits` serialises per folder through its own `slots` map, `crates/fotella-app/src/edits.rs:83` and `:484`. The two are built separately (`crates/fotella-app/src/main.rs:326` and `:431`) and write the same `.fotella.ini`. A star or caption write that overlaps an edit save in the same folder can publish a file that drops the other's change. Each publish is atomic (`crates/fotella-app/src/sidecar.rs:100-120`: temp, `sync_all`, rename, directory fsync), so the file is never torn, but an update can be lost silently. `crates/fotella-app/src/sidecar.rs:21-24` also states two Fotella processes are not coordinated. Command: `rg -n 'Mutex' crates/fotella-app/src/metadata.rs crates/fotella-app/src/sidecar.rs`. Whether the two writes run on different threads at the same moment was not reproduced.

**F3 (S2). A corrupt or newer index stops the app before a window opens.** `crates/fotella-app/src/main.rs:322-323` opens the index with `.with_context(...)?`; the catalog returns `SchemaTooNew` or `SchemaUnusable` (`crates/fotella-catalog/src/index.rs:1147-1180`), and no quarantine-and-rebuild path exists (`rg -n -i 'quarantine' crates/fotella-app/src crates/fotella-catalog/src` prints nothing). The index is described as a rebuildable projection, and the user's recourse is to find and delete `library.sqlite` by hand. Read from code, not run.

**F4 (S2). Cut+Paste cannot cross volumes or reach exFAT, and a partial batch drops the rest.** The move is `std::fs::hard_link` then `remove_file` (`crates/fotella-app/src/metadata.rs:845-851`), so EXDEV fails with no copy fallback (no data loss). The paste loop stops at the first failure and clears the clipboard (`crates/fotella-ui/src/gallery/clipboard.rs:108-139`). Command: `sed -n 845,851p crates/fotella-app/src/metadata.rs`.

**F5 (S2). The CPU/GPU choice in Settings is honoured nowhere.** Every render passes an error for the GPU backend: preview at `crates/fotella-ui/src/gallery.rs:6809` and `:6922` (`gpu: Err(&no_gpu)`), export at `crates/fotella-app/src/edits.rs:307` and `:415` (`gpu: Err("export runs the canonical CPU kernels")`). Command: `rg -n 'gpu: Err' crates/fotella-ui/src/gallery.rs crates/fotella-app/src/edits.rs`. The five WGSL kernels at `crates/fotella-gpu/src/lib.rs:216` are reachable only from tests. The panel reports this honestly per node, which is good, but the TODO's 1.0 item "CPU or GPU execution, user selectable" is a selector with one real option.

**F6 (S2). The colour-managed display path cannot arm.** `crates/fotella-image/src/display.rs:351` `pub const COMPOSITOR_OBSERVATIONS: &[CompositorObservation] = &[];` and `crates/fotella-ui/src/display.rs:121-129` returns `Unproven` when no observation matches, so every platform takes the sRGB fallback; View > Use Color Management is drawn disabled. Command: `rg -n 'COMPOSITOR_OBSERVATIONS' crates/fotella-image/src/display.rs`. A wide-gamut Mac shows sRGB-assumed pixels.

**F7 (S2). Delete is macOS only.** `crates/fotella-ui/src/gallery/desk.rs:90` `can_trash` is `cfg!(target_os = "macos")`; Windows and Linux refuse with "supported on macOS only in this build". Undo Delete is an in-memory `Vec` (`crates/fotella-ui/src/gallery.rs:6350`), so it does not survive a restart. Command: `sed -n 88,102p crates/fotella-ui/src/gallery/desk.rs`. Under the amended milestone (1.0 = macOS desktop) this is in scope for 1.0.1, not 1.0.

**F8 (S3). Straighten runs after crop.** `crates/fotella-edit/src/render.rs:166-184` loops in "canonical order: rotate, crop, straighten", so a crop cannot trim straighten's transparent corners. Open as a `[1.0]` item in `docs/TODO.md`. Command: `sed -n 166,184p crates/fotella-edit/src/render.rs`.

**F9 (S3). Panic sites on user paths.** Product-code counts (approximate, `#[cfg(test)]` stripped): fotella-app 11 `unwrap`, 8 `expect`; fotella-ui 16 `unwrap`, 7 `expect`. Most are invariant `expect`s. Two are real: thread spawn `expect` at `crates/fotella-ui/src/loader.rs:334` and `crates/fotella-app/src/output_worker.rs:719`, and a slice `try_into().unwrap()` at `crates/fotella-app/src/output_worker.rs:387` that panics on a short worker message. 40 `unsafe` sites across ui and image are FFI with SAFETY comments; not reviewed. The "panics at surface setup" over ssh on Windows (`docs/features.md`) was not located in code: **unverified**.

**F10 (S3). Dead code still present.** `with_fault` at `crates/fotella-app/src/edits.rs:245` and `no_fault` at `crates/fotella-app/src/sidecar.rs:56`, both `#[allow(dead_code)]`, both open `[1.0]` TODO items. Command: `rg -n 'fn with_fault|fn no_fault' crates/fotella-app/src`.

**F11 (S2). CI is manual and has no green hosted run.** `.github/workflows/ci.yml:14-15` is `"on": workflow_dispatch:` only. The TODO's first `[1.0]` item is CI on every push on three platforms. Command: `sed -n 14,15p .github/workflows/ci.yml`.

**F12 (S2). Prose claims the code contradicts.**

- `README.md:32`: "The workspace version is 1.0.0 because the 1.0 feature set is on `main`". At this head the open `[1.0]` items include inline rename (`crates/fotella-ui/src/gallery/commands.rs:453` returns `off("Renaming photos is not built yet")`), keyboard ratings, accessibility labels, roles and focus order (`rg -c 'accesskit' crates/fotella-ui/src` prints nothing), cancellable operations, duplicate detection on import (`crates/fotella-app/src/import.rs:14-15`: "this engine never records `duplicate`"), colour-managed RAW and CI. The claim is false at this head.
- `docs/features.md` says the toolbar search "matches caption, keywords, file name and album title" and that the tooltip is stale; the menu text at `crates/fotella-ui/src/gallery/shell.rs:767` still says file names and captions only. Users read the tooltip.
- `bound: false` rows (`crates/fotella-ui/src/gallery/commands.rs:176,183,197,200,219,220,251,259`: Cmd+O, Cmd+M, F2, Cmd+S, Cmd+P, Cmd+E, Cmd+T, F1) print a shortcut beside a menu item that, for Add File, Import From and Print, does work when clicked. The shortcuts window omits unbound rows (`crates/fotella-ui/src/gallery/commands.rs:322` `.filter(|c| c.bound)`). Whether the key handler at `crates/fotella-ui/src/gallery.rs:8591` `on_key` also ignores them was not traced: **unverified**. A related test defect: `crates/fotella-ui/src/gallery.rs:14762-14763` asserts "Every unbound row is disabled whatever the state". Print is unbound (`commands.rs:219`), yet `Cmd::Print` returns `Some(Message::PrintOpen)` when an output engine is configured (`commands.rs:456-463`). So the test's invariant is false in a reachable state, and the test checks only the state it builds. Command: `sed -n 456,463p crates/fotella-ui/src/gallery/commands.rs`. Severity S3.

## 3. Question 2: the Picasa 3.9 parity gap

### 3.1 How the parity list was built

No parity matrix exists in the repository. The list was built from three sources, in this order of authority:

1. The legacy layout spec, `docs/2026-10-17-legacy-ui-layout-spec.md`, and the menu tree the code itself draws in `crates/fotella-ui/src/gallery/shell.rs`. The menus mirror the legacy application item for item, so every disabled item is a parity row the code already names.
2. The edit model: the `Op` enum at `crates/fotella-edit/src/op.rs:1396-1450` and the effect tiles at `crates/fotella-ui/src/gallery.rs:202-218`.
3. **General knowledge of Picasa 3.9, marked [GK].** Picasa 3.9 (2011) added effects beyond the classic twelve (vignette, cross process, Lomo-ish, Holga-ish, HDR-ish, pixelate, posterize, invert, infrared, and others) and shipped face recognition, geotagging with a map, movie maker, and `.picasaoriginals` backups. These rows are not grounded in a repository document; each is decided by code, but that the row belongs on the list rests on my knowledge.

**Excluded by instruction:** Google web services (Web Albums upload and sync, Picnik, Order Prints, Blogger, Google+, Download Name Tags, Check for Updates, online help) and optical disc burning (Make a Gift CD).

**Excluded by me, with the defence:**

- E-mail as a mail-client handoff is **kept** as a row: Picasa could hand a resized photo to the local mail client, which is not a Google service. Only the Gmail route is excluded.
- Scanner import (TWAIN/WIA) is **kept** but ranked low; it is a local capability, not a web one.
- Screensaver and desktop wallpaper are **kept**: they are local OS integrations, small, and both are drawn as disabled menu items, so the code itself treats them as in scope.
- Picasa's Windows-only Photo Viewer file association is folded into the "single-file viewer" row.

Nothing else was excluded.

### 3.2 Parity table

W = present and wired. U = present and unwired. P = partial. A = absent.

| Capability | Status | Deciding citation |
|---|---|---|
| Watched folders: add, remove | W | `crates/fotella-ui/src/gallery.rs:4674`, `:4676` |
| Watched folders stay current (live watch) | U | `crates/fotella-app/src/library.rs:245`, no caller (W2) |
| Folder exclusion | U | `crates/fotella-catalog/src/scan.rs:207`, no caller (W3) |
| Folder tree view | P | flat list; `crates/fotella-ui/src/gallery/shell.rs:980` "No tree view yet" |
| Sort folders and photos | P | date only; `crates/fotella-ui/src/gallery/shell.rs:163` "Folders sort by date only" |
| Timeline | W | `crates/fotella-ui/src/gallery/timeline.rs:71` |
| Search by name, caption, keyword | W | `crates/fotella-ui/src/metadata.rs:112` `SearchQuery` |
| Search by date range, colour, face | A | `rg -n -i 'dominant\|colou?r search' crates/fotella-ui/src` prints nothing |
| Stars, captions, hidden | W | `crates/fotella-ui/src/gallery/shell.rs:135`, `:139`; `crates/fotella-ui/src/gallery/meta.rs:277` |
| Tags panel and keyword entry | P | keywords saved at `crates/fotella-ui/src/gallery/meta.rs:308`; Tags panel off, `shell.rs:44` NO_TAGS |
| Virtual albums, export album | W | `crates/fotella-ui/src/gallery/albums.rs:101` |
| Duplicate finder (exact) | W | `crates/fotella-ui/src/gallery/meta.rs:175` |
| Picture properties, EXIF, histogram | W | `crates/fotella-ui/src/gallery/properties.rs:194`; `crates/fotella-ui/src/gallery/edit_screen.rs:1366` |
| Adjust date and time | W | sidecar only, `crates/fotella-app/src/metadata.rs:780-798` |
| Rename one photo, batch rename | A | `crates/fotella-ui/src/gallery/commands.rs:453` |
| Move or copy between folders | P | in-app Cut/Copy/Paste, same volume only (F4); no drag and drop |
| New folder, move folder, delete folder | A | disabled in `crates/fotella-ui/src/gallery/shell.rs` Folder menu |
| Delete to Trash with undo | P | macOS only, session-only undo (F7) |
| Import from mounted card or camera volume | W | `crates/fotella-ui/src/gallery.rs:4667`; `crates/fotella-app/src/import.rs` |
| Import duplicate skip | A | `crates/fotella-app/src/import.rs:14-15` |
| Import from PTP/MTP device | A | `crates/fotella-app/src/library_ui.rs:599-600` refuses |
| Import from scanner | A | `rg -n -i 'twain\|wia\|sane' crates/fotella-app/src crates/fotella-ui/src` prints nothing |
| JPEG, PNG, TIFF, WebP | W | `crates/fotella-image/src/ext.rs:32` `DECODABLE_EXTENSIONS` |
| RAW | W, needs worker | `crates/fotella-app/src/raw.rs:66-82`; warns and continues if absent, `main.rs:381-392` |
| GIF, BMP, PSD, HEIC | A (recognised, not decoded) | `crates/fotella-image/src/ext.rs:38-41` |
| Video in the library (thumbnail, play) | A | `crates/fotella-catalog/src/scan.rs:391-393` "no video decoder"; fotella-video unwired |
| People: face detection, name tags | A | `crates/fotella-faces/src/lib.rs` empty stub |
| Places: geotag read, map, geotag tool | A | `crates/fotella-geo/src/lib.rs` empty stub |
| Basic Fixes: crop, straighten, red eye (manual), Lucky, auto contrast, auto colour, retouch, text, fill light | W | `crates/fotella-ui/src/gallery/edit_screen.rs:668-687`, `:1061` |
| Red eye automatic detection | A | unverified beyond the manual tool at `edit_screen.rs:671` |
| Crop aspect presets | W | `crates/fotella-ui/src/gallery/batch.rs:2` |
| Tuning: highlights, shadows, colour temperature, neutral picker | W | `crates/fotella-ui/src/gallery/edit_screen.rs:61`, `:65` |
| Auto tuning | A | `crates/fotella-ui/src/gallery/edit_screen.rs:66` disabled |
| Classic 12 effects | W | `crates/fotella-ui/src/gallery.rs:203-217` |
| 3.9 effects [GK]: about 24 (vignette, cross process, Lomo-ish, Holga-ish, HDR-ish, pixelate, posterize, invert, infrared, duotone, border, cinemascope, 1960s, heat map, pencil sketch, neon, comic, boost, soften, focal zoom, others) | A | `crates/fotella-edit/src/op.rs:1396-1450` has 25 variants, none of these; `rg -n 'Vignette\|Pixelate\|Posterize' crates/fotella-edit/src/op.rs` prints nothing |
| Undo, redo across restart | W | `crates/fotella-app/src/edits.rs` journal |
| Revert, non-destructive edits | W | sidecar only, `crates/fotella-app/src/edits.rs:6` |
| Save edit into a new file with original kept | P | Export only; Save disabled, `crates/fotella-ui/src/gallery/commands.rs:454` |
| Batch edit | P | copy and paste of effects only; Batch Edit menu disabled |
| Export JPEG or PNG | P | `crates/fotella-app/src/edits.rs:804-806`; no resize, JPEG quality fixed at 90, `crates/fotella-export/src/lib.rs:64`; no watermark |
| Print with layouts, PDF | W (spool unverified on a real printer) | `crates/fotella-print/src/spool/unix.rs:320` `lp`; `crates/fotella-ui/src/print_view.rs:295` |
| Picture collage | W | `crates/fotella-ui/src/collage_view.rs` |
| Slideshow | P | `crates/fotella-ui/src/gallery/slideshow.rs`; transitions and music unverified |
| Compare two photos, full screen, viewer | W | `crates/fotella-ui/src/gallery/compare.rs`; `crates/fotella-ui/src/gallery/viewer.rs` |
| Zoom and pan in the editor | P | `crates/fotella-ui/src/gallery/viewport.rs:228`; TODO D8 says edit zoom is absent |
| Reveal in file manager, open externally | W | `crates/fotella-ui/src/gallery/commands.rs:430` |
| Movie maker | A | `crates/fotella-ui/src/gallery/shell.rs:846` |
| Poster, screensaver, wallpaper | A | `crates/fotella-ui/src/gallery/shell.rs:847`, `:849` |
| Export as HTML page | A | `crates/fotella-ui/src/gallery/shell.rs:811` |
| Back up pictures | A | `crates/fotella-ui/src/gallery/shell.rs:871` |
| E-mail via local client | A | `crates/fotella-ui/src/gallery/commands.rs:464` `off(NO_WEB)` |
| Migrate a Picasa library (stars, albums, captions, faces) | U | `crates/fotella-legacy/src/lib.rs:697`, no caller (W1) |

**Size and shape.** 52 rows: 21 W, 3 U, 10 P, 18 A, with the 3.9 effects counted as one A row that holds about 24 operations. The wired core (browse, organise by stars, captions and albums, the Basic Fixes, Tuning and classic effects, print, collage, card import) is real. The gap is three blocks: **(a)** the subsystems that are empty stubs (faces, places, video, movie maker), each a project in its own right; **(b)** library housekeeping a daily user hits in the first hour (rename, new or move folder, live watch, exclusion, cross-volume move, resize on export); and **(c)** migration, where a reader exists and nothing calls it.

## 4. The pre-mortem

It is 2027-05-07. Fotella 1.0 was declared on macOS and then failed. Ranked by likelihood of having caused the failure.

1. **Users arrived with a Picasa library and could not bring it.** The `.pmp` reader is built and unwired (W1), the per-folder legacy INI name is `None` (`crates/fotella-app/src/main.rs:316-318`), and there is no Picasa migration menu item. A 1:1 replacement that ignores fifteen years of stars, albums and name tags was abandoned on day one. Likelihood: high.
2. **The library went stale and users stopped trusting it.** The watcher never starts (W2). Photos added by a phone sync or deleted in Finder do not appear or disappear until a rescan, and duplicates on import are never detected (`crates/fotella-app/src/import.rs:14-15`). Users saw ghosts and missing photos and concluded the catalogue was wrong. Likelihood: high.
3. **"1:1 Picasa" was the promise, and People, Places, video and the 3.9 effects were the first things tried.** Faces and geo are 4-line stubs, video is undecoded, and 24 effects are absent. The claim in `README.md:32` that the 1.0 feature set is on `main` set an expectation the build cannot meet. Likelihood: high if 1.0 is described as Picasa parity; low if 1.0 is described honestly as the ratified section 16 scope.
4. **A card was erased after its imported copy had gone.** F1. Rare, but it is the failure that ends the project's reputation, because it destroys a photo the user cannot recover. Likelihood: low, impact total.
5. **Edits or stars disappeared.** F2, the unlocked metadata read-modify-write beside the per-folder edit lock, plus no coordination between two running instances (`crates/fotella-app/src/sidecar.rs:21-24`). Low frequency, and silent, so it surfaced as "Fotella forgets things". Likelihood: medium-low.
6. **The app would not open after an upgrade or crash.** F3. A `SchemaUnusable` or `SchemaTooNew` index ends `main` with an error and no window; nothing offers to rebuild. Likelihood: medium-low, but every occurrence is a lost user.
7. **Housekeeping friction.** No rename, no new folder, no cross-volume move, no export resize (3.2 block b). Each is small; together they sent users back to Finder and then away. Likelihood: medium.
8. **The release never reached a second machine cleanly.** No artifact has passed the release checks (`README.md:31-33`), CI is manual (F11), and RAW silently degrades when the worker is not beside the binary (`crates/fotella-app/src/main.rs:381-392`). A packaged `.app` that omits or mis-places the worker ships with RAW broken. Likelihood: medium until the packaging item and its worker-launch test land.

Risks considered and not listed because I could not ground them at this head: GPU memory exhaustion (no GPU kernel runs), Windows and Linux GUI failure (out of the macOS 1.0 scope by the 2026-10-28 amendment), LGPL exposure from rawler (the licence scope is enforced by the separate worker binary, `crates/fotella-image/Cargo.toml:59-62` `required-features = ["rawler"]`).

## 5. Verdict on claiming 1.0

**Not ready.**

That holds under either definition of 1.0. Against the brief's target, a 1:1 Picasa 3.9 replacement, the gap is structural (section 3). Against the project's own ratified section 16 scope with the 2026-10-28 macOS amendment, open `[1.0]` items remain in code. The findings that decide it:

1. **F1, erase without a destination check** (`crates/fotella-app/src/import.rs:1533`). The one code path that removes a user's only copy trusts a copy it never looks at again. A photo manager cannot ship 1.0 with that hole. It is small to fix: re-stat and re-hash the destination before each unlink.
2. **The 1.0 scope is not met in code, and `README.md:32` says it is.** Rename is refused (`crates/fotella-ui/src/gallery/commands.rs:453`), import never detects duplicates (`crates/fotella-app/src/import.rs:14-15`), accessibility roles and labels have no code, CI is manual only (`.github/workflows/ci.yml:14-15`), and colour-managed RAW and display are unarmed (`crates/fotella-image/src/display.rs:351`). Real-camera RAW is unverified at this head because the corpus pass failed for want of `FOTELLA_RAW_CORPUS` (section 1).
3. **The parity-critical pieces that exist are unwired.** The Picasa `.pmp` migration reader (`crates/fotella-legacy/src/lib.rs:697`) and the folder watcher (`crates/fotella-app/src/library.rs:245`) are built, tested and unreachable. People, Places and video are empty stubs.

If the council wants a narrower honest claim, the closest defensible one is **"1.0 of the ratified macOS scope, with named gaps"**. That needs, at minimum: F1 fixed, the RAW corpus pass run green, the release artifact passing its checks, the README sentence corrected, and the open `[1.0]` items either landed or explicitly moved to `[1.x]` by Josh. It must not be described as Picasa parity.
