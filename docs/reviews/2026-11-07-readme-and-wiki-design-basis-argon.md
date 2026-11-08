# README and Wiki Design Basis (Argon Lane)

Date: 2026-11-07
Author: Antigravity (Argon lane)
Target commit: `149c946` (workspace version `1.0.0`, unreleased)
Scope: External benchmark, ordered 1.0 front-page specification, screenshot specification, code-verified audit of `README.md`, `docs/features.md`, `assets/screenshots/`, and `book/src/status.md`, rulings on each finding, and a line-referenced review of Kiro's landed `README.md` and `docs/wiki/`.

---

## 1. The Candidates, Cited

External repository structures below were retrieved via `search_web` against each project's public GitHub repository and documentation site on 2026-11-07 (marked `[web-search summary]`), paired with direct local reads of Fotella's mdBook (`book/src/SUMMARY.md:1-17`, `book/src/introduction.md:1-43`, `book/src/status.md:1-47`).

### 1.1 Domain Peers (Photo Management and RAW / Non-Destructive Editing)

| Repository | URL | What We Take From It |
|---|---|---|
| `immich-app/immich` | https://github.com/immich-app/immich `[web-search summary]` | Header lockup (logo, one-sentence positioning, release/license/community badges, quick-jump nav bar) followed immediately by a full-width composite product screenshot showing library grid views before any prose feature list. |
| `photoprism/photoprism` | https://github.com/photoprism/photoprism `[web-search summary]` | Capability summary grouped by user workflow (browse, search/filter, non-destructive edit, format support, privacy/offline posture) paired with a live demo or sample-library onboarding path and a direct pointer to user documentation. |
| `darktable-org/darktable` | https://github.com/darktable-org/darktable `[web-search summary]` | Explicit naming of the two primary workspaces (`lighttable` for library/culling and `darkroom` for non-destructive editing), explicit camera RAW and ICC colour-pipeline scope, and strict separation of build-from-source toolchain prerequisites from user manual prose (`dtdocs`). |
| `RawTherapee/RawTherapee` | https://github.com/RawTherapee/RawTherapee `[web-search summary]` | Technical honesty on floating-point non-destructive processing, input/output format coverage, and deferral of deep slider-by-slider documentation to RawPedia (`docs/wiki/`). |
| `KDE/digikam` | https://github.com/KDE/digikam `[web-search summary]` | Clear statement of the local-folder and database relationship (folders scanned in place, SQLite index paired with sidecar metadata so user files survive outside the application). |

### 1.2 Craft Exemplars (Rust Desktop and CLI Projects)

| Repository | URL | What We Take From It |
|---|---|---|
| `sharkdp/bat` | https://github.com/sharkdp/bat `[web-search summary]` | Immediate visual proof under a one-line pitch, scannable capability blocks, explicit platform/build instructions, and inline documentation of customization (`theme.toml` / themes) without burying the build commands. |
| `BurntSushi/ripgrep` | https://github.com/BurntSushi/ripgrep `[web-search summary]` | Evidence-backed engineering claims: every stated property (speed, defaults, exclusions, safety) is paired with concrete mechanics or reproducible commands, and non-goals are stated plainly. |
| `starship/starship` | https://github.com/starship/starship `[web-search summary]` | Centered hero block with badges, section anchor links (`Status · Screenshots · Features · Build · Docs`), and a 3-step quick-start block that gets a reader running in under a minute, pushing full configuration tables to docs. |
| `zed-industries/zed` | https://github.com/zed-industries/zed `[web-search summary]` | Native GPU/CPU desktop app framing: honest per-platform status table when macOS, Linux, and Windows are at different maturity levels, paired with direct links to platform tracking and build-from-source scripts. |
| `rustdesk/rustdesk` | https://github.com/rustdesk/rustdesk `[web-search summary]` | Compact workspace/crate architecture table and explicit build commands per OS (`macOS`, `Linux`, `Windows`) near the bottom of the front page for contributors. |
| `helix-editor/helix` | https://github.com/helix-editor/helix `[web-search summary]` | Minimal, high-signal `README.md` (pitch, screenshot, core capabilities, build/install, link to documentation) that offloads keybindings, command reference, troubleshooting, and architecture to `book/` and the GitHub Wiki. |

### 1.3 Wiki and Documentation Split

- **`helix-editor/helix` (`book/` + GitHub Wiki) `[web-search summary]` and local `book/src/SUMMARY.md:1-17`:** Separates user-facing operational guides (Getting Started, Keyboard Shortcuts, Configuration, FAQ, Troubleshooting) from contributor/architecture internals (`book/src/architecture.md`, `book/src/index-schema.md`, `book/src/sidecar-format.md`).
- **`darktable-org/darktable` (`dtdocs`) `[web-search summary]`:** Organizes the user manual by screen and task (`Overview`, `Lighttable / Library`, `Darkroom / Edit`, `Import & Export`, `Print / Collage`, `Preferences & Themes`, `CLI Reference`).
- **`immich-app/immich` (`docs`) `[web-search summary]`:** Leads the documentation hub with a clear architecture/storage guarantee page ("where your files live and what the app writes") and an explicit feature/platform matrix.

---

## 2. What a 1.0 Front Page Must Carry, in Order, and Why

A 1.0 repository front page (`README.md`) serves a first-time visitor who decides in 30 seconds what the software is, what it looks like, whether a binary exists, what works on their OS, and how to run it. Every reference table longer than one screen belongs in `docs/wiki/` or `docs/features.md`.

### Required Front-Page Order (`README.md`)

