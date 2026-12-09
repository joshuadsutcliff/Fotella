# WI-20 compositor capture on macos-build-host, 2026-11-11

Step 31 of the Fotella 1.0 plan (WI-20), host half. Lane E ran it.

## Result

The capture ran. It shows that the macOS compositor colour-matches a `CAMetalLayer` with a nil colour space. So a frame encoded for the monitor would be matched a second time. No compositor observation is recorded and `COMPOSITOR_OBSERVATIONS` stays empty. The plan's fallback applies: display colour management is not available in 1.0, and images are shown assuming an sRGB display. View > Use Color Management stays disabled with the reason "Colour management is not verified on this platform in 1.0."

## Conditions

- Host: `macos-build-host`, macOS, the Aqua session of Josh's own account (`launchctl managername` printed `Aqua`). The session was the lane's Claude Code session. No SSH session.
- Display: Dell S2716DG, display id 1, UUID `C0717BA2-F87D-4792-ADAF-A787EE679985`, main display, online.
- Monitor input: not checked by the lane. The capture reads the composited framebuffer, so the input the panel shows does not change the reading.
- Screen Recording permission: present. A probe `screencapture -x` returned the desktop with window content.

## Steps, in order (times UTC)

1. Recorded the Dell's profile first. ColorSync device info: factory profile `/Library/ColorSync/Profiles/Displays/Dell S2716DG-C0717BA2-F87D-4792-ADAF-A787EE679985.icc`, no custom profile. Display colour space ICC, 3372 bytes, SHA-256 `27b687b0ee0ce540697c34726455b4bd1c3e84d88cfd61968d7cc26abf955d20`. This equals the factory file's hash.
2. 14:21:15. Assigned `/System/Library/ColorSync/Profiles/Display P3.icc` to the Dell through `ColorSyncDeviceSetCustomProfiles`, user scope (`dprof set`, source in this folder). The call returned true. The display colour space then read `kCGColorSpaceDisplayP3`, ICC 536 bytes, SHA-256 `0ff6958f98684c61f6bbdce1368ddeaf3873baf84545baba482e920d92a914c0`. This equals the system Display P3 file's hash.
3. Ran `cargo test -p fotella-app --test display_e2e -- --ignored --nocapture` in that Aqua session. A loop ran `screencapture -x` every 0.25 s while the app window was up. Exit 0. `test display_patch_set_matches_monitor_transform ... ok`. The app reported `Display: sRGB fallback (macOS: the compositor step is unmeasured ...)`. The live surface read `BGRA8Unorm, layer colorspace nil (not colour-matched), EDR off, window colorspace kCGColorSpaceDisplayP3, display 1`. Under the assigned profile the two predictions differ on every checked patch (the test printed the other target's value for patches 0, 1, 2, 6 and 7, and none of them covers a pixel in the app's own screenshot).
4. 14:21:24. Restored the Dell's own profile: `ColorSyncDeviceSetCustomProfiles` with a null default profile, which removes the custom assignment and returns to the factory profile. The call returned true. The display colour space ICC read 3372 bytes, SHA-256 `27b687b0ee0ce540697c34726455b4bd1c3e84d88cfd61968d7cc26abf955d20`, the same as step 1. **The profile is restored.**

## The reading

The app's own screenshot (iced's texture, before the compositor) holds the sRGB patch values unchanged, for example red `[255, 0, 0]`, 19911 pixels.

The screen capture at 14:21:21 (`shot-10`, full screen 2560 x 1440, tagged `kCGColorSpaceDisplayP3`, SHA-256 `67c203c6a985bc88484d2351cfff1fe70de52974faffcd0c3a0b14886f75a16e`, kept outside the repository because it shows the session's own text) holds, read as raw bytes with no colour conversion (`pxtool count`):

| Patch, sRGB sent | Found in the composited capture | Pixels | sRGB value found |
|---|---|---|---|
| 0, `[255, 0, 0]` | `[234, 51, 35]` | 19911 | 0 |
| 1, `[0, 255, 0]` | `[117, 251, 76]` | 19917 | 0 |
| 2, `[0, 0, 255]` | `[0, 0, 245]` | 19911 | 0 |
| 6, `[200, 100, 50]` | `[187, 105, 62]` | 19917 | 0 |
| 7, `[30, 180, 220]` | `[85, 177, 216]` | 19911 | 0 |

Every value found is the value the e2e test predicts for the monitor transform to Display P3. The compositor took the untagged sRGB bytes and converted them to the display's profile. A managed frame, already encoded for Display P3, would be converted again. That is the double match the observation contract rules out.

The committed crop `2026-11-11-wi20-compositor/capture-crop-p3.png` is the app window region of `shot-10` (x 589, y 547, 1375 x 500), SHA-256 `d6c67693062703c118fded88f372cce025e013ed73878f2cdc45f69cfaa1e726`. It holds the same five values at the same pixel counts.

## Limits

- `screencapture` reports its image in `kCGColorSpaceDisplayP3`, the display's profile at the time. The lane reads that as the framebuffer with no further conversion. A tool that converted to the display space would produce the same numbers, so the reading assumes `screencapture` does not re-match.
- One run, one display, one pixel format (`BGRA8Unorm`).

## What would change the result

A layer that declares the display's colour space, or an extended-range format the compositor does not match, is a different surface. It needs its own capture and its own observation. That is 1.0.1 work with `docs/TODO.md:14`.

## Tools

`dprof.swift` reads, assigns and resets the main display's ColorSync profile. `pxtool.swift` counts raw pixel colours, finds a colour's bounding box, crops a PNG without colour conversion, and writes the display's ICC bytes. Build each with `swiftc -O <file> -o <name>`.
