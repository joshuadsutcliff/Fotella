# fotella

A native, offline-first desktop photo manager written in Rust. It indexes your folders where they already are,
never moves or copies the originals except when you delete one (on macOS, Delete moves the photo to the system
Trash and Undo moves it back), keeps every edit non-destructive in per-folder sidecar files, and shows the library
in a thumbnail grid.

Status: pre-1.0 and in active development. The crate version is 0.1.0; it has not been released, and no installable build exists yet. macOS is the daily
path. Linux: the test suite and clippy pass on a headless VM; the GUI is unverified. Windows: the workspace
suite passes on the homelab host; the GUI is unverified. Details: [docs/features.md](docs/features.md#platforms).

## Screenshots

![The library: folder list and folder-grouped thumbnail grid](assets/screenshots/library.png)

The library: folder list and folder-grouped thumbnail grid, on synthetic sample images. The per-folder buttons (Play,
Collage, Movie, Star, Save, Share, Sync to Web) and the empty Albums, People and Places entries are placeholders:
they are drawn disabled and do nothing yet. Edits save themselves to the sidecar, so there is nothing to save by
hand.

![The edit screen with the black and white effect applied](assets/screenshots/edit.png)

The edit screen, black and white effect applied.

![The edit screen with sepia applied to another sample](assets/screenshots/edit-sepia.png)

The edit screen, sepia applied to another sample.

![The File menu](assets/screenshots/file-menu.png)

The File menu, with Export Album and Keep Metadata on Export.

Screenshots are from the running debug build on macOS, rendered by the app on procedurally generated sample
images; provenance and the commands are in [assets/screenshots/README.md](assets/screenshots/README.md).

## What works today

The full list, with the source file, test and document that support each claim, is in
[docs/features.md](docs/features.md).

- **Library.** `fotella <folder>` scans a folder tree in place, writes a SQLite index, and opens a library
  window: a menu bar, a toolbar, a folder list beside a folder-grouped thumbnail grid, a search field that narrows the grid and a
  status bar. The index is a rebuildable cache; the sidecars hold the source of truth.
- **Thumbnails.** Generated on worker threads, never on the UI thread, and stored in a packed on-disk cache
  keyed by path, modification time and thumbnail size, so a rescan of unchanged files regenerates nothing.
- **Decode.** JPEG, PNG and TIFF. Embedded ICC profiles are honoured; an untagged file is treated as sRGB.
- **RAW.** Camera RAW files decode in a separate `fotella-raw-worker` process with a timeout and a memory
  ceiling, so a bad file cannot take the application down. The develop step (levels, white balance, camera
  matrix, demosaic, orientation) works in floating-point linear light. Thumbnails and edits use it. Finishing
  RAW decode with full colour management is still an open item for 1.0.
- **Editing.** Double-click a photo to open the edit screen. Edits are stored as data, not baked into pixels:
  crop, straighten, rotate, manual red eye, retouch patches, auto contrast, auto colour, exposure, fill light,
  highlights, shadows, colour temperature, a neutral colour picker, and effects including black and white,
  sepia, tint, filtered and focal black and white, graduated tint, soft focus, glow and film grain. Undo and
  redo survive a restart. The photo keeps its size on screen while a slider is held.
- **Export.** Writes a new JPEG or PNG from the edited photo, with the output profile embedded so it always
  describes the pixels written. A File menu toggle, Keep Metadata on Export, is on by default, and a per-photo
  Mark to Strip Metadata command overrides it; kept metadata carries EXIF, XMP and IPTC together. There is no
  export dialog. Export Album writes every photo in one pass and reports each file.
- **Settings.** Decode thread count and the thumbnail cache's memory budget apply without a restart.

## What it does not do yet

- No dark or OLED theme.
- No albums, stars, keywords or quick tags.
- No video playback. The video crate defines the frame format and frame capture only; there is no decoder.
- No face recognition, maps or places, cloud drives, collages or printing.
- No device import.
- Edit, preview and thumbnail operations run on the CPU. The application opens a GPU device only for a display
  lookup table, which is armed on a colour-managed display. User-selectable CPU or GPU execution is planned.
- The optional AI layer is off by default and runs no model. Its accounting and provenance types, and a
  read-only MCP server with a human-confirmed proposal queue, exist as libraries and are not wired into the
  application.
- Many interface controls have no engine behind them yet. They are drawn disabled, with the reason on hover.

## Building and running

Requires a stable Rust toolchain, 1.95 or later (`rust-toolchain.toml` selects stable).

### Quick start for testers

- The scripts build and run from source. The window has been seen on macOS only; on Linux and Windows the test
  suite runs, but no window has been confirmed (see [docs/features.md](docs/features.md#platforms)).
- macOS or Linux: run `./run-fotella.sh [folder]` (give the path to the script; it works from any directory).
- Windows: run `powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 [folder]`. It needs Git for
  Windows, because it reuses `scripts/build-app.sh`.
- With no folder it opens your Pictures folder.
- Add `--release` (`-Release` on Windows) for an optimised build; the first build is slower.
- The script checks for Rust 1.95 and tells you how to update (`rustup update stable`) if it is older.
- To quit, close the window (Cmd+Q on macOS, Alt+F4 on Windows) or press Ctrl+C in the terminal.
- The index and thumbnails stay in the cache directory; edits write sidecars beside your photos.

```sh
scripts/build-app.sh            # debug build
scripts/build-app.sh --release  # release build
```

This builds the `fotella` executable and the `fotella-raw-worker` beside it, and fails unless both exist. A
plain `cargo build -p fotella-app` builds the application alone, without RAW support, and says so at startup.

```sh
target/debug/fotella <folder>
```

The index, the thumbnail cache and the settings live in your user cache directory, never inside the photo
folder. Edits are the exception: they are written to a sidecar file in the photo's folder. `fotella --help`
lists the other options.

## Workspace layout

| Crate | Purpose |
|---|---|
| `fotella-app` | The `fotella` executable: wires the crates below into the application. |
| `fotella-ui` | The library window, thumbnail grid and edit screen (iced). |
| `fotella-core` | Shared policy with no UI dependency: memory governor, performance settings, compute backend choice. |
| `fotella-catalog` | In-place folder scanner, the SQLite index, and a lossless INI sidecar reader and writer. |
| `fotella-image` | Decode, ICC colour management, the float pipeline, and the isolated RAW worker. |
| `fotella-thumb` | Off-thread thumbnail generation and the packed thumbnail cache. |
| `fotella-edit` | The non-destructive edit model: operations, undo journal, sidecar storage, rendering. |
| `fotella-export` | JPEG and PNG export with a metadata policy and an embedded output profile. |
| `fotella-gpu` | Preview kernels and a display lookup table on wgpu. The application uses only the display lookup table, on a colour-managed display; previews run on the CPU. |
| `fotella-video` | Video frame format and the frame-capture seam into still editing. |
| `fotella-legacy` | A read-only reader for a legacy photo catalogue database format. |
| `fotella-ai-core` | Provider-neutral building blocks for the optional AI layer. |
| `fotella-agent` | Read-only MCP access to a catalog, with a review-only proposal queue. |
| `fotella-faces`, `fotella-geo`, `fotella-fen`, `fotella-cloud`, `fotella-ai-local`, `fotella-ai-cloud` | Placeholders. Not implemented yet. |

## Documentation

- `docs/`: the ratified design and build plan, interface and feature specs, reviews, build reports, and the
  to-do list (`docs/TODO.md`).
- `book/`: technical documentation as an mdBook (`mdbook serve book`).

## Licence

The workspace is licensed MIT OR Apache-2.0, as declared in `Cargo.toml`. The licence texts are in LICENSE-MIT
and LICENSE-APACHE. Third-party notices are in THIRD-PARTY-NOTICES.md, and the licence gates are described in
`docs/licence-gates.md`.

The RAW decoder engine, rawler, is LGPL-2.1. It is linked only into the separate `fotella-raw-worker`
executable, behind the off-by-default `rawler` feature of `fotella-image`; the `fotella` executable does not
link it.

## Contributing

See CONTRIBUTING.md.

## Security

See SECURITY.md.
