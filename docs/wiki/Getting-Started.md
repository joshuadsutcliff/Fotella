# Getting Started

Fotella v1.0.0 is prepared and verified at Round 5 (`ad8216e` / `87a74d7`) across macOS, Windows, and Linux. You can
install a v1.0.0 package (using the unsigned/ad-hoc first-run steps below) or build from source.

## Install (unsigned v1.0.0 packages)

- **macOS (`Fotella-1.0.0-macos-arm64.dmg`):** Ad-hoc signed (`codesign -s -`), unnotarised. Drag Fotella into
  Applications, then allow it under System Settings > Privacy & Security (or clear the quarantine attribute with
  `xattr -dr com.apple.quarantine /Applications/Fotella.app`).
- **Windows (`Fotella-1.0.0-windows-x86_64.msi`):** Unsigned per-user installer (`%LOCALAPPDATA%\Programs\Fotella`,
  statically linked MSVC C runtime, no `VCRUNTIME140.dll` needed). Click More info > Run anyway if SmartScreen warns.
- **Linux (`fotella_1.0.0_amd64.deb` / `Fotella-1.0.0-linux-x86_64.AppImage`):** Unsigned, glibc 2.35 floor. For `.deb`,
  install with `sudo apt install ./fotella_1.0.0_amd64.deb` so `apt` resolves runtime X11/EGL dependencies. For
  `.AppImage`, mark executable (`chmod +x Fotella-1.0.0-linux-x86_64.AppImage`) and run (or pass
  `--appimage-extract-and-run` where FUSE 2 is absent).

Full checksum and first-run steps are in
[FIRST-RUN-UNSIGNED.txt](https://github.com/joshuadsutcliff/Fotella/blob/main/packaging/FIRST-RUN-UNSIGNED.txt) and
[Status and Platforms](Status-and-Platforms.md).

## Build from source

You need a Rust toolchain at version 1.95 or newer (`rust-version` in `Cargo.toml`); `rust-toolchain.toml` selects the
pinned toolchain channel. If your toolchain is older, `rustup update` fixes it.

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
| Windows | `powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 [folder]`. Needs Git for Windows, because it reuses `scripts/build-app.sh`. |
| Any | `target/debug/fotella <folder>` after a build. |

With no folder, Fotella opens the library folders it already holds, or your Pictures folder, or your home folder if
there is no Pictures folder. On first launch, the Setup Wizard guides initial configuration. To quit, close the window
(Cmd+Q on macOS, Alt+F4 on Windows) or press Ctrl+C in the terminal.

## Try it without your own photos

```sh
python3 scripts/make-sample-photos.py /tmp/fotella-samples
target/debug/fotella /tmp/fotella-samples
```

The generated library has three folders, Landscapes, Patterns and Colour Studies, with 17 images. Every pixel is
computed procedurally; nothing is photographed or downloaded. On macOS the script uses `/usr/bin/sips` to convert
some files to JPEG and TIFF; where `sips` is absent it keeps the PNGs.

## Where things go

The index and thumbnail cache live in your user cache directory; settings live in your user config directory (see
[Files Fotella Writes](Files-Fotella-Writes.md)). Opening a folder writes a `.fotella-root` marker in it, and editing
writes `.fotella.ini` beside the photos.

## Run the checks

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
```

These are the checks [CONTRIBUTING.md](https://github.com/joshuadsutcliff/Fotella/blob/main/CONTRIBUTING.md) asks
for before a pull request. At Round 5 (`ad8216e`), all three platforms pass workspace checks, `ACCEPTANCE: PASS`, and
`RELEASE-SMOKE: PASS` S01-S12 (see [Status and Platforms](Status-and-Platforms.md)).
