<a id="readme-top"></a>

<div align="center">
  <img src="assets/icon/fotella-master-1254.png" width="96" alt="Fotella icon">
  <h1>Fotella</h1>
  <p><strong>A native, offline-first desktop photo organizer and non-destructive editor in Rust for macOS, Windows, and Linux.</strong></p>

[![Latest release][release-shield]][release-url]
[![License][license-shield]][license-url]
[![Platforms][platforms-shield]][install-anchor]
[![Rust][rust-shield]][build-anchor]

  <p>
    <a href="#install"><strong>Download</strong></a>
    &nbsp;&middot;&nbsp;
    <a href="https://joshuasutcliff.com/projects/fotella"><strong>Project Page</strong></a>
    &nbsp;&middot;&nbsp;
    <a href="docs/wiki/Home.md"><strong>Docs</strong></a>
    &nbsp;&middot;&nbsp;
    <a href="https://github.com/joshuadsutcliff/Fotella/issues/new?template=bug_report.md"><strong>Report Bug</strong></a>
    &nbsp;&middot;&nbsp;
    <a href="https://github.com/joshuadsutcliff/Fotella/issues/new?template=feature_request.md"><strong>Request Feature</strong></a>
  </p>
</div>

<p align="center">
  <img src="assets/screenshots/library.png" alt="The Fotella library: folder rail on the left and a thumbnail grid grouped by folder">
  <br>
  <sub>The Fotella library: folder rail on the left and a thumbnail grid grouped by folder.</sub>
</p>

<details>
  <summary><strong>Table of Contents</strong></summary>
  <ol>
    <li><a href="#what-fotella-does">What Fotella Does</a></li>
    <li><a href="#why-use-fotella">Why Use Fotella</a></li>
    <li><a href="#features">Features</a></li>
    <li><a href="#install">Install</a></li>
    <li><a href="#build-from-source">Build from source</a></li>
    <li><a href="#requirements">Requirements</a></li>
    <li><a href="#keyboard-shortcuts">Keyboard shortcuts</a></li>
    <li><a href="#known-limits">Known limits</a></li>
    <li><a href="#faq">FAQ</a></li>
    <li><a href="#documentation">Documentation</a></li>
    <li><a href="#licence">Licence &amp; Credits</a></li>
  </ol>
</details>

---

## What Fotella Does

1. **Organize your existing folders:** Browse photos where they already live with a folder-grouped thumbnail grid, Tree View, Flat List, Timeline, stars, captions, keywords, virtual albums, and duplicate filtering.
2. **Edit without rewriting originals:** Crop, straighten, fix red-eye, tune light and colour, apply 36 effects, and batch-edit while saving changes to a small `.fotella.ini` sidecar beside each photo.
3. **Compare before and after:** View Before and After side by side or hold to peek at the original while panning and zooming both panes together.
4. **Import safely from cameras and cards:** Copy shoots into dated subfolders with content deduplication, crash-safe resume, and card erase only after copy verification.
5. **Print, collage, export, and undo deletes:** Output PDFs, contact sheets, collages, and resized JPEG/PNG files with EXIF/XMP/IPTC control, plus journaled Undo Delete across restarts.

## Why Use Fotella

- **Your originals stay untouched:** Crops, effects, stars, captions, and keywords save to `.fotella.ini` sidecars, with undo and redo history that survives a restart.
- **No forced library copy or cloud lock-in:** Fotella indexes folders in place and moves or renames files only when you run a command that asks for it.
- **Offline by default:** No account, no cloud sync, and no telemetry. The only network call is an optional signed update check you can switch off in Settings.
- **A broken RAW file cannot crash the app:** Camera RAW files decode in a separate worker process with a timeout and a memory ceiling.
- **The catalogue can always be rebuilt:** The SQLite index lives in your user cache folder and rebuilds cleanly from your folders and sidecars if ever damaged.

## What's new in 1.1.0

