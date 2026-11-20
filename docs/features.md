# Fotella features

[verified 87a74d7, 2026-11-20] Fotella v1.0.0 is prepared and verified at Round 5 (`ad8216e` / `87a74d7`) across macOS, Windows, and Linux. Every claim below reflects the shipped 1.0.0 feature set and its Round 5 evidence (`docs/releases/1.0-release-ledger.md`). Existing source and test citations from earlier verification passes (`149c946`, `2026-11-07`) are retained where checked; treat older line numbers as pointers to the file and re-derive them with a search for the named symbol.

## What works today (v1.0.0)

### Library and catalogue

- **Scan in place, SQLite index, and live folder watcher.** A folder tree is scanned where it lies and indexed in SQLite, honouring exclusions (`crates/fotella-catalog/src/scan.rs`, `crates/fotella-catalog/src/index.rs`; test `scanner_indexes_photos_in_place_and_honours_exclusions`). Live filesystem changes are tracked via `watcher_wiring` using `notify`.
- **Persisted library.** `fotella <folder>` adds the folder to the library; `fotella` with no folder opens the persisted roots, then Pictures, then the home folder. A library root holds a `.fotella-root` marker.
- **Library window and rail modes.** Menu bar, toolbar, folder rail with **Tree View (`Cmd+Shift+T`)** and **Flat List (`Cmd+Shift+L`)** plus folder sorting, folder-grouped thumbnail grid, **toolbar Date Filter range slider** over effective capture dates, search field (`Cmd+F`), and status bar.
- **Thumbnail sizing and 5 caption modes.** A slider in the toolbar and View menu items set the thumbnail size. Five thumbnail caption modes are supported: `None`, `Filename`, `Caption`, `Resolution`, and `Tags`.
- **Inline rename, Batch Rename, Move to New Folder.** Single-photo inline rename (`F2`, `File > Rename...`), Batch Rename and Revert Last Batch Rename, and Move to New Folder are wired.
- **Delete to system Trash with durable Undo Delete (macOS and Linux).** On macOS and Linux (home Trash), Delete moves selected photos to the system Trash and writes a durable journal for Undo Delete. On Windows in v1.0.0, Delete refuses with the reason and never unlinks the file (Recycle Bin parity is planned for 1.0.1).
- **Cut, Copy, and Paste of photos.** Fotella's own clipboard moves (Cut then Paste) or duplicates (Copy then Paste) photos between folders (`crates/fotella-ui/src/gallery/clipboard.rs`).
- **Stars, captions, keywords, and hidden photos.** Stored in the folder's `.fotella.ini`; the index holds a rebuildable projection. Star and Hide are in the Picture menu; View has Show Starred Only and Show Hidden Photos; the Edit screen has the caption field and keyword chips.
- **Virtual albums.** File > New Album (`Cmd+N`) creates one; membership is the `albums` key in each photo's folder sidecar; titles and descriptions live in `fotella-albums.ini` beside the catalog database, with create, delete, and orphan-token recovery (`crates/fotella-app/src/albums.rs`, `crates/fotella-ui/src/gallery/albums.rs`). Photos do not move.
- **Picasa library import and courtesy seeding.** One-way courtesy metadata and filter seeding from `.picasa.ini` files, plus `File > Import Picasa Library...` with preview, apply, and undo. Fotella never writes `.picasa.ini`.
- **Duplicate filter, Timeline, Slideshow, Properties, and Capture Date Override.** Duplicate filter chip in the Filters column; View > Timeline (`Cmd+5`) by capture month (newest first, undated last); View > Slideshow (`Cmd+4`) or Play on a folder header; Picture > Picture Properties; Tools > Adjust Date and Time sets or reverts a sidecar capture-date override without rewriting EXIF.
- **Single-file viewer.** `fotella <photo>` opens the photo's folder with that photo selected and the chromeless viewer over it.
- **Placeholder controls.** Controls scoped to 1.0.1 (such as People, Places, Cloud drives, and Video playback) are drawn disabled with the reason on hover.

### Guided import

- **Mounted-volume DCIM import (`Cmd+M` and toolbar Import button).** Copies a shoot from a mounted volume's DCIM folder into a library folder through a durable crash-recovery journal (`crates/fotella-app/src/import.rs`).
- **Import capabilities.** Content-hash duplicate detection (`Detect duplicates while importing`), per-photo selection, dated destination subfolder rules, cancellable progress, and optional source erase offered only after a verified copy. Direct PTP and MTP connections are reported as unsupported in 1.0.0 and planned for 1.0.1.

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

## Known limitations in v1.0.0

