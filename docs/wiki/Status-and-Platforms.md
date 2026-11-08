# Status and Platforms

## Release status

Fotella is unreleased, and there is nothing to download. There is no GitHub Release, no installer and no package. The
workspace version is 1.0.0 as a label only. The 1.0 release criteria in `docs/reviews/2026-11-07-fotella-1.0-remediation-plan.md` are not met at this head, and there is nothing to download. A first macOS disk image has been built on the development machine for those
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
| Linux | The workspace test suite and clippy passed on a headless Ubuntu 24.04 VM at commit 129c276 plus that round's fixes (2026-11-01 leg). No window has been opened on Linux; the GUI is unverified. | [Linux leg](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/reviews/2026-11-01-lan-linux-leg.md) |
| Windows | The workspace test suite passed on a Windows Server 2022 VM (2026-11-01 leg record). On that leg, clippy failed with 18 `result_large_err` errors in `fotella-thumb`, per the leg record. On 2026-11-02 a window opened in a remote desktop session on a software display adapter and closed cleanly; what it drew was not inspected, so the GUI is otherwise unverified. | [Windows leg](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/reviews/2026-11-01-lan-windows-leg.md) |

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

### Linux runtime libraries (2026-11-08)

The app links system libraries only and loads its X11 client libraries at runtime by dlopen, so a bare system needs
them installed: libxcursor1 (libXcursor.so.1), libxfixes3, libxi6, libxkbcommon-x11-0 and libxcb-xkb1, plus the ones a
desktop normally has (libx11-6, libx11-xcb1, libxrandr2, libxkbcommon0, libxcb1, libwayland-client0). A hardware Vulkan
GPU driver is no longer required to launch: on a software Vulkan adapter (Mesa llvmpipe) the app switches to its tiny-skia
CPU renderer (see below). On Debian or Ubuntu:

```
sudo apt install libxcursor1 libxi6 libxkbcommon-x11-0
```

Finding (2026-11-08, host `plex`, Ubuntu 24.04): without libxcursor1 the app panicked at launch with
`libXcursor.so.1: cannot open shared object file`. With the libraries above supplied, it got past window creation.
Installing the `.deb` with `apt install ./fotella_*.deb` pulls them in through apt dependency resolution. The AppImage does not, so
install them by hand. On the software Vulkan driver (llvmpipe, Mesa 25.2.8) the app then stopped at a shader validation
error (earlier finding, superseded 2026-11-08, see below). A hardware GPU has not been tested yet.

Superseded 2026-11-08: the earlier ruling below said "Linux requires a hardware Vulkan GPU driver" and that the app
exits 101 on the software renderer. That crash is fixed. At startup (`crates/fotella-app/src/renderer_probe.rs`, called
from `crates/fotella-app/src/main.rs:253` before any thread starts) the app asks wgpu for the adapter and, if it is a
software rasterizer, sets `ICED_BACKEND=tiny-skia`, so it launches on its CPU renderer. On `plex` the probe logged
`renderer probe: TinySkia("llvmpipe (LLVM 20.1.2, 128 bits)")`, both smoke outputs had zero panics, and smoke checks
S05, S06, S07b, S08, S09, S10 and S11 now run and PASS. The Linux gate is still FAIL, for two reasons that are not the
renderer: S04 (the `.deb` leg only) needs system libraries installed on the host (libxcursor1 libxi6 libxkbcommon-x11-0
libwayland-egl1 libegl1, needs root), and S07a is a real product gap in the edit-script verbs from P7-I7b. Results:
linux-deb FAIL S04 and S07a, all others PASS; linux-appimage FAIL S07a only. These passes use a private library prefix
(`LD_LIBRARY_PATH`), not a stock host, and the tiny-skia frames were not pixel-checked. The fix removes a crash; it does
not make Linux pass the gate.

Earlier finding (superseded 2026-11-08): Linux requires a hardware Vulkan GPU driver. The Mesa llvmpipe (lavapipe) software renderer is not supported: on it the
app exits with code 101 on a wgpu 27.0.1 shader validation error in `iced_wgpu.quad.solid.shader`
(`unpack2x16float`), seen with `llvmpipe (LLVM 20.1.2)` and mesa-vulkan-drivers 25.2.8-0ubuntu0.24.04.4. This is a
ruling on the llvmpipe panic only (it does not block 1.0), not a Linux pass. After 1.0 the already-compiled tiny-skia
renderer is to be selected automatically on a software adapter instead of panicking (done, see above).

Setting `ICED_BACKEND=tiny-skia` avoided the panic in a 25 s test under Xvfb (earlier test; the probe now does this
automatically on a software adapter, and window frames are still not pixel-checked).

glibc floor: 2.35. The only GLIBC 2.36 or later references in the binary are weak (`pidfd_spawnp`, `pidfd_getpid` at
GLIBC_2.39), and the `.deb` declares `libc6 (>= 2.35)`. This comes from symbol analysis, not from a launch on a
glibc 2.35 host.
