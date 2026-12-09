# Fotella features

[verified v1.0.1, 2026-11-20] Fotella v1.0.1 is prepared and verified across macOS, Windows, and Linux (`docs/releases/1.0-release-ledger.md`). Existing source and test citations from earlier verification passes (`87a74d7`, `149c946`, `2026-11-07`) are retained where checked; treat older line numbers as pointers to the file and re-derive them with a search for the named symbol.

## What works today (v1.0.1)

### Library and catalogue

- **Scan in place, SQLite index, and live folder watcher.** A folder tree is scanned where it lies and indexed in SQLite, honouring exclusions (`crates/fotella-catalog/src/scan.rs`, `crates/fotella-catalog/src/index.rs`; test `scanner_indexes_photos_in_place_and_honours_exclusions`). Live filesystem changes are tracked via `watcher_wiring` using `notify`.
- **Persisted library.** `fotella <folder>` adds the folder to the library; `fotella` with no folder opens the persisted roots, then Pictures, then the home folder. A library root holds a `.fotella-root` marker.
- **Library window and rail modes.** Menu bar, toolbar, folder rail with **Tree View (`Cmd+Shift+T`)** and **Flat List (`Cmd+Shift+L`)** plus folder sorting, folder-grouped thumbnail grid, **toolbar Date Filter range slider** over effective capture dates, search field (`Cmd+F`), and status bar.
- **Thumbnail sizing and 5 caption modes.** A slider in the toolbar and View menu items set the thumbnail size. Five thumbnail caption modes are supported: `None`, `Filename`, `Caption`, `Resolution`, and `Tags`.
- **Inline rename, Batch Rename, Move to New Folder.** Single-photo inline rename (`F2`, `File > Rename...`), Batch Rename and Revert Last Batch Rename, and Move to New Folder are wired.
- **Delete to system Trash with durable Undo Delete (macOS and Linux).** On macOS and Linux (home Trash), Delete moves selected photos to the system Trash and writes a durable journal for Undo Delete. On Windows in v1.0.1, Delete stages a durable Undo Delete copy and sends a copy to the Recycle Bin (v1.0.0 refused Delete on Windows).
- **Cut, Copy, and Paste of photos.** Fotella's own clipboard moves (Cut then Paste) or duplicates (Copy then Paste) photos between folders (`crates/fotella-ui/src/gallery/clipboard.rs`).
- **Stars, captions, keywords, and hidden photos.** Stored in the folder's `.fotella.ini`; the index holds a rebuildable projection. Star and Hide are in the Picture menu; View has Show Starred Only and Show Hidden Photos; the Edit screen has the caption field and keyword chips.
- **Virtual albums.** File > New Album (`Cmd+N`) creates one; membership is the `albums` key in each photo's folder sidecar; titles and descriptions live in `fotella-albums.ini` beside the catalog database, with create, delete, and orphan-token recovery (`crates/fotella-app/src/albums.rs`, `crates/fotella-ui/src/gallery/albums.rs`). Photos do not move.
- **Picasa library import and courtesy seeding.** One-way courtesy metadata and filter seeding from `.picasa.ini` files, plus `File > Import Picasa Library...` with preview, apply, and undo. Fotella never writes `.picasa.ini`.
- **Duplicate filter, Timeline, Slideshow, Properties, and Capture Date Override.** Duplicate filter chip in the Filters column; View > Timeline (`Cmd+5`) by capture month (newest first, undated last); View > Slideshow (`Cmd+4`) or Play on a folder header; Picture > Picture Properties; Tools > Adjust Date and Time sets or reverts a sidecar capture-date override without rewriting EXIF.
- **Single-file viewer.** `fotella <photo>` opens the photo's folder with that photo selected and the chromeless viewer over it.
- **Placeholder controls.** People, Places, Cloud drives, and Video playback controls are still drawn disabled with the reason on hover in 1.0.1.

### Guided import

- **Mounted-volume DCIM import (`Cmd+M` and toolbar Import button).** Copies a shoot from a mounted volume's DCIM folder into a library folder through a durable crash-recovery journal (`crates/fotella-app/src/import.rs`).
- **Import capabilities.** Content-hash duplicate detection (`Detect duplicates while importing`), per-photo selection, dated destination subfolder rules, cancellable progress, and optional source erase offered only after a verified copy. Devices that the OS exposes as mounted PTP or MTP directories are discovered and imported through the DCIM path in 1.0.1; there is no native USB protocol stack.

