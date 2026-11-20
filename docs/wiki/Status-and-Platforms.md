# Status and Platforms

## Release status

Fotella v1.0.0 is prepared and verified at Round 5 (`ad8216e` / `87a74d7`) across macOS, Windows, and Linux. All four
artifacts (`Fotella-1.0.0-macos-arm64.dmg`, `Fotella-1.0.0-windows-x86_64.msi`, `fotella_1.0.0_amd64.deb`, and
`Fotella-1.0.0-linux-x86_64.AppImage`) pass `ACCEPTANCE: PASS` and `RELEASE-SMOKE: PASS` (`S01-S12`) on their test hosts.
See the [release ledger](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/releases/1.0-release-ledger.md) for
artifact hashes, caveats, and the post-freeze P7-I8 ledger step.

First-run posture for v1.0.0: macOS carries an ad-hoc signature (`codesign -s -`, unnotarised), Windows is unsigned
(`NotSigned`), and Linux `.deb` / `.AppImage` carry no embedded GPG signature. See
[FIRST-RUN-UNSIGNED.txt](https://github.com/joshuadsutcliff/Fotella/blob/main/packaging/FIRST-RUN-UNSIGNED.txt) for
first-run steps on each OS. Publisher signing, notarisation, Authenticode, and Flatpak are planned for
[1.0.1](Roadmap.md).

## Platforms

The screenshots on this wiki are macOS captures of 2026-11-07; Windows and Linux screenshot captures are planned in
[Screenshot Plan](Screenshot-Plan.md).

![macOS capture: the library in the Dark theme](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/theme-dark.png?raw=true)

| Platform | v1.0.0 status (`ad8216e` / `87a74d7`) | Evidence |
|---|---|---|
| macOS (`aarch64-apple-darwin`) | `Fotella-1.0.0-macos-arm64.dmg` (ad-hoc signed, unnotarised). `ACCEPTANCE: PASS` (`display-e2e`, `thumb-bench`, `raw-corpus` skipped) and `RELEASE-SMOKE: PASS` S01-S12 on `sigmamini`. | [Release ledger](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/releases/1.0-release-ledger.md), [macOS hardware tests](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/reviews/2026-10-31-macos-hardware-tests.md) |
| Linux (`x86_64-unknown-linux-gnu`) | `fotella_1.0.0_amd64.deb` and `Fotella-1.0.0-linux-x86_64.AppImage`. `ACCEPTANCE: PASS` and `RELEASE-SMOKE: PASS` S01-S12 on `plex` (Ubuntu 24.04). Automatic `tiny-skia` CPU fallback on software Vulkan adapters. | [Release ledger](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/releases/1.0-release-ledger.md), [Linux leg](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/reviews/2026-11-01-lan-linux-leg.md) |
| Windows (`x86_64-pc-windows-msvc`) | `Fotella-1.0.0-windows-x86_64.msi` (per-user, statically linked MSVC C runtime with no `VCRUNTIME140.dll`, unsigned `NotSigned`). `ACCEPTANCE: PASS` (including clippy) and `RELEASE-SMOKE: PASS` S01-S12 on `sigmagamehostvm`. | [Release ledger](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/releases/1.0-release-ledger.md), [Windows leg](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/reviews/2026-11-01-lan-windows-leg.md) |

Hosted CI is defined in `.github/workflows/ci.yml` and runs when triggered manually. The LAN runs and Round 5 evidence
are the verification of record
([decision](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/decisions/2026-11-01-lan-verification-of-record.md)).

Platform-specific behaviour in v1.0.0:

- **Delete to Trash:** Moves photos to the system Trash with durable journaled Undo Delete on **macOS and Linux** (home
  Trash). Windows refuses Delete without unlinking in 1.0.0 (Recycle Bin parity is planned for 1.0.1).
- **Printing:** Uses CUPS on macOS and Linux and GDI on Windows. Both paths are verified against hold/virtual queues
  and PDF output, not physical printer hardware.
- **E-Mail handoff:** Delegates to `Mail.app` on macOS, `xdg-email` on Linux, and Explorer folder handoff on Windows.
- **Set as Desktop wallpaper:** Supported on macOS and Linux GNOME.
- **Screenshot capture:** Global/menu capture (`Cmd+Option+Shift+S`, `Tools > Take Screenshot`) on macOS.
- **Display colour management:** The compositor observation LUT (`COMPOSITOR_OBSERVATIONS`) is unarmed in 1.0.0, so
  display output uses the sRGB fallback on every OS. Per-monitor ICC probing and LUT arming are planned for 1.0.1.

### Linux runtime libraries and renderer fallback

The Linux binaries link system libraries only and load X11 client libraries at runtime (`libxcursor1`, `libxfixed3`/`libxfixes3`,
`libxi6`, `libxkbcommon-x11-0`, `libxcb-xkb1`, `libwayland-egl1`, `libegl1`). Installing the `.deb` via:

```sh
sudo apt install ./fotella_1.0.0_amd64.deb
```

resolves runtime dependencies automatically. For the `.AppImage`, install those packages on hosts that lack them:

```sh
sudo apt install libxcursor1 libxi6 libxkbcommon-x11-0 libwayland-egl1 libegl1
```

At startup, `crates/fotella-app/src/renderer_probe.rs` inspects the `wgpu` adapter and switches to the `tiny-skia` CPU
renderer whenever a software adapter (such as Mesa `llvmpipe`) is detected, so no dedicated GPU driver is required to
launch. On `plex` (Ubuntu 24.04), both `.deb` and `.AppImage` pass `RELEASE-SMOKE: PASS` S01-S12 (`AppImage` ran with
a private X-lib `LD_LIBRARY_PATH` prefix; `.deb` passed on the stock host after runtime packages were installed and inside
an `ubuntu:24.04` container via `apt-get install`).

glibc floor: `2.35`. The only `GLIBC_2.36+` references in the binary are weak `pidfd` symbols (`pidfd_spawnp`,
`pidfd_getpid` at `GLIBC_2.39`), and the `.deb` declares `libc6 (>= 2.35)`. On Ubuntu 22.04 (glibc 2.35), launching prints
a harmless `weak version 'GLIBC_2.39' not found` stderr line while running normally; floor-distro packaging is planned
for 1.0.1.
