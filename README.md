<h1 align="center">Fotella</h1>

<p align="center">
  A native, offline-first desktop photo manager and non-destructive editor, written in Rust.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-1.1.0-blue" alt="Version: 1.1.0">
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey" alt="Platforms: macOS | Windows | Linux">
  <img src="https://img.shields.io/badge/rust-1.95%2B-blue" alt="Rust 1.95 or newer">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="License: MIT OR Apache-2.0">
</p>

<p align="center">
  <a href="#status">Status</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#build-from-source">Build</a> ·
  <a href="#platforms">Platforms</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="#licence">Licence</a>
</p>

Fotella indexes your photo folders where they already are and shows them in a folder-grouped thumbnail grid. You
edit a photo with sliders and effects; the edits are stored as data in a sidecar file beside the photo, and the
original file is not rewritten. It decodes JPEG, PNG, TIFF and camera RAW, exports edited copies as JPEG or PNG,
and runs without a network connection. It is a desktop application, not a server and not a web service.

## Status

> [!NOTE]
> **Fotella v1.1.0 is shipped on macOS, Windows, and Linux, and verified most fully on macOS.**
> The macOS DMG is Developer ID signed and notarized. The Windows MSI and the Linux AppImage are unsigned. Downloads are on the
> [1.1.0 release page](https://github.com/joshuadsutcliff/fotella-releases/releases/tag/v1.1.0); see [packaging/FIRST-RUN-UNSIGNED.txt](packaging/FIRST-RUN-UNSIGNED.txt) and
> [docs/releases/1.0-release-ledger.md](docs/releases/1.0-release-ledger.md).

- **macOS (`aarch64-apple-darwin`):** `Fotella-1.1.0-macos-arm64.dmg` (Developer ID signed, team `RRMTRVNMT4`, notarized and stapled; Gatekeeper accepted a quarantined launch; `RELEASE-SMOKE` S01-S12 passed on `sigmamini` against a local 1.1.0 build; test suite at `2221c56`: 2623 passed, 0 failed). A `.app.tar.gz` is also published.
- **Windows (`x86_64-pc-windows-msvc`):** `Fotella-1.1.0-windows-x86_64.msi` (unsigned, so Windows SmartScreen shows a warning; test suite at `2221c56`: 2551 passed, 0 failed on the Windows Server VM; release smoke was not run on the 1.1.0 MSI).
- **Linux (`x86_64-unknown-linux-gnu`):** `Fotella-1.1.0-linux-x86_64.AppImage` (unsigned; test suite at `fd32dde`: 2611 passed on CachyOS, and 6 GPU tests fail when run in parallel but pass with `--test-threads=1`; release smoke was not run on the 1.1.0 AppImage). There is no `.deb` in 1.1.0.
- **New in 1.1.0:** in-app updates (Help > Check for Updates) with a minisign-signed feed. Version 1.0.2 has no updater, so 1.0.2 users install 1.1.0 by hand once.

The 1.0 scope is set in the [ratified design and build plan](docs/2026-10-15-Ratified-Design-and-Build-Plan.md).
Remaining work is listed under **Still planned** below and in [docs/TODO.md](docs/TODO.md) and the
[release ledger](docs/releases/1.0-release-ledger.md).

## Screenshots

Every image is drawn from a generated sample library, never from personal photos. They are macOS captures made on
2026-11-07; Windows and Linux screenshots are planned in [docs/wiki/Screenshot-Plan.md](docs/wiki/Screenshot-Plan.md).

![The library: folder rail and folder-grouped thumbnail grid](assets/screenshots/library.png)

| Edit | Edit (Sepia) | Compare |
|---|---|---|
| ![B&W applied on the Edit screen](assets/screenshots/edit.png) | ![Sepia effect and RGB histogram on the Edit screen](assets/screenshots/edit-sepia.png) | ![Before and After](assets/screenshots/compare.png) |

| Dark theme | Timeline | Collage |
|---|---|---|
| ![The library in the Dark theme](assets/screenshots/theme-dark.png) | ![Capture-month timeline](assets/screenshots/timeline.png) | ![The collage settings panel](assets/screenshots/collage.png) |

| File menu | Undo delete |
|---|---|
| ![The File menu](assets/screenshots/file-menu.png) | ![Edit menu showing Undo Delete after moving a photo to Trash](assets/screenshots/macos-trash-undo.png) |

## What it does today

Each line is backed by [docs/features.md](docs/features.md). The [wiki pages](docs/wiki/Home.md) explain how to use
each feature.

| Area | Shipped in v1.0.0 (`87a74d7`) |
|---|---|
| Library and Catalogue | In-place folder scan into a rebuildable SQLite index, live filesystem folder watcher (`watcher_wiring`), Tree View (`Cmd+Shift+T`) and Flat List (`Cmd+Shift+L`) folder rail with folder sorting, toolbar Date Filter range slider over effective capture dates, and 5 thumbnail caption modes (`None`, `Filename`, `Caption`, `Resolution`, `Tags`). Inline photo rename (`F2`, `File > Rename...`), Batch Rename and Revert Last Batch Rename, Move to New Folder, Delete to system Trash with durable journaled Undo Delete on macOS and Linux (Windows refuses Delete without unlinking), Picasa `.picasa.ini` one-way courtesy metadata/filter seeding plus `File > Import Picasa Library...` (preview, apply, undo), virtual albums (create, delete, orphan-token recovery), stars, captions, keywords, hidden photos, duplicate filter, capture-month timeline (`Cmd+5`), slideshow (`Cmd+4`), Picture Properties, and capture-date override. |
| Guided Import | Mounted-volume DCIM import (`Cmd+M` and toolbar Import button) with durable crash-recovery journal, content-hash duplicate detection (`Detect duplicates while importing`), per-photo selection, dated destination subfolder rules, cancellable progress, and post-verification source erase. |
| Editing | Non-destructive `.fotella.ini` sidecars (`V4` byte, `V5` float, and `V6` Auto Color parity pipelines, plus `V1`->`V3` straighten-before-crop promotion) and persistent undo/redo across restarts. Basic Fixes: Crop with aspect presets, Straighten with auto-zoom, manual and automatic Red Eye, I'm Feeling Lucky, Auto Contrast, Auto Color v6, adapted Retouch, height-scaled Text, and Flip Horizontal/Vertical (`Cmd+Shift+H`/`V`). Tuning: Fill Light, Highlights, Shadows, Color Temperature, Neutral Color Picker. **36 Effects** across `Tabs 1-3` (12), `Tab 4` (12), and `Tab 5` (12). Batch Edit across multiple selected photos and Compare (`AB`, `AA`, `Hold Before`). |
| Export and Desktop Actions | Export Picture to Folder dialog (resize, quality, watermark), Save As / Save a Copy, Export Album, HTML Web Gallery export (`Create > Web Page...`), Poster export (`Create > Make a Poster...`), E-Mail handoff (`Cmd+E` and bottom-tray Email button via Mail.app on macOS, `xdg-email` on Linux, Explorer folder handoff on Windows), Set as Desktop wallpaper (macOS and Linux GNOME), and global/menu Screenshot capture (`Cmd+Option+Shift+S`, `Tools > Take Screenshot`, macOS). |
| RAW | Isolated `fotella-raw-worker` with startup version handshake, 30-second timeout, memory ceiling, and floating-point linear-light develop. |
| Print and Collage | PDF, raster (JPEG/PNG), and system-printer spool output (CUPS on macOS/Linux, GDI on Windows) for Single, Multi-Up, Contact Sheet (`File > Print Contact Sheet...`), and Picture Collage. |
| Appearance | First-run Setup Wizard, Follow system, Classic Light, Dark, Pro grey, and OLED Black themes, Reduce Motion, `theme.toml` colour overlay, and File Types filter settings. |
| Compute | Settings offers Automatic, CPU, and GPU choice with a per-node compute report. Preview, edit, and thumbnail nodes run on the CPU in 1.0.0 (`fotella-gpu` kernels off in preview; display colour management LUT unarmed / sRGB fallback). |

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
- Windows Authenticode signing, Linux Flatpak and Ubuntu 22.04 packaging.

See [docs/features.md](docs/features.md) and [docs/wiki/Roadmap.md](docs/wiki/Roadmap.md) for details.

## Known limitations in v1.1.0

1. **Auto Color near-neutral subjects:** Auto Color can leave a visible colour cast on some near-neutral subjects, for example shaded snow or paper under mixed light. It was not checked against a calibrated grey card for 1.0. On Picasa parity checks `band_chroma` (`b04`, `b06`, `b08`), Fotella v6 matches Picasa's own sub-0.5 chroma ratio ceiling.
2. **Flat RAW memory reservation floors:** RAW decode reserves a flat per-format ceiling (RW2 561 MiB / ~4.4 GiB RAM floor, CR3 531 MiB / ~4.15 GiB, ARW 407 MiB / ~3.2 GiB), conservatively refusing small-body files on low memory budgets. A pixel-scaled reservation function exists in the source but is not used yet.
3. **CPU preview and sRGB display fallback:** Preview nodes run on the CPU (`fotella-gpu` WGSL kernels disabled in preview pending GPU memory accounting) and display output uses the sRGB fallback (`COMPOSITOR_OBSERVATIONS` unarmed).
4. **System printer spooling:** CUPS and GDI spooling are verified against hold/virtual queues and PDF output, not physical printer hardware.
5. **Delete to system Trash:** Supported with durable journaled Undo Delete on macOS and Linux (home Trash). On Windows, Delete stages the Undo Delete copy and sends a copy to the Recycle Bin; the release smoke does not exercise that path.
6. **Linux glibc 2.35 floor stderr line:** The `.AppImage` built on Ubuntu 24.04 carries weak `GLIBC_2.39` `pidfd` symbols that print a harmless stderr line on glibc 2.35 (Ubuntu 22.04) hosts.

## Build from source

Fotella needs Rust 1.95 or newer (`rust-version` in `Cargo.toml`); `rust-toolchain.toml` pins `1.99.1`.

```sh
git clone https://github.com/joshuadsutcliff/Fotella.git
cd Fotella
scripts/build-app.sh             # debug build of fotella and fotella-raw-worker
scripts/build-app.sh --release   # optimised build; the first build is slower
```

`scripts/build-app.sh` builds the `fotella` executable and the `fotella-raw-worker` beside it, and fails unless
both exist. A plain `cargo build -p fotella-app` builds the application alone, without RAW support, and says so at
startup.

## Run

```sh
./run-fotella.sh [--release] [folder]     # macOS and Linux; builds first, then opens the folder
target/debug/fotella <folder>             # after a build; adds the folder to the library
target/debug/fotella <photo>              # opens the photo's folder with the photo selected
target/debug/fotella --help               # every option
```

On Windows, run `powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 [folder]`; it needs Git for Windows.
With no folder, Fotella opens the folders it already holds, or your Pictures folder.

To try it without your own photos, generate the sample library the screenshots use:

```sh
python3 scripts/make-sample-photos.py /tmp/fotella-samples
target/debug/fotella /tmp/fotella-samples
```

Fotella writes three things into your photo folders: a small `.fotella-root` marker when you open a folder, `.fotella.ini` beside the photos when you edit, star, caption, tag or hide one, and a `fotella-exports` folder (with a `.fotella-exports` marker inside) when you export. Saving `.fotella.ini` goes through a short-lived `.tmp` file beside it, which a crash can leave behind. The index, thumbnails and album titles live in your user cache directory and the settings in your user config directory, never in the photo folder.

## Platforms

The 1.1.0 verification differs by platform, as the table shows. Details and evidence:
[docs/features.md](docs/features.md#platforms) and [docs/releases/1.0-release-ledger.md](docs/releases/1.0-release-ledger.md).

| Platform | v1.1.0 status |
|---|---|
| macOS | `Fotella-1.1.0-macos-arm64.dmg`. Developer ID signed (team `RRMTRVNMT4`), notarized and stapled. Gatekeeper accepted a quarantined launch. `RELEASE-SMOKE` S01-S12 passed on `sigmamini` against a local 1.1.0 build. Test suite at `2221c56`: 2623 passed, 0 failed. Delete to system Trash with durable Undo Delete works. |
| Linux | `Fotella-1.1.0-linux-x86_64.AppImage` (no `.deb` in 1.1.0). Unsigned, glibc 2.35 floor, automatic `tiny-skia` CPU fallback on software Vulkan adapters. Test suite at `fd32dde`: 2611 passed on CachyOS; 6 GPU tests fail in parallel and pass with `--test-threads=1`. Release smoke was not run on the 1.1.0 AppImage. Delete to home Trash with durable Undo Delete works. |
| Windows | `Fotella-1.1.0-windows-x86_64.msi`. Unsigned, so SmartScreen shows a warning. Per-user install, `AllowSameVersionUpgrades="yes"`, statically linked MSVC C runtime (no `VCRUNTIME140.dll`). Test suite at `2221c56`: 2551 passed, 0 failed on the Windows Server VM. Release smoke was not run on the 1.1.0 MSI. Delete stages a durable Undo Delete copy and sends a copy to the Recycle Bin (implemented; not exercised by the release smoke). |

Hosted CI is defined in `.github/workflows/ci.yml` and runs when triggered manually. The Round 5 LAN runs and
[docs/decisions/2026-11-01-lan-verification-of-record.md](docs/decisions/2026-11-01-lan-verification-of-record.md) are the
verification of record.

## Guarantees

- **Non-destructive editing.** Edits, stars, captions, keywords, hidden state, album membership and capture-date
  overrides are stored in `.fotella.ini` in the photo's folder. Editing does not rewrite the original file
  (test: `crates/fotella-app/src/edits.rs:1053`).
- **File operations are explicit.** The only commands that move or remove an original are the ones you run: Delete
  (system Trash with durable Undo on macOS and Linux; Recycle Bin copy plus Undo staging on Windows), Cut and Paste (a move),
  Move to New Folder, Inline/Batch Rename, and Import with its optional erase after a verified copy.
- **Offline-first.** `crates/fotella-app` and `crates/fotella-ui` link no HTTP or socket clients; E-Mail handoff
  delegates to the local mail client (`Mail.app` on macOS, `xdg-email` on Linux) or Explorer on Windows. Menu items
  for cloud drives and web upload are still disabled in 1.0.1. See [SECURITY.md](SECURITY.md).
- **Untrusted RAW files are contained.** The RAW decoder is a separate process bounded by a timeout and a memory
  ceiling, so a bad file cannot take the application down.

## Documentation

- [Wiki pages](docs/wiki/Home.md): getting started, using each feature, command line, files Fotella writes,
  architecture and roadmap. See [docs/wiki-publishing.md](docs/wiki-publishing.md) for how they reach the GitHub Wiki.
- [docs/features.md](docs/features.md): the claim ledger, with source and test for every statement.
- [docs/](docs/): design plan, contracts, build reports, reviews and [TODO.md](docs/TODO.md).
- `book/`: technical documentation as an mdBook (`mdbook serve book`). Its status page is older than this one.
- [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md).

## Licence

The workspace is licensed MIT OR Apache-2.0, as declared in `Cargo.toml`. The texts are in
[LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE). Third-party notices are in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md); the licence gates are in [docs/licence-gates.md](docs/licence-gates.md).

The RAW decoder engine, rawler, is LGPL-2.1. It is linked only into the separate `fotella-raw-worker` executable,
behind the off-by-default `rawler` feature of `fotella-image`; the `fotella` executable does not link it.