### Editing

Edits are stored as data in per-folder `.fotella.ini` sidecars (`V4` byte, `V5` float, and `V6` Auto Color parity pipelines, plus `V1`->`V3` straighten-before-crop promotion) and are non-destructive (`crates/fotella-edit/src/sidecar.rs`, `crates/fotella-app/src/edits.rs`).

- **History.** Persistent undo and redo survive a restart (`crates/fotella-edit/tests/edit.rs` `undo_survives_a_persist_drop_reload_cycle` and `redo_survives_a_persist_drop_reload_cycle`).
- **Basic Fixes.** Crop with aspect presets, Straighten with auto-zoom, manual and automatic Red Eye, I'm Feeling Lucky, Auto Contrast (`levels(black,white)` in linear light), Auto Color v6, adapted Retouch, height-scaled Text, and Flip Horizontal/Vertical (`Cmd+Shift+H` / `Cmd+Shift+V`), plus Rotate.
- **Tuning.** Exposure (edit operation), Fill Light, Highlights, Shadows, Color Temperature, and Neutral Color Picker.
- **36 Effects.** Grouped across `Tabs 1-3` (12 effects: Sharpen, Sepia, B&W, Warmify, Film Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint), `Tab 4` (12 effects: Invert, Posterize, Infrared, Heatmap, Duotone, Lomo, Holga, HDR-ish, Orton-ish, 1960s, Cross Process, Cinemascope), and `Tab 5` (12 effects: Vignette, Pixelate, Border, Polaroid, Drop Shadow, Museum Matte, Pencil Sketch, Neon, Comic Book, Boost, Soften, Focal Zoom).
- **Batch Edit and Compare.** Batch Edit applies adjustments across multiple selected photos; copy and paste of adjustments and Reset All run as single undo steps. Compare (`AB`, `AA`, `Hold Before`) shows Before (geometry only: Rotate, Crop, Straighten) and After (`crates/fotella-ui/src/gallery/compare.rs`).

### Export and desktop actions

- **Export Picture to Folder dialog.** Interactive export dialog supporting JPEG or PNG format, resize, quality, watermark, and embedded output profile describing the written pixels (`crates/fotella-export/src/lib.rs`).
- **Save As / Save a Copy and Export Album.** `Save As` / `Save a Copy` writes an edited copy; `File > Export Album` writes every photo in one pass and reports each file.
- **Metadata policy.** `File > Keep Metadata on Export` is on by default (EXIF, XMP, and IPTC together); `Edit > Mark to Strip Metadata` overrides it per photo and strips EXIF, XMP, and IPTC while keeping the output profile.
- **Web Gallery and Poster export.** `Create > Web Page...` generates a static HTML Web Gallery; `Create > Make a Poster...` generates poster layouts.
- **Desktop actions.** E-Mail handoff (`Cmd+E` and bottom-tray Email button via `Mail.app` on macOS, `xdg-email` on Linux, Explorer folder handoff on Windows), Set as Desktop wallpaper (macOS and Linux GNOME), and global/menu Screenshot capture (`Cmd+Option+Shift+S`, `Tools > Take Screenshot`, macOS).

### Decode, colour, and RAW

- **JPEG, PNG, and TIFF decode.** Untagged files are treated as sRGB (`crates/fotella-image/src/colour.rs`); embedded ICC profiles are honoured.
- **Isolated RAW worker.** RAW files decode in `fotella-raw-worker` with a startup version handshake, 30-second timeout, and memory ceiling (`crates/fotella-image/src/raw/isolated.rs`). Levels, white balance, demosaic, and camera matrix run in floating-point linear light (`crates/fotella-image/src/raw/develop.rs`).
- **Licence note.** The RAW engine, `rawler` `0.8.0`, is LGPL-2.1 and is linked only into `fotella-raw-worker` behind the off-by-default `rawler` feature of `fotella-image`; the `fotella` executable does not link it.

### Print and collage