1. **Identity Header, Badges, and Section Nav (`lines 1-25`):**
   - *Contents:* Application name (`Fotella`), one-sentence category definition ("A native, offline-first desktop photo manager and non-destructive editor, written in Rust"), status/version/Rust/license badges, and anchor links (`Status · Screenshots · Capabilities · Build & Run · Platforms · Guarantees · Documentation · Licence`).
   - *Why here:* Matches `immich`, `starship`, and `bat`. Readers immediately see language, license, and release posture before scrolling.
2. **Three-Sentence Elevator Pitch (`1 paragraph`):**
   - *Contents:* In-place folder indexing into a rebuildable SQLite cache, non-destructive sidecar edits (`.fotella.ini`) leaving originals untouched, supported decode/export formats (JPEG, PNG, TIFF, isolated camera RAW; export to JPEG/PNG/PDF), and strict offline desktop operation.
   - *Why here:* Matches `KDE/digikam` and `helix`. Establishes the storage and privacy model before showing UI chrome.
3. **Honest Release & Build-From-Source Callout (`Status`):**
   - *Contents:* A prominent `[!IMPORTANT]` callout stating that crate version `1.0.0` is the 1.0-candidate workspace tree on `main`, no pre-built installer (`.dmg`, `.msi`, `.AppImage`, `.deb`) is published yet, and running Fotella today means building from source via `scripts/build-app.sh` with the sample-library command right below.
   - *Why here:* Prevents the worst first-impression failure on GitHub (hunting for a Releases download link that returns 404). Placed above screenshots or immediately below the hero shot, following `zed`'s pre-release platform/build callout pattern.
4. **Visual Proof (`Screenshots`):**
   - *Contents:* A 1.0 screenshot gallery (hero Library + Edit juxtaposition, followed by a 2x2 grid of Compare, Themes/Dark or Pro mode, Timeline/Albums, and Collage/Print) captured from the procedural sample corpus (`scripts/make-sample-photos.py`).
   - *Why here:* Every domain peer (`immich`, `photoprism`, `darktable`, `RawTherapee`, `digiKam`) and visual craft exemplar (`bat`, `starship`, `helix`, `zed`, `rustdesk`) places visual proof in the top third of `README.md`. A photo manager without rendered screenshots on its front page fails basic visual credibility.
5. **Capability Summary & Explicit Non-Goals (`What Works Today` + `Not Built Yet`):**
   - *Contents:* A compact 6-to-8 row table by workflow area (`Library & Albums`, `Guided Import`, `Non-Destructive Editing`, `RAW & Colour`, `Export`, `Print & Collage`, `Themes & Compute`) plus one tight paragraph naming what is not built at 1.0 (video playback, HEIC/Live Photos, face recognition, maps/places, cloud sync, direct PTP/MTP camera tethering, and disabled placeholder controls with hover reasons).
   - *Why here:* Matches `ripgrep` and `photoprism`. Gives evaluators the exact boundary of the software without forcing them into a 170-line test ledger.
6. **Build, Run, and Sample Library Quick-Start (`Build from Source` & `Run`):**
   - *Contents:* Rust `1.95+` requirement, `scripts/build-app.sh [--release]` (explaining why `fotella-raw-worker` must be built alongside `fotella`), `./run-fotella.sh` / `run-fotella.ps1`, and the two-line `python3 scripts/make-sample-photos.py /tmp/fotella-samples` command so any developer can test without pointing Fotella at personal photos.
   - *Why here:* Actionable payoff right after the reader decides to try the project (`starship`, `helix`).
7. **Platform Readiness Table, Storage/Safety Guarantees, Documentation Map, and Licence:**
   - *Contents:*
     - Three-row OS table (`macOS`, `Linux`, `Windows`) stating exact verification state (macOS daily GUI + Trash/Undo; Linux headless 789-test + clippy pass, GUI unverified; Windows headless 775-test pass, 18 clippy errors in `fotella-thumb`, GUI unverified).
     - Four bulleted guarantees (non-destructive `.fotella.ini` sidecars, explicit-only file moves/deletes, zero network/socket client dependencies in `fotella-app`/`fotella-ui`, and process-isolated `fotella-raw-worker` with 30s timeout and memory cap).
     - Documentation pointers (`docs/wiki/Home.md`, `docs/features.md`, `book/`, `CONTRIBUTING.md`, `SECURITY.md`) and `MIT OR Apache-2.0` + `rawler` LGPL-2.1 worker-isolation licence note.

### What Defers to `docs/wiki/` (and Why)

| Topic | Surface | Reason |
|---|---|---|
| Per-tab edit control inventory (Basic Fixes, Tuning, Effects, Compare rules) | `docs/wiki/Editing.md` | Too granular for the front page; users need it while operating the editor (`darktable` `dtdocs`). |
| Full CLI flag reference and `--edit-script` DSL grammar | `docs/wiki/Command-Line.md` | Reference material (`helix` book/wiki pattern). |
| Complete list of files written in photo folders vs `$XDG_CACHE_HOME` / `~/Library/Caches/fotella` | `docs/wiki/Files-Fotella-Writes.md` | Essential trust documentation (`immich` storage docs), summarized in 2 lines on `README.md` and detailed in the Wiki. |
| Theme presets (`ClassicLight`, `Dark`, `Pro`, `Oled`, `Auto`) and `theme.toml` 64-token override guide | `docs/wiki/` + `docs/theme-customisation.md` | Power-user customization (`bat` / `starship` pattern). |
| 20-crate workspace table and trait boundary notes (`LibrarySurface`, `OutputSurface`) | `docs/wiki/Architecture.md` + `book/` | Contributor orientation; keeping the 20-crate table in the Wiki keeps `README.md` focused on users and evaluators. |
| 1.0 open items, 1.0.1 packaging, and 1.1 iOS Live Photos prerequisites | `docs/wiki/Roadmap.md` + `docs/TODO.md` | Keeps roadmap mechanics out of the present-tense capability table. |

