# Roadmap

This page lists work that is still planned after Fotella 1.1.0. The source list is the "Still planned" section of the
[feature ledger](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md). Dates are not promised.

## Not available in 1.1.0

The People, Places, Cloud drives and video playback views are not available. The People and Places entries are drawn
disabled, the Movie command is disabled, and there is no cloud drive view. Library code for faces, places, cloud
drives and video exists in the source tree, but no screen in the app reaches it. See [Known Limits](Known-Limits.md).

## Still planned

- Wire the People, Places, Cloud drives and video playback views into the app.
- Ship `fotella-agent`, the standalone MCP server, in the installers, and reach its proposal review queue from the app.
- Read the Linux monitor profile through the colord service or X11 `_ICC_PROFILE`, and use monitor profiles for
  display output instead of the sRGB fallback.
- Size the RAW memory reservation by the photo's pixel count. The function exists in the source but no caller uses it
  yet ([RAW Support](RAW-Support.md)).
- Turn on the GPU preview kernels.
- Windows Authenticode signing, a Linux Flatpak, and packaging for Ubuntu 22.04.

The macOS Developer ID signing and notarization that this list used to carry shipped in 1.1.0.

## Governance notes

- Face recognition work needs a signed face-corpus consent and rights record before any face dataset is bundled
  ([1.0-release-ledger.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/releases/1.0-release-ledger.md)).
- Trademark clearance for the name Fotella is recorded as `not cleared`, owner-accepted 2026-11-08.
