# FAQ

**Where do I download it?** From the
[latest release](https://github.com/joshuadsutcliff/fotella-releases/releases/latest). Fotella 1.1.0 ships a macOS
arm64 `.dmg` and `.app.tar.gz`, a Windows x86-64 `.msi`, and a Linux x86-64 `.AppImage`. See
[Getting Started](Getting-Started.md).

**Is it signed?** The macOS build is signed with an Apple Developer ID and notarized by Apple. `spctl -a -vv` on the
installed app reports `source=Notarized Developer ID`. The Windows `.msi` and the Linux `.AppImage` are not signed, so
SmartScreen warns on first run on Windows. The update feed is signed on every system. See [Updates](Updates.md).

**Does it send anything over the network?** Only the update check. Fotella fetches the signed `latest.json` feed from
the project's GitHub releases once a day at launch, and when you choose Help > Check for Updates. Clear "Check for
updates on launch" in Settings to switch the launch check off. Online album and upload commands are drawn disabled with
the reason "fotella has no web services". E-Mail hands photos to your local mail client. See [Updates](Updates.md).

**Will it change my original photos?** Editing does not rewrite the original file. Edits are data in a `.fotella.ini`
sidecar. The commands that move, rename or remove an original are the ones you run on purpose: Delete from Disk,
Rename, Batch Rename, Move to New Folder, Cut and Paste, and Import with its optional erase after a verified copy. See
[Files Fotella Writes](Files-Fotella-Writes.md).

**Why is a menu item greyed out?** Fotella draws a command disabled when it has no backend in this build, and the reason
shows on hover. Examples are People ("No face recognition yet"), Places, Movie, and the online album commands. See
[Known Limits](Known-Limits.md).

**Does it work on Windows and Linux?** Yes, there are 1.1.0 builds for both. The 1.1.0 Windows and Linux builds were
not hand-tested on hardware, and the macOS build has the most testing. Delete from Disk works on all three. On macOS
and Linux it moves the photo to the system Trash. On Windows it keeps an Undo Delete copy and sends a copy to the
Recycle Bin. See [Status and Platforms](Status-and-Platforms.md).

**Can I open HEIC photos?** On macOS and Windows, yes. On macOS Fotella decodes HEIC and HEIF stills through the system
`sips` tool. On Windows it uses the Windows Imaging Component, which needs the Microsoft Store "HEIF Image Extensions"
and "HEVC Video Extensions". HEIC does not decode on Linux in 1.1.0. Video and Live Photo motion do not play on any
system.

**Can I open camera RAW files?** Yes. See [RAW Support](RAW-Support.md).

**Is there a dark theme?** Yes. Settings offers Follow system, Classic Light, Dark, Pro grey and OLED Black, and a
`theme.toml` file can change any colour. See [Themes](Themes.md).

**Is this a Lightroom replacement?** No. It does not aim to be one.

**Where do I report a security problem?** Privately, as
[SECURITY.md](https://github.com/joshuadsutcliff/Fotella/blob/main/SECURITY.md) describes. Do not open a public issue.