- **In-app updates.** Help > Check for Updates (also in Settings) reads a signed update feed, downloads the new
  version, checks its minisign signature, and installs it. Fotella checks once a day at launch unless you switch
  "Check for updates on launch" off.
- **A signed Mac app.** The macOS build is signed with an Apple Developer ID and notarized by Apple, so it opens
  without the "unidentified developer" warning.

Fotella 1.0.2 and earlier have no updater. Install 1.1.0 by hand once. Later versions update from inside the app.

## Features

### Library

Open a folder and Fotella scans it, watches it for changes, and groups the thumbnails by folder. The folder rail has a
Tree View and a Flat List. You can filter by a capture-date range, show starred photos only, filter duplicates, and
search.

- Stars, captions, keywords and hidden photos.
- Virtual albums. A photo can be in an album without moving.
- Inline rename (`F2`), Batch Rename with Revert Last Batch Rename, and Move to New Folder.
- Adjust Date and Time sets a capture date in the sidecar without rewriting EXIF.
- Import a Picasa library (File > Import Picasa Library...) with a preview, then apply or undo.
- Five themes (Follow system, Classic Light, Dark, Pro grey, OLED Black), plus your own colours in `theme.toml`.

| Dark theme | Timeline (`Cmd+5`) | File menu |
|---|---|---|
| ![The library in the Dark theme](assets/screenshots/theme-dark.png) | ![The capture-month timeline over the library](assets/screenshots/timeline.png) | ![The File menu with album, import, export and print commands](assets/screenshots/file-menu.png) |

### Import from a camera or card

Import From... (`Cmd+M`) copies a shoot from a mounted card or camera's DCIM folder into a library folder. You pick
the photos, set dated subfolder rules, and can skip duplicates by content. The copy is journaled, so an interrupted
import can resume. Fotella offers to erase the card only after it has verified the copy.

### Editing

The Edit screen has three tool groups.

- **Basic Fixes:** Crop with aspect presets, Straighten, Red Eye (manual and automatic), I'm Feeling Lucky, Auto
  Contrast, Auto Color, Retouch, Text, Rotate and Flip.
- **Tuning:** Fill Light, Highlights, Shadows, Color Temperature and a Neutral Color Picker.
- **Effects:** 36 effects in three tabs, from Sepia, B&W and Film Grain to Lomo-ish, Cross Process, Polaroid,
  Pencil Sketch and Vignette.

Batch Edit applies the same adjustments to many selected photos at once.

![Applying Sepia, then Glow, then Film Grain to one photo on the Edit screen](assets/screenshots/effect-apply.gif)

| Tuning tab | Sepia with RGB histogram |
|---|---|
| ![The Tuning tab on the Edit screen with Fill Light 0.35, Shadows +0.25 and Color Temperature +0.20](assets/screenshots/edit.png) | ![The Sepia effect applied on the Edit screen, with the effect tiles and the RGB histogram](assets/screenshots/edit-sepia.png) |

### Compare before and after

Compare (`AB`) shows Before on the left and After on the right. Before keeps your crop, rotation and straightening
and drops every other edit. Hold Before shows the Before view for as long as you hold the button. Pan and zoom move
both panes together.

![The Compare view with Before in colour and After in black and white](assets/screenshots/compare.png)

![Pressing Hold Before twice on a black and white edit to show the colour Before view](assets/screenshots/compare-toggle.gif)

### Print, collage and export

- Print a single photo, several per page, or a contact sheet. Output goes to a PDF, a JPEG or PNG file, or your
  system printer.
- Picture Collage lays out the selected photos as a grid, mosaic, framed mosaic or contact sheet.
- Export Picture to Folder writes edited copies as JPEG or PNG with resize, quality and watermark options. Metadata
  (EXIF, XMP and IPTC) is kept by default, and you can mark single photos to strip it.
