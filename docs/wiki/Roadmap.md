# Roadmap

The authoritative lists are [docs/TODO.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/TODO.md) and
the [release records](https://github.com/joshuadsutcliff/Fotella/tree/main/docs/releases). This page summarises the
state as of `2026-11-20` (`87a74d7` / `ad8216e`). Dates are not promised.

## 1.0.1 (verified release state)

Fotella v1.0.1 ships 6 Windows freeze/CPU/RAM fixes (folder-cached sidecar conflict checking, instant cached startup projection, single-instance `FOCUS` handoff and stuck-owner recovery, persistent decode worker reuse, batched post-scan SQLite transactions, async folder pickers), native HEIC/HEIF decode, per-monitor ICC (Windows and macOS through OS APIs; Linux from ICC profile directories or `FOTELLA_LINUX_ICC_PROFILE`), discovery of OS-mounted PTP/MTP devices, cloud placeholder protection in thumbnailing, Windows Recycle Bin staging, and MSI `AllowSameVersionUpgrades="yes"`. The video, faces, places and cloud crates, and the MCP agent (`fotella-agent`, standalone, not in the installers), are library code that the app UI does not yet reach. See `README.md` "What shipped in 1.0.1" for the full list. `fotella-fen`, `fotella-ai-cloud`, and `fotella-ai-local` stay reserved.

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

## Still planned

- Wire the People, Places, Cloud drives and video playback views into the app.
- Ship `fotella-agent` (standalone MCP server) in the installers and reach the proposal review queue from the UI.
- Linux ICC through the colord service or X11 `_ICC_PROFILE`; arm `COMPOSITOR_OBSERVATIONS`.
- Use pixel-scaled RAW reservations; activate GPU preview kernels.
- Apple Developer ID signing and notarisation, Windows Authenticode signing, Linux Flatpak and Ubuntu 22.04 packaging.

## Governance notes

- Face recognition work in 1.0.1 requires a signed face-corpus consent and rights record before any face dataset is bundled
  ([1.0-release-ledger.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/releases/1.0-release-ledger.md)).
- Trademark clearance for the name Fotella is recorded as `not cleared`, owner-accepted 2026-11-08.