- **Single, Multi-Up, Contact Sheet, and Picture Collage.** `File > Print...` (`Cmd+P`), `File > Print Contact Sheet...`, and `Create > Picture Collage...` run as journaled output jobs (`Tools > Output Jobs`) targeting PDF, raster (JPEG/PNG), or system-printer spooling (CUPS on macOS/Linux, GDI on Windows).

### Thumbnails, settings, appearance, and compute

- **Thumbnails.** Generated on worker threads into a packed cache keyed by path, modification time, and size; memory budget changes apply live.
- **Appearance and Setup Wizard.** First-run Setup Wizard; Follow system, Classic Light, Dark, Pro grey (18% neutral), and OLED Black themes; `theme.toml` colour overlay (`docs/theme-customisation.md`); Reduce Motion toggle; File Types filter settings; decode thread count applies live.
- **Compute.** Settings offers Automatic, CPU, and GPU choice with a per-node compute report. In v1.0.0, preview, edit, and thumbnail nodes run on the CPU (`fotella-gpu` WGSL kernels stay off in preview pending GPU memory accounting) and display output uses the sRGB fallback (`COMPOSITOR_OBSERVATIONS` is empty/unarmed).

## Known limitations in v1.0.1

1. **Auto Color near-neutral subjects and `band_chroma` ceiling:** "Auto Color can leave a visible colour cast on some near-neutral subjects, for example shaded snow or paper under mixed light. It was not checked against a calibrated grey card for 1.0." (Check 3 waiver, `docs/auto-color-gate-n/CHECK3-WAIVER-2026-11-18.md`). On Picasa parity checks `band_chroma` (`b04`, `b06`, `b08`), Fotella v6 matches Picasa's own sub-0.5 chroma ratio ceiling.
2. **Flat RAW memory reservation floors:** RAW decode admission (`crates/fotella-image/src/raw/memory.rs`) reserves one flat figure per format (RW2 561 MiB / ~4.4 GiB RAM floor, CR3 531 MiB / ~4.15 GiB, ARW 407 MiB / ~3.2 GiB), conservatively refusing small-body files on low memory budgets. A pixel-scaled reservation function exists in the source but is not used yet.
3. **CPU preview and sRGB display fallback:** `fotella-gpu` kernels stay disabled in preview and `COMPOSITOR_OBSERVATIONS` stays unarmed in 1.0.0, so preview runs on the CPU and display output takes the sRGB fallback.
4. **System printer spooling:** CUPS and GDI spooling are verified against hold/virtual queues and PDF output, not physical printer hardware.
5. **Delete to system Trash:** Supported with durable Undo Delete on macOS and Linux (home Trash); on Windows, Delete stages Undo Delete and sends a copy to the Recycle Bin (not exercised by the release smoke).
6. **Linux glibc 2.35 floor stderr line:** The `.deb` and `.AppImage` built on Ubuntu 24.04 carry weak `GLIBC_2.39` `pidfd` symbols that print a harmless stderr line on glibc 2.35 (Ubuntu 22.04) hosts.

## Platforms

Round 5 (`ad8216e` / `87a74d7`) verification passed on all three desktop operating systems (`docs/releases/1.0-release-ledger.md`):

- **macOS (`aarch64-apple-darwin`, `macos-build-host`):** `Fotella-1.0.0-macos-arm64.dmg` (ad-hoc signed `codesign -s -`, unnotarised); `ACCEPTANCE: PASS` (display-e2e, thumb-bench, raw-corpus skipped) and `RELEASE-SMOKE: PASS` S01-S12 (S07b automated edit script, no live IME attestation).
- **Windows (`x86_64-pc-windows-msvc`, `sigmagamehostvm`):** `Fotella-1.0.0-windows-x86_64.msi` (per-user install, statically linked MSVC C runtime with no `VCRUNTIME140.dll` import, unsigned `NotSigned`); `ACCEPTANCE: PASS` (including clippy) and `RELEASE-SMOKE: PASS` S01-S12 (S07b automated SendInput, no live IME attestation).
- **Linux (`x86_64-unknown-linux-gnu`, `plex` Ubuntu 24.04):** `fotella_1.0.0_amd64.deb` and `Fotella-1.0.0-linux-x86_64.AppImage` (unsigned, glibc 2.35 floor, automatic `tiny-skia` CPU renderer fallback on software Vulkan adapters); `ACCEPTANCE: PASS` and `RELEASE-SMOKE: PASS` S01-S12 (`host2-deb.txt` and `container2-run.txt` for `.deb`; `withlibs-appimage.txt` with private X-lib `LD_LIBRARY_PATH` prefix for AppImage; S07b automated `xdotool` under Xvfb, no live IME attestation).
- **Hosted CI:** `.github/workflows/ci.yml` defines three-OS jobs and runs when triggered manually. The LAN legs and Round 5 evidence are the verification of record (`docs/decisions/2026-11-01-lan-verification-of-record.md`).