- Export an album, make a poster, or export a folder as an HTML page.
- E-Mail hands the photos to your local mail client. Set as Desktop makes a photo your wallpaper (macOS and Linux
  GNOME).

![The Picture Collage dialog with mode, paper and DPI settings](assets/screenshots/collage.png)

### Delete with Undo

On macOS and Linux, Delete moves photos to the system Trash and records the move in a journal, so Edit > Undo Delete
puts them back, even after a restart. On Windows, Delete keeps an Undo Delete copy and sends a copy to the Recycle
Bin.

![The Edit menu with Undo Delete (1 photo) after a photo was moved to the Trash](assets/screenshots/macos-trash-undo.png)

### Supported files

| Kind | Formats |
|---|---|
| Still images | JPEG, PNG, TIFF, WebP |
| HEIC and HEIF stills | macOS (through the system `sips` tool) and Windows (needs the Microsoft Store "HEIF Image Extensions" and "HEVC Video Extensions"). Not on Linux in 1.1.0. |
| Camera RAW | Canon CR2, CR3 and CRW, Nikon NEF, Sony ARW, Fujifilm RAF, Panasonic RW2, Olympus ORF, Pentax PEF, Adobe DNG, and more |

Embedded ICC profiles are honoured. Untagged files are treated as sRGB.

## Install