---

## 3. The Screenshot Specification

### 3.1 Required 1.0 Front-Page Image Set (6 Stills)

All screenshots must be captured deterministically via `--edit-script` (`crates/fotella-ui/src/edit.rs` `screenshot=<path>`) against the procedural sample library (`scripts/make-sample-photos.py`) at a fixed logical window size (`--window 1200x780`, producing `2400x1560` on a 2x Retina backing scale or `1200x780` at 1x) with isolated `--index`, `--thumbs`, `--settings`, and `--prefs` under `/tmp`.

| # | File Name | What It Must Show | Why It Earns Its Place |
|---|---|---|---|
| 1 | `assets/screenshots/library.png` | **Hero shot:** Library window on the 3-folder procedural corpus (`Landscapes`, `Patterns`, `Colour Studies`) with at least one populated virtual Album (`Albums (1)`) in the left rail, one starred photo, folder header bar showing the live green `Play` button and disabled placeholder buttons, thumbnail grid, photo tray, and status bar. | Answers "what does the library look like?" in one glance and proves in-place folder grouping, virtual albums, and stars (`immich` / `digiKam` hero pattern). |
| 2 | `assets/screenshots/edit-compare.png` | **Edit screen in Compare (`AB`) mode:** Left sidebar open on Basic Fixes or Tuning (or Effects with a visible tonal/colour adjustment), live RGB histogram at bottom-left, side-by-side Before and After panes on the stage, filmstrip in the navigation band, and caption/keyword chips below the stage. | Replaces the two nearly identical `edit.png` / `edit-sepia.png` shots from `4219a08` with a single high-density shot that proves non-destructive editing, Before/After comparison, histogram feedback, and filmstrip navigation (`darktable` / `RawTherapee` pattern). |
| 3 | `assets/screenshots/theme-pro-or-dark.png` | **Library or Edit screen in `Pro` (18% neutral grey) or `Dark` theme:** Same window geometry rendered with `theme = pro` or `theme = dark` in `--prefs`, showing the neutral dark surround used for colour-critical work. | Proves that Fotella ships four built-in themes (`ClassicLight`, `Dark`, `Pro`, `Oled`) plus system-appearance tracking (`crates/fotella-ui/src/theme.rs:48-61`), visually answering the #1 UI question desktop users ask (`bat` / `zed` pattern). |
| 4 | `assets/screenshots/timeline.png` | **Capture-month Timeline view (`View > Timeline`, `Cmd+5`):** Chronological month columns/cards with thumbnail counts and date distribution across the sample corpus. | Demonstrates that Fotella indexes capture dates into a browsable timeline view (`crates/fotella-ui/src/gallery/timeline.rs:1-208`) beyond flat folder trees. |
| 5 | `assets/screenshots/collage.png` | **Picture Collage workspace (`Create > Picture Collage...`):** Multi-photo page canvas (`Grid`, `Mosaic`, `Frame Mosaic`, or `Contact Sheet`), paper-size selector (`Letter`, `A4`, `4x6`, etc.), and PDF/Print output controls. | Proves that Phase 6A layout and PDF/print output (`crates/fotella-print`, `crates/fotella-ui/src/collage_view.rs:1-250`) are real, interactive workspaces. |
| 6 | `assets/screenshots/import-or-file-menu.png` | **Guided Import panel (`File > Import From...`) or File menu export-metadata posture:** Either the Guided Import modal showing DCIM shoot discovery and verified-copy-before-erase controls (`crates/fotella-ui/src/gallery/shell.rs:297-394`), or the `File` menu showing `New Album...`, `Import From...`, `Print...`, and `Keep Metadata on Export ✓`. | Proves Fotella's safety-critical file and metadata workflows directly in the UI. |

### 3.2 Imaging Treatment

- **Format and Dimensions:** Lossless PNG captured from the window framebuffer (`screenshot=` step in `--edit-script`, window content only, no macOS desktop wallpaper or shadow border). Fixed `1200x780` logical window size so aspect ratio (`15:10` / `1.538:1`) is identical across every image.
- **Layout on `README.md`:**
  - Shot 1 (`library.png`) and Shot 2 (`edit-compare.png`) sit at the top of `## Screenshots` (either full-width hero `width="860"` for `library.png` followed by a 2-column HTML `<table>` for the remaining shots at `width="420"`, or two stacked 2-column rows).
  - Every `<img>` tag carries an explicit `alt` attribute and a one-line `<sub>` caption naming the exact screen and controls visible.
- **Still vs Animation:** Stills only for 1.0. Candidates (`darktable`, `RawTherapee`, `ripgrep`, `helix`) use crisp high-DPI PNG stills because animated GIFs introduce 8-bit palette banding on photographic gradients and inflate git clone size.
- **Transitional Rule While Retakes Are Pending:** Never leave a photo manager's `README.md` with zero rendered images. Keep `library.png` and `edit.png` (from `assets/screenshots/`) rendered with an explicit caption noting the capture commit (`4219a08`, 2026-11-02) until the 6-shot retake replaces them.

---

## 4. What the Repository Gets Wrong (Verified Against `crates/` at `149c946`)

