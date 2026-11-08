# Getting Started

Fotella is unreleased and there is nothing to download, so the first step is to build it from source. You need a Rust toolchain at version 1.95 or newer
(`rust-version` in `Cargo.toml`); `rust-toolchain.toml` selects the stable channel. If your toolchain is older,
`rustup update stable` fixes it.

## Build

```sh
git clone https://github.com/joshuadsutcliff/Fotella.git
cd Fotella
scripts/build-app.sh             # debug build
scripts/build-app.sh --release   # optimised build; the first build is slower
```

`scripts/build-app.sh` runs two cargo builds, `-p fotella-app` and `-p fotella-image --features rawler --bin
fotella-raw-worker`, and fails unless both `fotella` and `fotella-raw-worker` exist in the target directory. The
worker must sit beside the application for RAW files to decode. A plain `cargo build -p fotella-app` builds the
application alone and prints a "RAW support unavailable" warning at startup. The script honours `CARGO_TARGET_DIR`.

## Run

| Platform | Command |
|---|---|
| macOS or Linux | `./run-fotella.sh [--release] [folder]` builds if needed, then opens the folder in the foreground. |
| Windows | `powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 [folder]`. Needs Git for Windows, because it reuses `scripts/build-app.sh`. A window opened once in a remote desktop session on 2026-11-02; the Windows GUI is otherwise unverified. |
| Any | `target/debug/fotella <folder>` after a build. |

With no folder, Fotella opens the library folders it already holds, or your Pictures folder, or your home folder if
there is no Pictures folder. To quit, close the window (Cmd+Q on macOS, Alt+F4 on Windows) or press Ctrl+C in the
terminal.

## Try it without your own photos

```sh
python3 scripts/make-sample-photos.py /tmp/fotella-samples
target/debug/fotella /tmp/fotella-samples
```

The generated library has three folders, Landscapes, Patterns and Colour Studies, with 17 images. Every pixel is
computed procedurally; nothing is photographed or downloaded. On macOS the script uses `/usr/bin/sips` to convert
some files to JPEG and TIFF; where `sips` is absent it keeps the PNGs.

## Where things go

The index and thumbnail cache live in your user cache directory; settings live in your user config directory (see [Files Fotella Writes](Files-Fotella-Writes.md)). Opening a folder writes a `.fotella-root`
marker in it, and editing writes `.fotella.ini` beside the photos.

## Run the checks

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
```

These are the checks [CONTRIBUTING.md](https://github.com/joshuadsutcliff/Fotella/blob/main/CONTRIBUTING.md) asks
for before a pull request. On Windows, the clippy step currently fails (see [Status and Platforms](Status-and-Platforms.md)).