## What shipped in 1.0.1

Verified against the build tree `35142ac`. "Library" means the code exists and is tested; "in the app" means a user can reach it in the installers.

**Windows freeze, CPU and RAM fixes (in the app):** folder-cached sidecar conflict checking in the gallery filter, an instant cached startup projection before the window opens, single-instance `FOCUS` handoff with stuck-owner recovery, persistent decode worker reuse with 100 ms idle polling, batched post-scan SQLite transactions, and asynchronous folder pickers.

**Features:**

1. **Video and Live Photo motion:** `fotella-video` (audio through `symphonia`, transport, trim, Live Photo motion) is library code with tests. The People, Places and video controls in the app stay disabled.
2. **HEIC/HEIF:** native container parsing and still decode are wired into the image decoder (`crates/fotella-image/src/heif.rs`).
3. **Faces:** `fotella-faces` (YuNet and AuraFace-v1, SHA-256-pinned, opt-in model download) is library code. The People view is not wired; the app shows "No face recognition yet".
4. **Places:** `fotella-geo` (clustering, bounding-box filter, gazetteer) is library code. The Places view is not wired; the app shows "No places yet".
5. **Cloud drives:** `fotella-cloud` discovers drive roots and classifies placeholder files. Thumbnail generation refuses cloud placeholders instead of forcing a download. There is no cloud sync UI.
6. **Direct PTP and MTP:** devices that the OS exposes as mounted PTP/MTP directories (for example GVFS) are discovered and imported through the DCIM path. Fotella has no native USB protocol stack.
7. **Per-monitor ICC:** real on Windows (`GetICMProfileW`) and macOS (ColorSync). On Linux, Fotella reads ICC profile directories (`~/.local/share/icc`, `~/.color/icc`, `/var/lib/colord/icc`, `/usr/share/color/icc`) or the file named by `FOTELLA_LINUX_ICC_PROFILE`. It does not read X11 `_ICC_PROFILE` and does not talk to the colord service. `COMPOSITOR_OBSERVATIONS` stays unarmed, so display output still uses the sRGB fallback.
8. **MCP agent (preview, not in the installers):** `fotella-agent` is a standalone stdio MCP server binary in the source tree. The installers do not include it. The in-app proposal review queue exists as library and UI-state code but no screen reaches it. `fotella --mcp-tools` prints the tool list.
9. **Windows Recycle Bin and upgrades:** on Windows, Delete stages a durable Undo Delete copy and also sends a copy to the Recycle Bin (`SHFileOperationW`); the release smoke does not exercise this path. The MSI sets `AllowSameVersionUpgrades="yes"`.

Also in 1.0.1: pixel-scaled RAW reservation (`decode_reservation_pixel_scaled`) exists but no caller uses it, so RAW admission still uses the flat per-format floors. GPU preview kernels stay off.

## Still planned

- Wire the People, Places, Cloud drives and video playback views into the app.
- Ship `fotella-agent` in the installers and reach the proposal review queue from the UI.
- Linux ICC through the colord service or X11 `_ICC_PROFILE`; arm `COMPOSITOR_OBSERVATIONS`.
- Use pixel-scaled RAW reservations; activate GPU preview kernels.
- Apple Developer ID signing and notarisation, Windows Authenticode signing, Linux Flatpak and Ubuntu 22.04 packaging.

[claude-code 2026-11-04; updated agy 2026-11-20; 1.0.1 section rewritten to match the build tree]