We audited the pre-Kiro `README.md`, `docs/features.md`, `assets/screenshots/README.md`, and `book/src/status.md` against the Rust source in `crates/`. Below is every stale, false, or unsupported claim found at HEAD `149c946`.

### Finding F1: Themes and System Appearance Falsely Listed as "Not built yet"
- **Where claimed:**
  - Pre-Kiro `README.md:64`: `"No dark or OLED theme."`
  - `docs/features.md:124`: `"No dark or OLED theme."`
  - `docs/features.md:144`: `"Accessibility: ... follow system appearance ... (docs/TODO.md:81-85)."`
  - `book/src/status.md:27`: `"No dark mode or themes. The interface is unthemed."`
- **Code truth at HEAD:**
  - `crates/fotella-ui/src/theme.rs:48-61` defines four built-in themes in `Theme::ALL`: `Theme::ClassicLight` ("Classic Light"), `Theme::Dark` ("Dark"), `Theme::Pro` ("Pro (18% grey)"), and `Theme::Oled` ("OLED Black").
  - `crates/fotella-ui/src/prefs.rs:19-46` defines `ThemeChoice` (`Auto`, `ClassicLight`, `Dark`, `Pro`, `Oled`), persisted in `presentation.ini`.
  - `crates/fotella-ui/src/gallery/settings_panel.rs:120-143` wires all five theme radio buttons (`Follow system`, `Classic Light`, `Dark`, `Pro (18% grey)`, `OLED Black`) in the Settings modal, and `crates/fotella-ui/src/gallery.rs:4183-4205, 5989-6009` applies them live and polls `iced::window::system_theme()` when `ThemeChoice::Auto` is active.
  - `crates/fotella-ui/src/theme.rs:64-97` loads a user `theme.toml` overlay that can customize all 64 colour tokens (documented in `docs/theme-customisation.md:1-113`).

### Finding F2: Virtual Albums, Stars, Keywords, Captions, and Hidden Photos Falsely Listed as "Not built yet" in `docs/features.md` and Pre-Kiro `README.md`
- **Where claimed:**
  - Pre-Kiro `README.md:17-18`: `"the empty Albums, People and Places entries are placeholders: they are drawn disabled and do nothing yet."`
  - Pre-Kiro `README.md:65` and `docs/features.md:125`: `"No albums, stars, keywords or quick tags."`
  - `docs/features.md:141-142`: Lists `"Albums as virtual groupings"` and `"Star model"` under `"Planned for 1.0"`.
- **Code truth at HEAD:**
  - **Virtual Albums are built and wired:** `crates/fotella-ui/src/gallery/albums.rs:16-327` and `crates/fotella-app/src/albums.rs` implement virtual albums (`File > New Album...` / `Cmd+N`, album title/description editing in `fotella-albums.ini`, `Add to Album` toolbar button at `shell.rs:1047-1051`, left-rail album selection filtering the grid at `shell.rs:1178-1186`, and per-photo album membership in `.fotella.ini`).
  - **Stars are built and wired:** `crates/fotella-ui/src/gallery/meta.rs:80-136` implements star toggling via `Picture > Star` (`shell.rs:825`), the status-bar star button (`shell.rs:1481-1489`), the toolbar Starred filter button (`shell.rs:988-993`), `View > Show Starred Only` (`shell.rs:774`), and `Edit > Select Starred` (`shell.rs:735`). Only keyboard numeric star ratings (`docs/TODO.md:61`) and the per-folder header `Star` icon remain unbuilt/disabled.
  - **Keywords, Captions, and Hidden state are built and wired:** `crates/fotella-ui/src/gallery/meta.rs:54`, `crates/fotella-ui/src/gallery.rs:3060-3068`, and `crates/fotella-app/src/metadata.rs:17-18` store captions, keywords, and hidden flags in `.fotella.ini`. The toolbar search bar matches file names, captions, keywords, and album titles (`shell.rs:1027`, `gallery.rs:2362-2382`). Meanwhile, `View > Tags` (`Cmd+T`) and the status-bar `Tags` button remain disabled with `"Tags have no model yet"` (`shell.rs:44`, `commands.rs:513`), and `View > Search Options`'s disabled tooltip at `shell.rs:767` still stale-reads `"Search matches file names and captions only"`.

### Finding F3: Printing and Picture Collage Falsely Listed as "Not built yet" in `docs/features.md` and Pre-Kiro `README.md`
- **Where claimed:**
  - Pre-Kiro `README.md:67` and `docs/features.md:127`: `"No face recognition, maps or places, cloud drives, collages or printing."`
  - Pre-Kiro `README.md:111-126`: Workspace layout table omits `crates/fotella-print` entirely (even though `Cargo.toml:15` includes `crates/fotella-print`).
- **Code truth at HEAD:**
  - `crates/fotella-print/src/lib.rs:1-123`, `crates/fotella-ui/src/print_view.rs:1-250`, `crates/fotella-ui/src/collage_view.rs:1-250`, and `crates/fotella-app/src/output_worker.rs:1-250` are implemented and wired.
  - `File > Print...` (`shell.rs:697`, `commands.rs:456-463`) and the status-bar Print button (`shell.rs:1506-1508`) open the Print modal (`Single`, `2x2`, `3x3`, `6x4 ContactSheet` layouts; 8 paper sizes; 150/300/600 DPI; sRGB/DisplayP3/AdobeRGB; PDF export or CUPS/GDI print spool with `output-journal.fojl` crash recovery and `Tools > Output Jobs...`).
  - `Create > Picture Collage...` (`shell.rs:844`, `commands.rs:379-385`) opens the Collage workspace (`Grid`, `Mosaic`, `Frame Mosaic`, `Contact Sheet`). Note that the per-folder header `Collage` button in the library grid remains disabled while `Create > Picture Collage...` is live.

