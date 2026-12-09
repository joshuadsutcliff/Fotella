# Getting Started

You can install a Fotella 1.1.0 release or build Fotella from source.

## Install a release

Download the file for your system from the
[latest release](https://github.com/joshuadsutcliff/fotella-releases/releases/latest).

| System | File | Signing |
|---|---|---|
| macOS, Apple silicon | `Fotella-1.1.0-macos-arm64.dmg` | Developer ID signed and notarized |
| Windows, x86-64 | `Fotella-1.1.0-windows-x86_64.msi` | Not signed |
| Linux, x86-64 | `Fotella-1.1.0-linux-x86_64.AppImage` | Not signed |

The release also has `Fotella-1.1.0-macos-arm64.app.tar.gz`, `.minisig` signature files, and the `latest.json` feed
that the in-app updater reads. Fotella 1.0.2 and earlier have no updater, so install 1.1.0 by hand once. Later versions
update from inside the app ([Updates](Updates.md)).

- **macOS:** open the `.dmg` and drag Fotella into Applications. To confirm the signature, run
  `spctl -a -vv /Applications/Fotella.app`. The output should include `accepted` and
  `source=Notarized Developer ID`.
- **Windows:** run the `.msi`. It installs for the current user under `%LOCALAPPDATA%\Programs\Fotella` and does not
  ask for administrator rights. When SmartScreen shows "Windows protected your PC", click **More info**, then
  **Run anyway**.
- **Linux:** make the AppImage executable with `chmod +x Fotella-1.1.0-linux-x86_64.AppImage`, then run it. If your
  system has no FUSE 2, run it with `--appimage-extract-and-run`.

The minimum systems are in [Status and Platforms](Status-and-Platforms.md).

## Build from source

You need Rust 1.95 or newer (`rust-version` in `Cargo.toml`). The repository pins a toolchain in `rust-toolchain.toml`,
so `rustup` installs that version on the first build.

```sh
git clone https://github.com/joshuadsutcliff/Fotella.git
cd Fotella
scripts/build-app.sh             # debug build
scripts/build-app.sh --release   # release build
```

`scripts/build-app.sh` builds the `fotella` app and the `fotella-raw-worker` RAW decoder, and places the worker beside
the app. The worker must sit beside the app for RAW files to decode. A plain `cargo build -p fotella-app` builds the
app alone, and it starts with a "RAW support unavailable" notice. See [RAW Support](RAW-Support.md).

## Run

| System | Command |
|---|---|
| macOS or Linux | `./run-fotella.sh [--release] [folder]` builds if needed, then opens the folder. |
| Windows | `powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 [folder]`. Needs Git for Windows, because it reuses `scripts/build-app.sh`. |
| Any | `target/debug/fotella <folder>` after a debug build, or `target/release/fotella <folder>` after a release build. |

With no folder, Fotella opens the library folders it already holds, or your Pictures folder, or your home folder if
there is no Pictures folder. On first launch, a Setup Wizard asks for the first settings. Other arguments are on
[Command Line](Command-Line.md).

## Try it without your own photos

```sh
python3 scripts/make-sample-photos.py /tmp/fotella-samples
target/debug/fotella /tmp/fotella-samples
```

The script writes 17 generated images in three folders, Landscapes, Patterns and Colour Studies, plus a
`PROVENANCE.txt`. Nothing is photographed or downloaded. On macOS the script uses `sips` to convert files to JPEG and
TIFF. Where `sips` is absent it keeps the PNG files. Every screenshot on this wiki comes from this library.

## Where things go

Opening a folder writes a `.fotella-root` marker in it, and editing writes `.fotella.ini` beside the photos. The index
and thumbnail cache live in your user cache folder, and settings live in your user config folder. See
[Files Fotella Writes](Files-Fotella-Writes.md).

## Run the checks

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
```

These are the checks [CONTRIBUTING.md](https://github.com/joshuadsutcliff/Fotella/blob/main/CONTRIBUTING.md) asks for
before a pull request. See [Contributing](Contributing.md).
