# Status and Platforms

## Release status

Fotella is unreleased, and there is nothing to download. There is no GitHub Release, no installer and no package. The
workspace version is 1.0.0 because the 1.0 feature set is on `main`; what remains before a download exists is
packaging and the release checks. A first macOS disk image has been built on the development machine for those
checks; it is ad-hoc signed and not notarised, has not passed them, and is not published. The Windows and Linux packages are not built yet.
Nothing on this wiki links to a download because none exists.

The 1.0 packaging plan (an ad-hoc signed macOS disk image, a Windows MSI, a Linux AppImage and `.deb`) is recorded
in the [release ledger](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/releases/1.0-release-ledger.md),
whose macOS disk-image row is filled, though its smoke attestation does not all pass; the Windows and Linux rows are placeholders. It also records the signing posture: no Apple Developer ID, no notarisation,
no Authenticode certificate, no GPG signatures.

## Platforms

The three platforms are not at parity. The screenshots on this wiki are macOS captures of 2026-11-07; the Windows and
Linux sets are not captured yet.

![macOS capture: the library in the Dark theme](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/theme-dark.png?raw=true)

| Platform | Position | Evidence |
|---|---|---|
| macOS | The daily development path. The window is seen here. | [macOS hardware tests](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/reviews/2026-10-31-macos-hardware-tests.md) |
| Linux | The workspace test suite (789 passed) and clippy passed on a headless Ubuntu 24.04 VM at commit 129c276 plus that round's fixes (2026-11-01 leg). No window has been opened on Linux; the GUI is unverified. | [Linux leg](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/reviews/2026-11-01-lan-linux-leg.md) |
| Windows | The workspace test suite (775 passed) passed on a Windows Server 2022 VM (2026-11-01 leg). Clippy failed there with 18 `result_large_err` errors in `fotella-thumb`. On 2026-11-02 a window opened in a remote desktop session on a software display adapter and closed cleanly; what it drew was not inspected, so the GUI is otherwise unverified. | [Windows leg](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/reviews/2026-11-01-lan-windows-leg.md) |

Hosted CI is defined in `.github/workflows/ci.yml`, runs only when triggered by hand, and has no green hosted run on
record. The LAN legs above are the verification of record
([decision](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/decisions/2026-11-01-lan-verification-of-record.md)).

Platform-specific behaviour at this head:

- Delete moves a photo to the system Trash, with Undo, on macOS only. Elsewhere the command refuses with the reason
  and never unlinks the file (`crates/fotella-ui/src/gallery/desk.rs:90`).
- Printing to a system printer uses CUPS on macOS and Linux and GDI on Windows. Neither path is verified against a
  real printer.
- Display probing for colour management has macOS-only paths; Windows and Linux are the first 1.0.1 item
  (`docs/TODO.md:14`).