### Finding F4: Device and Folder Import Falsely Listed as "Not built yet" in `docs/features.md` and Pre-Kiro `README.md`
- **Where claimed:**
  - Pre-Kiro `README.md:68` and `docs/features.md:128`: `"No device import."`
  - `docs/features.md:139`: Lists `"Device and folder import with shoot grouping, content-based duplicate detection, erase only after a verified copy"` solely under `"Planned for 1.0"`.
- **Code truth at HEAD:**
  - `crates/fotella-app/src/import.rs:1-250`, `crates/fotella-app/src/library_ui.rs:1-300`, and `crates/fotella-ui/src/gallery/shell.rs:230-394` implement **Guided Import** (`File > Import From...`, `shell.rs:662`, `commands.rs:421-424`), **Folder Manager** (`Tools > Folder Manager...`, `shell.rs:233-295`), `File > Add Folder to Library...` (`shell.rs:651`), and `File > Add File to Library...` (`shell.rs:656`).
  - Guided Import scans mounted volumes for DCIM shoots, detects content duplicates, writes a durable crash-recoverable import journal before copying bytes, and gates source erasure behind verified copies (`shell.rs:297-394`). Direct camera PTP/MTP connections remain unsupported in 1.0 (`shell.rs:325`). Note also an internal UI inconsistency: the toolbar `Import` button at `shell.rs:1041-1045` is still hardcoded disabled with `"No import engine yet; fotella reads the folder it was opened on"`, even though `File > Import From...` is wired and enabled.

### Finding F5: Per-Folder `Play` Button and Slideshow Falsely Called a Disabled Placeholder
- **Where claimed:**
  - Pre-Kiro `README.md:16-18`: `"The per-folder buttons (Play, Collage, Movie, Star, Save, Share, Sync to Web) ... are placeholders: they are drawn disabled and do nothing yet."`
- **Code truth at HEAD:**
  - In `assets/screenshots/library.png`, the green `Play` triangle button on every folder header is visibly enabled (bright green), contradicting the caption right below it.
  - In `crates/fotella-ui/src/gallery.rs:4733-4747` (`Press::HeaderAction(f, a)`) and `crates/fotella-ui/src/gallery/slideshow.rs:1-250`, `HeaderAction::Play` is live and launches the chromeless crossfading slideshow for that folder (also reachable via `View > Slideshow` / `Cmd+4` and the Edit screen `Play` button). Only the remaining six folder-header buttons (`Collage`, `Movie`, `Star`, `Save`, `Share`, `Sync to Web`) are disabled placeholders (`docs/features.md:19-20` fixed `Play`, whereas pre-Kiro `README.md:16` did not).

### Finding F6: Compute Backend Selection and Display Lookup Table Misstated
- **Where claimed:**
  - Pre-Kiro `README.md:69-70` and `docs/features.md:110-111, 129`: `"Edit, preview and thumbnail operations run on the CPU. The application opens a GPU device only for a display lookup table, which is armed on a colour-managed display. User-selectable CPU or GPU execution is planned."`
  - Pre-Kiro `README.md:121` and `docs/wiki/Architecture.md:21`: `"fotella-gpu: Preview kernels and a display lookup table on wgpu. The application uses only the display lookup table, on a colour-managed display."`
- **Code truth at HEAD:**
  - **User-selectable compute backend is already wired in the UI:** `crates/fotella-ui/src/gallery/settings_panel.rs:170-222` and `crates/fotella-ui/src/gallery.rs:4262-4274` (`Message::SetBackend`) provide radio buttons for `Automatic`, `CPU`, and `GPU where a node has a kernel`, persisted to `settings.json`, plus a live per-node backend execution table in the Performance panel (`gallery.rs:4393-4427`).
  - **Why preview nodes still run on CPU at runtime:** `crates/fotella-gpu/src/lib.rs:216-267` implements 5 WGSL compute shaders (`Exposure`, `Contrast`, `WhiteBalance`, `Saturation`, `Levels`), and `crates/fotella-ui/src/gallery.rs:6774-6785` explains why V2 preview currently passes `gpu: Err(&no_gpu)`: `"the application's GPU device (...) is open, but the version 2 preview runs no GPU kernels until their GPU memory is accounted for"`.
  - **Why the display LUT is NOT armed at runtime:** `crates/fotella-app/src/main.rs:353-355` defines `const COMPOSITOR_OBSERVATIONS: &[CompositorObservation] = &[];` ("No platform compositor path is observed in-tree yet; every platform therefore reports an unverified compositor and takes the sRGB fallback"). Consequently, `DisplayPath::open` (`crates/fotella-image/src/display.rs:24-27`) never arms the GPU display LUT on any platform today. Saying the LUT "is armed on a colour-managed display" overstates runtime behaviour.

