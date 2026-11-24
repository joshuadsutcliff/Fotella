# Status and Platforms

## Release status

The current release is Fotella 1.1.0. It adds in-app updates ([Updates](Updates.md)) and a macOS build that is signed
with an Apple Developer ID and notarized by Apple. Download it from the
[latest release](https://github.com/joshuadsutcliff/fotella-releases/releases/latest). Install steps are in
[Getting Started](Getting-Started.md).

| System | File | Signing |
|---|---|---|
| macOS, Apple silicon | `Fotella-1.1.0-macos-arm64.dmg` and `Fotella-1.1.0-macos-arm64.app.tar.gz` | Developer ID signed and notarized |
| Windows, x86-64 | `Fotella-1.1.0-windows-x86_64.msi` | Not signed, SmartScreen warns |
| Linux, x86-64 | `Fotella-1.1.0-linux-x86_64.AppImage` | Not signed |

The macOS build has the most testing. The 1.1.0 Windows and Linux builds were not hand-tested on hardware, and the
release smoke test was not run on the 1.1.0 MSI or AppImage. See [Known Limits](Known-Limits.md).

## Requirements

| System | Requirement |
|---|---|
| macOS | macOS 11.0 or later on Apple silicon (arm64). There is no Intel build. |
| Windows | Windows on x86-64. HEIC needs the Microsoft Store "HEIF Image Extensions" and "HEVC Video Extensions". |
| Linux | x86-64 with glibc 2.35 or newer (Ubuntu 22.04 or later). This is the glibc floor. |
| Source build | Rust 1.95 or newer and Bash. Python 3 for the sample library. |

## What differs by system

- **Delete from Disk:** on macOS and Linux, Delete moves photos to the system Trash and records the move in a journal,
  so Edit > Undo Delete puts them back, even after a restart. On Windows, Delete keeps an Undo Delete copy and sends a
  copy to the Recycle Bin.
- **HEIC and HEIF stills:** decode on macOS through the system `sips` tool and on Windows through the Windows Imaging
  Component with the two Microsoft Store extensions. HEIC does not decode on Linux in 1.1.0.
- **Printing:** uses CUPS on macOS and Linux and GDI on Windows. It was verified with PDF output and virtual print
  queues, not with physical printers. See [Print and Collage](Print-and-Collage.md).
- **E-Mail:** hands photos to `Mail.app` on macOS and `xdg-email` on Linux. On Windows it opens an Explorer folder with
  the files.
- **Set as Desktop:** works on macOS and on Linux GNOME.
- **Renderer:** on Windows and Linux, Fotella checks the graphics adapter at startup. When the only adapter is a
  software one, such as Mesa `llvmpipe`, it switches to the `tiny-skia` CPU renderer, so no GPU driver is needed to
  start.
- **Display colour:** preview runs on the CPU, and display output uses an sRGB fallback on every system rather than
  your monitor's profile.

The release notes for each version are on the
[releases page](https://github.com/joshuadsutcliff/fotella-releases/releases).
