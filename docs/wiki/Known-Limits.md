# Known Limits

These limits apply to Fotella 1.1.0. They match the Known limits section of the project README.

- **No video.** Video, MOV files, and Live Photo motion do not play. The video controls and the Movie command are
  disabled.
- **People, Places, and cloud drives are not available.** The People and Places entries are drawn disabled ("No face
  recognition yet", "No places yet"). There is no cloud drive or cloud sync view.
- **No HEIC on Linux.** HEIC and HEIF decode only on macOS (through the system `sips` tool) and on Windows (through
  WIC, with the Microsoft Store "HEIF Image Extensions" and "HEVC Video Extensions").
- **The Windows installer is not signed.** SmartScreen warns on first run. The Linux AppImage is not signed either.
  The update feed is signed on every system, and Fotella checks that signature before it installs anything. See
  [Updates](Updates.md).
- **Windows and Linux 1.1.0 builds were not hand-tested on hardware.** The release smoke test was not run on the
  1.1.0 MSI or AppImage. The macOS build has the most testing.
- **Auto Color can leave a cast.** On some near-neutral subjects, such as shaded snow or paper under mixed light, Auto
  Color can leave a visible colour cast. It was not checked against a calibrated grey card.
- **Preview runs on the CPU.** The GPU option in Settings is disabled in this build, and display output uses an sRGB
  fallback instead of your monitor's profile.
- **Printing** was verified with PDF output and virtual print queues, not with physical printers.
- **Large RAW files need memory.** RAW decode reserves a fixed amount of memory for each format, so on a machine with
  little free memory Fotella can refuse a RAW file that would fit. See [RAW Support](RAW-Support.md).

Related pages: [Status and Platforms](Status-and-Platforms.md), [FAQ](FAQ.md), [Roadmap](Roadmap.md).