### Finding F7: Built Editing and Library Features Omitted from `docs/features.md`
- **Where omitted:** `docs/features.md:7-107` ("What works today") omits major user-visible capabilities that are implemented and tested in `crates/`:
  1. **Themes (`ClassicLight`, `Dark`, `Pro`, `Oled`, `Auto`) and `theme.toml` overrides** (`crates/fotella-ui/src/theme.rs:48-97`, `settings_panel.rs:120-143`).
  2. **Virtual Albums (`File > New Album...`, `Add to Album`, `fotella-albums.ini`)** (`crates/fotella-ui/src/gallery/albums.rs`, `crates/fotella-app/src/albums.rs`).
  3. **Stars, Captions, Keywords, and Hidden photo filtering** (`crates/fotella-ui/src/gallery/meta.rs:54-136`).
  4. **Guided Import (`File > Import From...`) and Folder Manager (`Tools > Folder Manager...`)** (`crates/fotella-app/src/import.rs`, `crates/fotella-app/src/library_ui.rs`).
  5. **Printing (`File > Print...`) and Picture Collage (`Create > Picture Collage...`)** (`crates/fotella-print`, `crates/fotella-ui/src/print_view.rs`, `collage_view.rs`).
  6. **Text tool (`Op::Text`), I'm Feeling Lucky, Warmify, Sharpen, Compare (`AB`, `AA`, `Hold Before`), Copy/Paste All Effects and Text, Reset All / Revert, and Edit viewport zoom (`Fit`, `Fill`, `1:1`, full-resolution detail load)** (`crates/fotella-ui/src/gallery/edit_screen.rs`, `compare.rs`, `batch.rs`, `viewport.rs`).
  7. **Capture-month Timeline (`View > Timeline`, `Cmd+5`), Slideshow (`View > Slideshow`, `Cmd+4`), Picture Properties & Adjust Date/Time, Exact-Duplicate filter chip, in-app Cut/Copy/Paste between folders, and single-photo chromeless viewer (`fotella <photo>`)** (`timeline.rs`, `slideshow.rs`, `properties.rs`, `clipboard.rs`, `viewer.rs`).
  8. **Reduce motion preference and window/session state persistence** (`settings_panel.rs:150-168`, `prefs.rs:125-187`).

### Finding F8: `book/src/introduction.md` and `book/src/status.md` Are Frozen at 2026-10-15
- **Where claimed:** `book/src/introduction.md:38-40` ("can scan a folder, index it, decode JPEG and PNG... Most of the feature set is not built yet") and `book/src/status.md:1-33` ("As of 2026-10-15, after two build rounds... No editing. No crop, straighten, tune, red eye or text... No export").
- **Code truth at HEAD:** Every item in `book/src/status.md:25-29` except video, HEIC, faces, maps, and cloud is now built.

---

## 5. The Honest-Status Problem (Workspace `1.0.0`, Unreleased, No Binary Artifact)

Fotella's `Cargo.toml:3` sets `version = "1.0.0"`, while `docs/TODO.md:13` and `docs/releases/1.0-release-ledger.md` show that no `.dmg`, `.msi`, `.AppImage`, or `.deb` has been built and no GitHub Release exists.

### How a 1.0 Front Page Communicates This Without Reading as Unfinished

1. **Distinguish software completeness from release packaging:**
   - State clearly in the badge row (`status: unreleased (build from source)`, `workspace: 1.0.0`) and in a top `[!IMPORTANT]` callout under `## Status` that the 1.0 feature set on `main` runs from source today, while release packaging (`.dmg`, `.msi`, `.AppImage`, `.deb`) and release smoke gates are the remaining step before tagging a downloadable release.
2. **Give an immediate, zero-risk verification path:**
   - Pair the `Status` notice directly with the 4-line `scripts/build-app.sh` + `python3 scripts/make-sample-photos.py /tmp/fotella-samples` command block so an evaluator can build and inspect a populated 17-photo library in two minutes without touching personal files.
3. **Separate platform test evidence from GUI verification:**
   - Follow `zed-industries/zed`'s pre-release platform matrix pattern: report exact test counts per OS (`macOS` daily GUI + hardware tests; `Linux` 789 tests + clippy clean on headless Ubuntu 24.04; `Windows` 775 tests passing on Windows Server 2022, 18 `result_large_err` clippy errors in `fotella-thumb`, GUI unverified on Linux/Windows). Candour with exact numbers reads as rigorous engineering rather than an abandoned prototype.

---

## 6. Rulings on Each Finding