Download the file for your system from the
**[latest release](https://github.com/joshuadsutcliff/fotella-releases/releases/latest)**.

| System | File | Signing |
|---|---|---|
| macOS, Apple silicon | `Fotella-Mac-Apple-Silicon-<version>.dmg` | Developer ID signed and notarized |
| Windows, x86-64 | `Fotella-Windows-Installer-<version>.msi` | Not signed (SmartScreen warns) |
| Linux, x86-64 | `Fotella-Linux-<version>.AppImage` | Not signed |

The release also ships `Fotella-Mac-Apple-Silicon-Portable-<version>.tar.gz`, `.minisig` signature files, and the `latest.json`
update feed that the in-app updater reads.

**macOS.** Open the `.dmg` and drag Fotella into Applications. To confirm the signature, run:

```sh
spctl -a -vv /Applications/Fotella.app
```

The output should include `accepted` and `source=Notarized Developer ID`.

**Windows.** Run the `.msi`. It installs for the current user under `%LOCALAPPDATA%\Programs\Fotella` and does not
ask for administrator rights. When SmartScreen shows "Windows protected your PC", click **More info**, then **Run
anyway**.

**Linux.** Make the AppImage executable and run it:

```sh
chmod +x Fotella-Linux-<version>.AppImage
./Fotella-Linux-<version>.AppImage
```

If your system has no FUSE 2, run `./Fotella-Linux-<version>.AppImage --appimage-extract-and-run` instead.

## Build from source

You need Rust 1.95 or newer (`rust-version` in `Cargo.toml`). The repository pins Rust 1.99.1 in
`rust-toolchain.toml`, so `rustup` installs that version on the first build.

```sh
git clone https://github.com/joshuadsutcliff/Fotella.git
cd Fotella
scripts/build-app.sh --release
```

`scripts/build-app.sh` builds the `fotella` app and the `fotella-raw-worker` RAW decoder, and places the worker
beside the app. Run it without `--release` for a debug build in `target/debug`. A plain `cargo build -p fotella-app`
builds the app without RAW support and says so at startup.

To build and open a folder in one step on macOS or Linux:

```sh
./run-fotella.sh --release ~/Pictures
```

On Windows, install Git for Windows, then run `powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1` from the
repository folder.

### Try it with the sample library

Every screenshot in this README comes from a generated sample library, not from personal photos. Make the same
library and open it:

```sh
python3 scripts/make-sample-photos.py /tmp/fotella-samples
target/release/fotella /tmp/fotella-samples
```

The script writes 17 generated images in three folders, plus a `PROVENANCE.txt`. Nothing is downloaded, and the
images contain no faces and no text. On macOS it converts most files to JPEG and some to TIFF with `sips`. Where
`sips` is absent it keeps them as PNG.

Other command-line forms:

| Command | What it does |
|---|---|
| `target/release/fotella FOLDER` | Adds the folder to the library and opens it |
| `target/release/fotella PHOTO` | Opens the photo's folder with that photo selected |
| `target/release/fotella` | Opens the folders already in the library, or your Pictures folder |
| `target/release/fotella --help` | Prints every option |

## Requirements

| System | Requirement |
|---|---|
| macOS | macOS 11.0 or later on Apple silicon (arm64). There is no Intel build. |
| Windows | Windows on x86-64. HEIC needs the two Microsoft Store extensions named above. |
| Linux | x86-64 with glibc 2.35 or newer (Ubuntu 22.04 or later). |
| Source build | Rust 1.95 or newer and Bash. Python 3 for the sample library. |

## Keyboard shortcuts

On Windows and Linux, use `Ctrl` where this table shows `Cmd`.

| Action | Shortcut |
|---|---|
| Import From... (camera or card) | `Cmd+M` |
| Slideshow | `Cmd+4` |
| Timeline | `Cmd+5` |
| New Album | `Cmd+N` |
| Add File to Library | `Cmd+O` |
| Open in an external editor | `Cmd+Shift+O` |
| Search | `Cmd+F` |
| Folder rail: Tree View / Flat List | `Cmd+Shift+T` / `Cmd+Shift+L` |
| Edit View | `Enter` |
| Rename | `F2` |
| Locate on Disk | `Cmd+Enter` |
| Delete from Disk | `Delete` |
| Undo / Redo | `Cmd+Z` / `Cmd+Shift+Z` or `Cmd+Y` |
| Cut / Copy / Paste photos | `Cmd+X` / `Cmd+C` / `Cmd+V` |
| Select All / Invert Selection | `Cmd+A` / `Cmd+I` |
| Mark to Strip Metadata | `M` |
| Flip Horizontal / Flip Vertical | `Cmd+Shift+H` / `Cmd+Shift+V` |
| Print | `Cmd+P` |
| E-Mail | `Cmd+E` |
| Performance settings | `Cmd+,` |
| Close Photo | `Cmd+W` |
| Quit | `Cmd+Q` |

## Known limits

- **No video.** Video, MOV files and Live Photo motion do not play in 1.1.0. The video controls and the Movie command
  are disabled.
- **People, Places and cloud drives are not available.** The People and Places entries are drawn disabled ("No face
  recognition yet", "No places yet"). There is no cloud drive or cloud sync view.
- **No HEIC on Linux.** HEIC and HEIF decode only on macOS and Windows in 1.1.0.
- **The Windows installer is not signed.** SmartScreen warns on first run. The Linux AppImage is not signed either.
  The update feed is signed on every system, and Fotella checks that signature before it installs anything.
- **Windows and Linux 1.1.0 builds were not hand-tested on hardware.** The release smoke test was not run on the
  1.1.0 MSI or AppImage. The macOS build has the most testing.
- **Auto Color can leave a cast.** On some near-neutral subjects, for example shaded snow or paper under mixed light,
  Auto Color can leave a visible colour cast. It was not checked against a calibrated grey card.
- **Preview runs on the CPU.** The GPU option in Settings is disabled in this build, and display output uses an sRGB
  fallback rather than your monitor's profile.
- **Printing** was verified with PDF output and virtual print queues, not with physical printers.
- **Large RAW files need memory.** RAW decode reserves a fixed amount of memory per format, so on a machine with
  little free memory Fotella can refuse a RAW file that would fit.

## FAQ

**Will Fotella change my original photos?**
Editing does not rewrite the original file. The commands that move, rename or remove an original are ones you run on
purpose: Delete, Rename, Batch Rename, Move to New Folder, Cut and Paste, and Import with its optional erase after a
verified copy.

**What does Fotella write into my folders?**
A small `.fotella-root` marker in each folder you add, a `.fotella.ini` sidecar when you edit, star, caption, tag or
hide a photo, and a `fotella-exports` folder when you export. The index, thumbnails and album titles live in your user
cache folder, and settings live in your user config folder. See
[Files Fotella Writes](docs/wiki/Files-Fotella-Writes.md).

**Does Fotella send anything over the network?**
Only the update check. It fetches the signed `latest.json` feed from this project's GitHub releases once a day at
launch, and when you choose Check for Updates. Switch the launch check off in Settings with "Check for updates on
launch". Online album and upload commands are drawn disabled with the reason "fotella has no web services".

**How do updates work?**
From 1.1.0 on, Fotella downloads the new version, checks its minisign signature against a public key built into the
app, and installs it. If this install cannot update itself, Fotella shows a notice with a link to the release page.

**Is it a Lightroom replacement?**
No. It does not aim to be one.

**Where do I report a security problem?**
Privately, as [SECURITY.md](SECURITY.md) describes. Do not open a public issue.

## Documentation

- [Wiki home](docs/wiki/Home.md): [Getting Started](docs/wiki/Getting-Started.md),
  [Library and Albums](docs/wiki/Library-and-Albums.md), [Importing Photos](docs/wiki/Importing-Photos.md),
  [Editing](docs/wiki/Editing.md), [Export and Metadata](docs/wiki/Export-and-Metadata.md),
  [Print and Collage](docs/wiki/Print-and-Collage.md), [Command Line](docs/wiki/Command-Line.md),
  [Architecture](docs/wiki/Architecture.md) and [Roadmap](docs/wiki/Roadmap.md).
- [docs/features.md](docs/features.md): the feature ledger, with a source file or test for each statement.
- [docs/theme-customisation.md](docs/theme-customisation.md): your own colours with `theme.toml`.
- [docs/releases/1.0-release-ledger.md](docs/releases/1.0-release-ledger.md): build and verification records.
- `book/`: technical documentation as an mdBook (`mdbook serve book`).

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. Build with
`scripts/build-app.sh` so the RAW worker is in place, and use the sample library above for screenshots and bug
reports, never personal photos.

## Licence

Fotella is licensed under either of

- MIT licence ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

at your option.

The RAW decoder engine, rawler `0.8.0`, is licensed LGPL-2.1. It is linked only into the separate
`fotella-raw-worker` program, behind the off-by-default `rawler` feature of `fotella-image`. The `fotella` app itself
does not link it. Third-party notices are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), and the licence
checks are in [docs/licence-gates.md](docs/licence-gates.md).

## Credits

- The interface is built with [iced](https://github.com/iced-rs/iced).
- RAW decoding uses rawler, run in its own process.
- The catalogue uses SQLite through [rusqlite](https://github.com/rusqlite/rusqlite), and folder watching uses
  [notify](https://github.com/notify-rs/notify).
- Embedded fonts: Liberation 2.1.5. Full attributions are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

**Sample photos.** Every image in this README and in `assets/screenshots/` comes from
`scripts/make-sample-photos.py`. Every pixel is generated by the script, with no photographs, downloads, faces or
text. The images are distributed under the repository licence (MIT OR Apache-2.0), as `PROVENANCE.txt` records. See
[assets/screenshots/README.md](assets/screenshots/README.md) for how each screenshot was made.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

<!-- MARKDOWN LINKS & IMAGES -->
[release-shield]: https://img.shields.io/github/v/release/joshuadsutcliff/fotella-releases?label=release
[release-url]: https://github.com/joshuadsutcliff/fotella-releases/releases/latest
[license-shield]: https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue
[license-url]: #licence
[platforms-shield]: https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey
[install-anchor]: #install
[rust-shield]: https://img.shields.io/badge/rust-1.95%2B-orange
[build-anchor]: #build-from-source
