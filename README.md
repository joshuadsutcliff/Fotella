<h1 align="center">Fotella</h1>

<p align="center">
  A native, offline-first desktop photo manager and non-destructive editor, written in Rust.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/status-unreleased-orange" alt="Status: unreleased">
  <img src="https://img.shields.io/badge/version-1.0.0%20(workspace)-lightgrey" alt="Workspace version 1.0.0">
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

> [!IMPORTANT]
> **Fotella is unreleased, and there is nothing to download.** There is no GitHub Release, no installer and no
> package. The workspace version is 1.0.0 as a label only. The 1.0 release criteria in
> `docs/reviews/2026-11-07-fotella-1.0-remediation-plan.md` are not met at this head, and there is nothing to
> download. The release checks are in [docs/releases/](docs/releases/). A first macOS disk image has been
> built on the development machine for those checks; it is ad-hoc signed and not notarised, has not passed them, and is not published. The
> Windows and Linux packages are not built yet. To try Fotella today, build it from source (below).

The 1.0 scope is set in the [ratified design and build plan](docs/2026-10-15-Ratified-Design-and-Build-Plan.md);
open work is listed in [docs/TODO.md](docs/TODO.md), which was last changed on 2026-11-01 and lags the code, and in
[docs/releases/](docs/releases/).

## Screenshots

Every image is drawn from a generated sample library, never from personal photos. They are macOS captures made on
2026-11-07; there are no Windows or Linux screenshots yet.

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

Each line is backed by source and a test in [docs/features.md](docs/features.md). The
[wiki pages](docs/wiki/Home.md) explain how to use each one.

| Area | State at this head |
|---|---|
| Library | Folders are scanned in place into a rebuildable SQLite index. Search matches file names, captions, keywords and album titles. A duplicate filter, stars, captions, keywords, hidden photos, virtual albums, a capture-month timeline, a slideshow and a Properties panel are wired. |
| Import | Guided import copies a shoot from a mounted volume's DCIM folder into a library folder through a journal; erasing the source is offered only after a verified copy. |
| Editing | Crop, straighten, rotate, red eye, retouch, tuning, a dozen effects, text, copy and paste of adjustments, Before and After compare. Undo and redo survive a restart. |
| Export | JPEG or PNG with an embedded output profile and a metadata choice (keep or strip). Export Album writes every photo in one pass. |
| RAW | Decoded in an isolated worker process with a 30-second timeout and a memory ceiling. Colour-managed RAW decode is still open for 1.0. |
| Print and collage | Writes a PDF or an image file; a system-printer path exists and is unverified against a real printer. |
| Appearance | Follow system, Classic Light, Dark, Pro grey and OLED Black themes, a reduce-motion choice, and a `theme.toml` colour overlay. |
| Compute | Settings has an Automatic, CPU or GPU choice and a per-node report. At this head every preview node runs on the CPU, and the colour-managed display path takes its sRGB fallback. |

Not built: video playback, face recognition, maps and places, cloud drives, direct camera or phone connections
(PTP and MTP), colour-managed display output, and HEIC. The AI layer is off by default and runs no model. Many menu items for those are drawn
disabled, with the reason on hover. The full list is in [docs/features.md](docs/features.md#not-built-yet).

## Build from source

Fotella needs Rust 1.95 or newer (`rust-version` in `Cargo.toml`); `rust-toolchain.toml` selects the stable
channel.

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

The three platforms are not at parity. Details and evidence: [docs/features.md](docs/features.md#platforms).

| Platform | Position at this head |
|---|---|
| macOS | The daily development path. The window is seen here. Delete to the system Trash, with Undo, works only here. |
| Linux | The workspace test suite and clippy passed on a headless Ubuntu 24.04 VM at commit 129c276 plus that round's fixes (2026-11-01 leg). No window has been opened on Linux; the GUI is unverified. |
| Windows | The workspace test suite passed on a Windows Server 2022 VM (2026-11-01 leg record). On that leg, clippy failed with 18 `result_large_err` errors in `fotella-thumb`, per the leg record. On 2026-11-02 a window opened in a remote desktop session on a software display adapter and closed cleanly; what it drew was not inspected, so the GUI is otherwise unverified. |

Hosted CI is defined and runs only when triggered by hand; no green hosted run is on record.

## Guarantees

- **Non-destructive editing.** Edits, stars, captions, keywords, hidden state, album membership and capture-date
  overrides are stored in `.fotella.ini` in the photo's folder. Editing does not rewrite the original file
  (test: `crates/fotella-app/src/edits.rs:1053`).
- **File operations are explicit.** The only commands that move or remove an original are the ones you run: Delete
  (macOS Trash, with Undo), Cut and Paste (a move), and Import with its optional erase after a verified copy.
- **Offline-first.** A search of `crates/fotella-app` and `crates/fotella-ui` for HTTP and socket clients found no
  match on 2026-11-07. Menu items that would need a web service are disabled. See [SECURITY.md](SECURITY.md).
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