- **Ruling R1 (Front-Page Structure & Boundary):** `README.md` must follow the 7-block order in Section 2 (`Header/Badges/Nav` -> `Pitch` -> `Status Callout` -> `Screenshots` -> `What It Does Today + Not Built` -> `Build, Run & Sample Library` -> `Platforms, Guarantees, Docs & Licence`) in ~140-170 lines, deferring operational manuals, CLI tables, and the 20-crate inventory to `docs/wiki/`.
- **Ruling R2 (Screenshots on Front Page):** `README.md` must not ship with zero rendered screenshots. Until the 6-shot retake in Section 3.1 lands, `README.md` must either render the retake set immediately or keep `library.png` and `edit.png` visible with an explicit caption noting they were captured at commit `4219a08` (2026-11-02) and linking to `docs/wiki/Screenshot-Plan.md`. The 1.0 retake must replace the redundant `edit.png` + `edit-sepia.png` pair with `edit-compare.png` (`AB` compare + histogram) and add a `Pro` or `Dark` theme shot.
- **Ruling R3 (Themes & System Appearance):** Remove `"dark theme"`, `"No dark or OLED theme"`, and `"follow system appearance"` from all `"Not built"` lists in `README.md`, `docs/features.md`, and `docs/wiki/`. State the code truth: four built-in themes (`Classic Light`, `Dark`, `Pro (18% grey)`, `OLED Black`), `Follow system` appearance tracking, and user `theme.toml` colour-token overrides are built and wired (`crates/fotella-ui/src/theme.rs:48-97`, `settings_panel.rs:120-143`).
- **Ruling R4 (Compute Backend & Display LUT):** Remove `"user choice of CPU or GPU"` from `"Not built"` lists and correct the display LUT claim in `README.md`, `docs/features.md`, `docs/wiki/Editing.md`, and `docs/wiki/Architecture.md`. State the code truth: user selection between `Automatic`, `CPU`, and `GPU where a node has a kernel` is wired in the Settings/Performance panel (`settings_panel.rs:170-222`) alongside a per-node backend report; `fotella-gpu` implements 5 WGSL pixel kernels (`crates/fotella-gpu/src/lib.rs:216-267`), but V2 preview keeps GPU kernels off until GPU memory is governed (`gallery.rs:6778-6781`), and the display LUT takes the sRGB fallback on all platforms because `COMPOSITOR_OBSERVATIONS` is currently empty (`crates/fotella-app/src/main.rs:353-355`).
- **Ruling R5 (`docs/features.md` Synchronization):** Update `docs/features.md` so `"Not built yet"` (`lines 122-132`) and `"What works today"` (`lines 7-112`) match the codebase at HEAD: move Virtual Albums, Stars, Keywords, Captions, Hidden photos, Guided Import, Folder Manager, Printing, Picture Collage, Themes, Compare, Timeline, Slideshow, Properties, Text tool, I'm Feeling Lucky, and Compute backend selection into `"What works today"` with their crate and test citations.
- **Ruling R6 (Unbound Keyboard Shortcuts in Wiki Docs):** Do not document `Cmd+M` (Import From), `Cmd+O` (Add File), `Cmd+P` (Print), or `Cmd+F` (Search) as active keyboard shortcuts in `docs/wiki/`. In `crates/fotella-ui/src/gallery/commands.rs:173-233, 294-301`, those four entries have `bound: false`. Document only shortcuts where `bound: true` (`Cmd+N`, `Cmd+1..5`, `Cmd+Z`, `Cmd+Y`, `Cmd+A`, `Cmd+D`, `Cmd+X`, `Cmd+C`, `Cmd+V`, `Cmd+Q`, `Delete`, `F2`).
- **Ruling R7 (Search Scope Accuracy):** State in `README.md` and `docs/wiki/Library-and-Albums.md` that toolbar search matches file names, captions, keywords, and album titles (`crates/fotella-ui/src/gallery/shell.rs:1027`, `gallery.rs:2362-2382`).
- **Ruling R8 (Edit Screen Exposure Slider & `presentation.ini` Accuracy):** In `docs/wiki/Editing.md`, state as verified fact from `crates/fotella-ui/src/gallery/edit_screen.rs:13-20` that the Tuning tab exposes four sliders (`Fill Light`, `Highlights`, `Shadows`, `Color Temperature`) plus the neutral colour picker, while `Exposure` is an engine/scripted operation without a slider on the Tuning tab. In `docs/wiki/Files-Fotella-Writes.md:27`, correct `presentation.ini`: it is the active live file where `PresentationPrefs::save` (`crates/fotella-ui/src/prefs.rs:125-145`) persists theme, reduced motion, thumbnail size, window geometry, and rail state.
- **Ruling R9 (Dangling Links in `README.md` and `docs/wiki/`):** Every file linked from `README.md`, `docs/wiki/Home.md`, and `docs/wiki/_Sidebar.md` (specifically `docs/wiki/Screenshot-Plan.md` and `docs/wiki-publishing.md`) must exist on disk before the lane closes.
- **Ruling R10 (Honest Status Framing):** Keep the top `[!IMPORTANT]` unreleased callout, the `scripts/build-app.sh` + `scripts/make-sample-photos.py` onboarding commands, and the 3-platform verification table on `README.md` and `docs/wiki/Status-and-Platforms.md`.

---

## 7. Review of Kiro's Landed `README.md` and `docs/wiki/`

Kiro's updated `README.md` (`lines 1-151`), `docs/wiki-publishing.md` (`lines 1-59`), and all 15 files under `docs/wiki/` (`Home.md`, `_Sidebar.md`, `Status-and-Platforms.md`, `Getting-Started.md`, `FAQ.md`, `Library-and-Albums.md`, `Importing-Photos.md`, `Editing.md`, `Export-and-Metadata.md`, `Print-and-Collage.md`, `Command-Line.md`, `Files-Fotella-Writes.md`, `Architecture.md`, `Roadmap.md`, `Contributing.md`, `Screenshot-Plan.md`) have landed on disk and were inspected line by line against Rulings R1-R10.

### 7.1 What Kiro Got Right

- **Meets R1 (Front-Page Structure & Boundary), R9 (All Wiki Links Resolve), and R10 (Honest Status):** `README.md:1-151` follows the 7-block order (centered header/badges/nav at `lines 1-21`, 4-line pitch at `lines 23-26`, `[!IMPORTANT]` unreleased status callout at `lines 28-36`, screenshots section at `lines 38-54`, present-tense capability table at `lines 55-71`, `scripts/build-app.sh` + `make-sample-photos.py` build/run guide at `lines 73-110`, platform matrix at `lines 111-121`, guarantees at `lines 123-134`, documentation map at `lines 135-142`, and licence + `rawler` LGPL isolation note at `lines 144-151`). `docs/wiki-publishing.md:1-59` cleanly defines the boundary between `README.md`, `docs/wiki/`, and `docs/features.md`.
- **Fixes F2, F3, F4, F5 on `README.md`:** Kiro's capability table (`README.md:60-68`) and Wiki pages (`Library-and-Albums.md`, `Importing-Photos.md`, `Editing.md`, `Print-and-Collage.md`) accurately promote Virtual Albums, Stars, Captions, Keywords, Hidden photos, Timeline, Slideshow, Properties, Guided Import (with verified-copy erase gating), Compare (`AB`, `AA`, `Hold Before`), Text, and Print/Collage into what Fotella does today.

