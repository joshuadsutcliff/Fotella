# Roadmap

The authoritative lists are [docs/TODO.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/TODO.md) and
the [release records](https://github.com/joshuadsutcliff/Fotella/tree/main/docs/releases). This page summarises the
state as of `2026-11-20` (`87a74d7` / `ad8216e`). Dates are not promised.

## 1.0.1 (verified release state)

Fotella v1.0.1 ships the 6 Windows freeze/CPU/RAM fixes (`Gallery::refilter` folder-cached sidecar conflict checking, instant pre-window cached startup projection, single-instance `"FOCUS"` handoff and stuck-owner recovery, persistent decode worker pool reuse and 100 ms idle polling, batched post-scan SQLite transactions and async folder pickers) plus the 9 safe v1.0.1 features (`fotella-video` with `symphonia` audio and iOS Live Photo motion, native HEIC/HEIF container parsing and still decode, `fotella-faces` YuNet/AuraFace-v1 with SHA-256-pinned opt-in model cache, `fotella-geo` Places clustering and gazetteer, `fotella-cloud` drive discovery and placeholder hydration protection, direct USB PTP/MTP camera and phone discovery, Linux `colord` per-monitor ICC + pixel-scaled RAW reservations + `fotella-gpu` preview kernels, `fotella-agent` + `fotella-ai-core` local MCP server and proposal review queue, and Windows Recycle Bin Undo Delete + WiX `AllowSameVersionUpgrades="yes"`). Keep `fotella-fen`, `fotella-ai-cloud`, and `fotella-ai-local` reserved for a future release.

## 1.0.0 (verified release state)

Fotella v1.0.0 is prepared and verified at Round 5 (`ad8216e` / `87a74d7`) across macOS (`.dmg`), Windows (`.msi` with
static MSVC CRT), and Linux (`.deb` and `.AppImage` with `tiny-skia` software-adapter fallback). Core library
management, folder watcher, Tree/Flat rail, Date Filter slider, 5 caption modes, inline/batch rename, Delete to Trash
with Undo (macOS and Linux), Picasa `.picasa.ini` seeding and `Import Picasa Library...`, Guided Import with
content-hash duplicate detection, non-destructive editing with 36 effects, Batch Edit, Export dialog, Web Gallery,
Poster, E-Mail handoff, Print/Collage, isolated linear-light RAW worker, and Setup Wizard/themes are shipped.

See [Status and Platforms](Status-and-Platforms.md) and the
[feature ledger](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md) for known limitations in
v1.0.0.

## Planned for 1.0.1

All unbuilt capabilities and platform parity polish are unified under **Planned for 1.0.1**:

1. **Video playback:** Full video decoder, playback, audio, trim, transcoding, and frame extraction in `fotella-video`, plus paired QuickTime `.MOV` motion playback and frame-stream presentation for iOS Live Photos.
2. **Face recognition and People:** Local face detection (YuNet) and embedding/clustering (AuraFace-v1) feeding the People collection (`fotella-faces`), gated on the signed face-corpus consent and rights record.
3. **Maps and Places:** GPS EXIF coordinate indexing and interactive map and place browsing (`fotella-geo`).
4. **Cloud drives:** Cloud-drive folder and sync integration (`fotella-cloud`).
5. **Direct camera and phone connections (PTP and MTP):** Direct USB import from cameras, iPhones, and Android phones alongside mounted DCIM volumes.
6. **Colour-managed display output and RAW pipeline upgrades:** Arming `COMPOSITOR_OBSERVATIONS` and per-monitor ICC display probing on macOS, Windows, and Linux; full colour-managed RAW decode; pixel-scaled RAW memory reservations; and GPU preview kernel activation (`fotella-gpu`).
7. **HEIC support and iOS Live Photo pairing:** Native HEIC/HEIF still decode (once the LGPL `libheif` licence gate in [licence-gates.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/licence-gates.md) is settled) and content-identifier UUID pairing with `.MOV` clips.
8. **MCP server and local API layer for agentic interface support:** Wiring `fotella-agent` and `fotella-ai-core` into `fotella-app` and `fotella-ui` to expose a local MCP server and structured local API (with a user-reviewed proposal queue) so AI agents can search, inspect, tag, organize, and non-destructively edit the photo library.
9. **Code signing, packaging, and platform parity polish:** Apple Developer ID signing and notarisation, Windows Authenticode signing, Linux Flatpak and floor-distro (Ubuntu 22.04) packaging, Windows Recycle Bin (`Delete to Trash`) parity, and Windows MSI `AllowSameVersionUpgrades`.

## Governance notes

- Face recognition work in 1.0.1 requires a signed face-corpus consent and rights record before any face dataset is bundled
  ([1.0-release-ledger.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/releases/1.0-release-ledger.md)).
- Trademark clearance for the name Fotella is recorded as `not cleared`, owner-accepted 2026-11-08.
