# FAQ

**Is there an installer or package?** Yes. Fotella v1.0.0 artifacts for macOS (`.dmg`), Windows (`.msi`), and Linux
(`.deb` and `.AppImage`) are prepared and smoke-tested at Round 5 (`ad8216e` / `87a74d7`). The macOS `.dmg` is ad-hoc
signed and unnotarised; Windows and Linux packages are unsigned. See
[FIRST-RUN-UNSIGNED.txt](https://github.com/joshuadsutcliff/Fotella/blob/main/packaging/FIRST-RUN-UNSIGNED.txt) for
first-run steps, or [Getting Started](Getting-Started.md) to build from source.

**Does it send anything over the network?** `crates/fotella-app` and `crates/fotella-ui` link no HTTP or socket clients.
E-Mail handoff (`Cmd+E` or the bottom-tray Email button) opens your local mail client (`Mail.app` on macOS, `xdg-email`
on Linux) or Explorer folder handoff on Windows. Controls that would require cloud services (Cloud drives, Sync to Web)
are drawn disabled in 1.0.0 and planned for [1.0.1](Roadmap.md). See
[SECURITY.md](https://github.com/joshuadsutcliff/Fotella/blob/main/SECURITY.md).

**Will it change my original photos?** Editing does not rewrite the original file; edits are data in a `.fotella.ini`
sidecar. The commands that move, rename, or remove an original are the ones you run on purpose (Delete, Rename, Batch
Rename, Move to New Folder, Cut/Paste, and Import with optional verified erase). See
[Files Fotella Writes](Files-Fotella-Writes.md).

**Why is a menu item greyed out?** Controls scoped to [1.0.1](Roadmap.md) (People, Places, Cloud drives, Video
playback, direct PTP/MTP import) have no backend wired in 1.0.0 yet. They are drawn disabled, and the reason shows on
hover.

**Does it work on Windows or Linux?** Yes. At Round 5 (`ad8216e`), macOS, Windows, and Linux all pass
`ACCEPTANCE: PASS` and `RELEASE-SMOKE: PASS` S01-S12. Linux switches automatically to the `tiny-skia` CPU renderer when
launched on a software Vulkan adapter (`llvmpipe`). One platform difference remains in 1.0.0: Delete to system Trash
with Undo works on macOS and Linux, while Windows refuses Delete without unlinking until Recycle Bin parity lands in
1.0.1. See [Status and Platforms](Status-and-Platforms.md).

**Can I open HEIC or iPhone Live Photos?** Not in 1.0.0. Native HEIC still decode, `.MOV` motion playback, and Live
Photo content-identifier UUID pairing are all planned for [1.0.1](Roadmap.md).

**Is there a dark theme?** Yes. Settings offers Follow system, Classic Light, Dark, Pro grey (18% neutral), and OLED
Black, and a `theme.toml` beside the settings file can override colours (`crates/fotella-ui/src/theme.rs`).

**Is this a Lightroom replacement?** No. It does not aim to be one.

**Where do I report a security problem?** Privately, as
[SECURITY.md](https://github.com/joshuadsutcliff/Fotella/blob/main/SECURITY.md) describes. Do not open a public issue.