1. **Auto Color near-neutral subjects and `band_chroma` ceiling:** "Auto Color can leave a visible colour cast on some near-neutral subjects, for example shaded snow or paper under mixed light. It was not checked against a calibrated grey card for 1.0." (Check 3 waiver, `docs/auto-color-gate-n/CHECK3-WAIVER-2026-11-18.md`). On Picasa parity checks `band_chroma` (`b04`, `b06`, `b08`), Fotella v6 matches Picasa's own sub-0.5 chroma ratio ceiling.
2. **Flat RAW memory reservation floors:** RAW decode admission (`crates/fotella-image/src/raw/memory.rs`) reserves one flat figure per format (RW2 561 MiB / ~4.4 GiB RAM floor, CR3 531 MiB / ~4.15 GiB, ARW 407 MiB / ~3.2 GiB), conservatively refusing small-body files on low memory budgets. Pixel-scaled reservations are planned for 1.0.1.
3. **CPU preview and sRGB display fallback:** `fotella-gpu` kernels stay disabled in preview and `COMPOSITOR_OBSERVATIONS` stays unarmed in 1.0.0, so preview runs on the CPU and display output takes the sRGB fallback.
4. **System printer spooling:** CUPS and GDI spooling are verified against hold/virtual queues and PDF output, not physical printer hardware.
5. **Delete to system Trash:** Supported with durable Undo Delete on macOS and Linux (home Trash); Windows refuses Delete without unlinking in 1.0.0.
6. **Linux glibc 2.35 floor stderr line:** The `.deb` and `.AppImage` built on Ubuntu 24.04 carry weak `GLIBC_2.39` `pidfd` symbols that print a harmless stderr line on glibc 2.35 (Ubuntu 22.04) hosts.

## Platforms

Round 5 (`ad8216e` / `87a74d7`) verification passed on all three desktop operating systems (`docs/releases/1.0-release-ledger.md`):

- **macOS (`aarch64-apple-darwin`, `sigmamini`):** `Fotella-1.0.0-macos-arm64.dmg` (ad-hoc signed `codesign -s -`, unnotarised); `ACCEPTANCE: PASS` (display-e2e, thumb-bench, raw-corpus skipped) and `RELEASE-SMOKE: PASS` S01-S12 (S07b automated edit script, no live IME attestation).
- **Windows (`x86_64-pc-windows-msvc`, `sigmagamehostvm`):** `Fotella-1.0.0-windows-x86_64.msi` (per-user install, statically linked MSVC C runtime with no `VCRUNTIME140.dll` import, unsigned `NotSigned`); `ACCEPTANCE: PASS` (including clippy) and `RELEASE-SMOKE: PASS` S01-S12 (S07b automated SendInput, no live IME attestation).
- **Linux (`x86_64-unknown-linux-gnu`, `plex` Ubuntu 24.04):** `fotella_1.0.0_amd64.deb` and `Fotella-1.0.0-linux-x86_64.AppImage` (unsigned, glibc 2.35 floor, automatic `tiny-skia` CPU renderer fallback on software Vulkan adapters); `ACCEPTANCE: PASS` and `RELEASE-SMOKE: PASS` S01-S12 (`host2-deb.txt` and `container2-run.txt` for `.deb`; `withlibs-appimage.txt` with private X-lib `LD_LIBRARY_PATH` prefix for AppImage; S07b automated `xdotool` under Xvfb, no live IME attestation).
- **Hosted CI:** `.github/workflows/ci.yml` defines three-OS jobs and runs when triggered manually. The LAN legs and Round 5 evidence are the verification of record (`docs/decisions/2026-11-01-lan-verification-of-record.md`).

## Planned for 1.0.1

All unbuilt capabilities are unified under **Planned for 1.0.1**:

1. **Video playback:** Full video decoder, playback, audio, trim, transcoding, and frame extraction in `fotella-video`, plus paired QuickTime `.MOV` motion playback and frame-stream presentation for iOS Live Photos.
2. **Face recognition and People:** Local face detection (YuNet) and embedding/clustering (AuraFace-v1) feeding the People collection (`fotella-faces`), gated on the signed face-corpus consent and rights record.
3. **Maps and Places:** GPS EXIF coordinate indexing and interactive map and place browsing (`fotella-geo`).
4. **Cloud drives:** Cloud-drive folder and sync integration (`fotella-cloud`).
5. **Direct camera and phone connections (PTP and MTP):** Direct USB import from cameras, iPhones, and Android phones alongside mounted DCIM volumes.
6. **Colour-managed display output and RAW pipeline upgrades:** Arming `COMPOSITOR_OBSERVATIONS` and per-monitor ICC display probing on macOS, Windows, and Linux; full colour-managed RAW decode; pixel-scaled RAW memory reservations; and GPU preview kernel activation (`fotella-gpu`).
7. **HEIC support and iOS Live Photo pairing:** Native HEIC/HEIF still decode (once the LGPL `libheif` licence gate in `docs/licence-gates.md` is settled) and content-identifier UUID pairing with `.MOV` clips.
8. **MCP server and local API layer for agentic interface support:** Wiring `fotella-agent` and `fotella-ai-core` into `fotella-app` and `fotella-ui` to expose a local MCP server and structured local API (with a user-reviewed proposal queue) so AI agents can search, inspect, tag, organize, and non-destructively edit the photo library.
9. **Code signing, packaging, and platform parity polish:** Apple Developer ID signing and notarisation, Windows Authenticode signing, Linux Flatpak and floor-distro (Ubuntu 22.04) packaging, Windows Recycle Bin (`Delete to Trash`) parity, and Windows MSI `AllowSameVersionUpgrades`.

[claude-code 2026-11-04; updated agy 2026-11-20]