### 7.2 Defects Requiring Correction in Kiro's Output

1. **Violates R3 (Themes & Follow System Appearance Falsely Marked Unbuilt):**
   - `README.md:69`: Lists `"Not built: dark theme, ..."`
   - `docs/wiki/FAQ.md:24`: States `"**Is there a dark theme?** No. Following the system appearance is a 1.0 item that is not built yet."`
   - `docs/wiki/Editing.md:52`: Lists `"a dark theme"` under `"Not built"`.
   - `docs/wiki/Roadmap.md:17`: Lists `"reduced motion, ... follow system appearance"` as unbuilt 1.0 items.
   - *Fix required:* `Dark`, `Pro (18% grey)`, and `OLED Black` themes plus `Follow system` appearance (`ThemeChoice::Auto`) and `Reduce motion` are already built and wired (`crates/fotella-ui/src/theme.rs:48-97`, `crates/fotella-ui/src/gallery/settings_panel.rs:120-168`). Kiro relied on the stale lines in `docs/features.md:124, 144`.
2. **Violates R4 (Compute Choice and GPU / Display LUT Misstated):**
   - `README.md:69-70`: Lists `"user choice of CPU or GPU"` under `"Not built"`.
   - `docs/wiki/Editing.md:53` and `docs/wiki/Architecture.md:21`: Claim `"the GPU opens only for a display lookup table on a colour-managed display"`.
   - `docs/wiki/Roadmap.md:19`: Lists `"User-selectable CPU or GPU execution, with an honest report of which operations ran where"` as unbuilt.
   - *Fix required:* The CPU/GPU selector (`Automatic`, `CPU`, `GPU where a node has a kernel`) and per-node backend report are already wired in `settings_panel.rs:170-222` and `gallery.rs:4393-4427`; `fotella-gpu` has 5 WGSL pixel kernels (`crates/fotella-gpu/src/lib.rs:216-267`) that remain gated off in V2 preview until GPU memory is governed (`gallery.rs:6778-6781`), and the display LUT is currently never armed because `COMPOSITOR_OBSERVATIONS` is empty (`crates/fotella-app/src/main.rs:353-355`).
3. **Violates R6 (Documents Unbound Keyboard Shortcuts as Active):**
   - `docs/wiki/Importing-Photos.md:3`: `"File > Import From... (Cmd+M) opens Guided Import."` (`commands.rs:179` has `bound: false`).
   - `docs/wiki/Importing-Photos.md:25`: `"File > Add File to Library... (Cmd+O)"` (`commands.rs:173` has `bound: false`).
   - `docs/wiki/Print-and-Collage.md:3`: `"File > Print... (Cmd+P)"` (`commands.rs:219` has `bound: false`).
   - `docs/wiki/Library-and-Albums.md:17`: `"The toolbar search field; Cmd+F focuses it"` (`commands.rs:298` has `bound: false`).
   - *Fix required:* Remove `(Cmd+M)`, `(Cmd+O)`, `(Cmd+P)`, and `Cmd+F focuses it`, or explicitly note that those four accelerators have `bound: false` at HEAD.
4. **Violates R7 and R8 (Minor Factual Inaccuracies in Wiki Pages):**
   - `docs/wiki/Library-and-Albums.md:17`: Says `"Search file names and captions"`. Should say `"Search file names, captions, keywords and album titles"` (`shell.rs:1027`, `gallery.rs:2362-2382`).
   - `docs/wiki/Editing.md:21`: Says `"Whether the Edit screen shows an Exposure slider is unverified."` `crates/fotella-ui/src/gallery/edit_screen.rs:13-20` verifies that Tuning has four sliders (`Fill Light`, `Highlights`, `Shadows`, `Color Temperature`) and no `Exposure` slider.
   - `docs/wiki/Files-Fotella-Writes.md:27`: Describes `presentation.ini` as `"Older presentation preferences, read once to migrate them into the settings file."` In fact, `PresentationPrefs::save` (`crates/fotella-ui/src/prefs.rs:125-145`) actively writes `presentation.ini` whenever theme, reduced motion, thumbnail size, or window layout changes (`settings.json` only stores `PerformanceSettings`).
5. **Violates R2 (Zero Rendered Screenshots on Front Page + Redundant Edit Shots in `Screenshot-Plan.md`):**
   - `README.md:38-54` and `docs/wiki/Screenshot-Plan.md:10-11` remove all `<img>` tags from `README.md` until retakes run, leaving a photo-manager front page with zero images.
   - `docs/wiki/Screenshot-Plan.md:41-50` keeps both `edit.png` (B&W) and `edit-sepia.png` (Sepia) on the Effects tab while omitting a `Dark` or `Pro (18% grey)` theme shot and a Guided Import shot.
6. **Violates R5 (`docs/features.md` Left Unchanged):**
   - Because `docs/features.md` was outside Kiro's write scope, `README.md:57, 71` and `docs/wiki-publishing.md:16-17` treat `docs/features.md` as the authoritative ledger even though `docs/features.md:124-129` directly contradicts `README.md:62-68` by claiming `"No albums, stars, keywords or quick tags"`, `"No ... collages or printing"`, and `"No device import"`. `docs/features.md` must be updated per Ruling R5.
