# Increment 8 managed SDR display, 2026-10-23

Plan row 8: "Managed SDR display: OS profile adapters, iced and wgpu surface proof, sRGB fallback report." Acceptance test: `display_patch_set_matches_monitor_transform`.

Claude Code built this increment alone, from HEAD 7906c35, on macos-build-host (macOS, Darwin 27.0.0). Codex verified it (`docs/reviews/2026-10-23-increment8-managed-display-verification.md`) and ruled the increment-level acceptance claim not met, while confirming the engine defect and its fix. The same builder then closed the gaps that review named. This report is updated in place; the spike sections below are unchanged as a record, and where they call the macOS path managed, the "Result" and "Gap closure" sections supersede them.

## Status

**Increment 8 is OPEN, not met.** Council ballot: both members voted (b), increment 8 not met (`docs/reviews/2026-10-23-council-ballot-display-acceptance.md`).

What shipped is fail-closed sRGB-fallback groundwork. The managed path is implemented but disabled on every platform, because the shipped compositor observation table (`fotella_ui::surface::COMPOSITOR_OBSERVATIONS`) is empty. No platform presents a managed display.

The carried gate is a post-compositor observation on wide-gamut hardware, per OS (macOS, Windows, Linux). On a display whose ColorSync, WCS or colord profile has wide-gamut primaries (Display P3 or similar), run the shipped patch window through the candidate managed path. Retain the live surface declaration plus either a full-display capture taken after the compositor, with its embedded profile inspected, or colorimeter readings of the same patches. Prefer a full-display capture over `screencapture -l`, which may return the window backing store. The patches must match the single monitor transform within one code value and reject both sRGB pass-through and a second compositor transform.

If Josh amends the plan, the Claude ballot adds a requirement: a structured `CompositorObservation` schema before any managed label, holding a capture or colorimeter file path, a profile digest with non-sRGB primaries, one- and two-transform predictions that differ by a stated minimum, and a readback that matches the first and rejects the second.

The scope question, whether live surface-declaration proof plus the fail-closed fallback can satisfy increment 8 with the compositor reading carried as a hardware gate, is a plan amendment for Josh to ratify. It is not a council reading. Both members voted (b) and name that amendment as what would move them to (a).

Increment 9 gate, amended 2026-10-23 to record the increment sequencing ballot (`docs/reviews/2026-10-23-council-ballot-increment-sequencing.md`): both members voted (a), so increment 9 starts while the compositor step stays unmeasured. The ballot's conditions hold it: no production path, test fixture or report field arms a monitor-profile GPU display LUT or labels a display managed until a retained post-compositor observation on wide-gamut hardware covers the live declaration; the display node's report row carries this increment's fallback reason verbatim; increment 9's own tests include a fallback verdict whose report names the display node as an sRGB fallback; increment 8 stays open; increment 10 waits until increment 9 is verified and committed. This sentence replaces "Increment 9 does not start while the compositor step is unmeasured".

## Result

No platform reports a managed display. On every platform the display path is an sRGB fallback, and the backend report names the platform and the first missing piece of evidence:

```text
macOS:   Display: sRGB fallback (macOS: the compositor step is unmeasured: the layer declares no colour match
         (Surface: WgpuObserverLayer@0x... BGRA8Unorm, layer colorspace nil (not colour-matched), EDR off, ...),
         but no on-screen measurement on macOS shows the compositor leaves a BGRA8Unorm layer unmatched)
Windows: Display: sRGB fallback (Windows: no display profile adapter (Windows Color System is not implemented on
         Windows); surface declaration unreadable: the surface declaration probe is not implemented on Windows)
Linux:   Display: sRGB fallback (Linux: no display profile adapter (colord is not implemented on Linux); surface
         declaration unreadable: the surface declaration probe is not implemented on Linux)
```

The macOS line was printed by the app itself during the end-to-end test. The Windows and Linux lines come from the selection function those builds use, run on macOS; those builds were not compiled (section "What remains unproven").

The managed path is built and tested but gated: it turns on only for a surface that a recorded on-screen measurement of the compositor covers (`fotella_ui::surface::COMPOSITOR_OBSERVATIONS`). That table ships empty, because no such measurement exists. A positive control that seeded the table showed the managed path reaching the surface with the monitor's values (section "Acceptance test").

The spike found one defect in the colour engine: moxcms clamps negative working channels at its linear input curve before its matrix, which puts out-of-Rec.709 working colours up to 57 code values off on a Display P3 monitor. The display transform applies the Rec.709-to-monitor matrix itself and uses moxcms for the monitor's curves only. Codex reproduced both the defect and the fix. Lookup-table monitor profiles cannot use that stage, so they are now refused and fall back to sRGB with the reason. The same defect sits in front of any future non-sRGB export target.

What was not measured: what the compositor does to the layer's bytes on screen. This machine's monitor profile is within one code value of sRGB, so a capture here would separate the two cases on one patch channel by one code value, and the session had no capture approval. The step that closes it is under "What remains unproven".

## Gap closure after verification

| Review finding | What changed | Evidence |
|---|---|---|
| macOS reported managed from a nil layer declaration with no compositor observation | `verdict` in `fotella-ui/src/display.rs` returns `Proven` only when the declaration passes bytes through and a `CompositorObservation` for this platform and pixel format exists. The table is empty, so the app reports the sRGB fallback naming the compositor step | End-to-end run below; `only_a_recorded_measurement_covers_a_declaration`; the gallery state test's first half |
| The acceptance test hard-coded `SurfacePassThrough::Proven` and stopped at the CPU | The old live arm is renamed `cpu_transform_patch_set_matches_monitor_profile`, builds the transform from the live profile directly, and carries no surface verdict. `display_patch_set_matches_monitor_transform` is now an end-to-end test of the shipped binary in `crates/fotella-app/tests/display_e2e.rs` | Its output and three falsification runs, below |
| A lease refusal on the small preview or an effect tile showed untransformed sRGB bytes silently | `Handoff::thumb` returns `Result<Thumb, String>` and never substitutes the renderer's bytes. The stage shows `display frame refused: ...`, a refused effect tile stays blank, and a refused small preview is not shown: the filmstrip then falls back to the photo's grid thumbnail, which the grid row reports as not display-managed. The transform row lists each refused surface with its reason. Refusal is uniform, including under the sRGB fallback, where the renderer's bytes would be the right pixels: one rule means no path decides on its own that untransformed bytes are correct, at the cost that a lease refusal under the fallback now blanks the stage where before increment 8 it showed the photo | `a_refused_display_frame_is_reported_and_not_shown` |
| Lookup-table monitor profiles used the direct engine path and reported managed | `Stage::Engine` is removed. A profile without matrix-shaper tags fails `DisplayTransform::managed` with `LUT_PROFILE_REFUSED`, which `resolve_display` reports as an sRGB fallback | `a_lookup_table_monitor_profile_falls_back_with_its_reason`, on a fixture whose lookup tables survive encode and parse |
| Grid thumbnails were unmanaged without saying so | A `Grid thumbnails:` row in every report. Under a fallback: `sRGB bytes, the same as the sRGB fallback`. Under a managed path: `unmanaged (sRGB bytes shown as this display's device RGB ...)`, warning-coloured | Gallery state test; end-to-end run |
| Windows and Linux stubs, platform not named | `source_for(os)` is the function `platform_source` calls; `adapter_missing()` puts a stub's reason first, and the surface reason after it; every fallback reason starts with the platform | `an_unsupported_platform_reports_the_srgb_fallback_and_why`, run for `windows` and `linux` |
| The 64 KiB transform estimate never reached `MemoryGovernor::report` | The `Display memory:` row calls `governor.report([transform.table_estimate()])` and prints the estimate beside the governor's exact active bytes | Gallery tests |

The spike tool `display_probe` was corrected after this section was first written; see "Display probe correction". It no longer resolves with an assumed surface and prints the sRGB fallback.

## The spike

### 1. The monitor profile, through ColorSync

`ColorSyncProfileCreateWithDisplayID(CGMainDisplayID())`, read by the new adapter and printed by `cargo run -p fotella-image --example display_probe`:

```text
adapter: macOS ColorSync
main display: display 1
profile: ProfileInfo { description: Some("Display"), space: Rgb, version: (2, 1), digest: 18311746309962688519, len: 3372 }
character: transfer sampled, 1024 entries; sRGB primaries (D50 xy R 0.6484,0.3309 G 0.3212,0.5979 B 0.1559,0.0661)
sRGB built-in: transfer sRGB piecewise; sRGB primaries (D50 xy R 0.6484,0.3308 G 0.3212,0.5978 B 0.1559,0.0660)
```

Colour space RGB, display class, ICC 2.1, 3,372 bytes. Transfer: a 1,024-entry sampled curve on each channel, not the parametric sRGB curve. Gamut: sRGB primaries, every colorant within 0.0001 in D50 xy of the built-in sRGB profile. The profile is named "Display", which is the name macOS gives a display whose EDID supplies no product name. This is not a wide-gamut monitor, which limits what any on-screen measurement here can show (section 4).

### 2. What the window's surface declares

Read from the live window, not from the renderer's source. `fotella_ui::surface::probe` walks from the window's `NSView` to its `CAMetalLayer` and reads the layer's `pixelFormat`, `colorspace` and `wantsExtendedDynamicRangeContent`, the `NSWindow`'s colour space and the screen's `NSScreenNumber`. The app prints it as an `EDIT surface` line and carries it in the settings panel:

```text
EDIT surface Surface: WgpuObserverLayer@0x107add490 BGRA8Unorm, layer colorspace nil (not colour-matched), EDR off, window colorspace unnamed (ICC-based), display 1
```

- The layer is `WgpuObserverLayer`, the `CAMetalLayer` subclass wgpu's `raw-window-metal` inserts under the view's layer.
- Pixel format `BGRA8Unorm` (80), not `BGRA8Unorm_sRGB`.
- `colorspace` is nil. wgpu-hal 27.0.4 (`src/metal/surface.rs`, `configure`) sets the layer's pixel format, opacity, EDR flag and drawable size, and never sets a colour space.
- No extended dynamic range.

The 8-bit unorm format contradicted my first reading of iced's source, which picks an sRGB swapchain when `GAMMA_CORRECTION` is true. The cause is iced 0.14's default feature set, which includes `web-colors` (`cargo tree -e features -i iced_graphics` shows `iced feature "default"` enabling it). With `web-colors`, `GAMMA_CORRECTION` is false: the swapchain is `Bgra8Unorm`, the image atlas is `Rgba8Unorm` (`iced_wgpu/src/image/atlas.rs`) and theme colours are packed unconverted. An image's bytes are sampled and written with no transfer anywhere in iced. Without `web-colors`, both would be the `_sRGB` variants, whose decode on sampling and encode on write cancel. Either way the layer holds the bytes Fotella hands iced.

The surface is read at startup and again after every lightbox render. The first read and every later read gave 80.

### 3. What the compositor does with those bytes

Apple's documentation of `CAMetalLayer.colorspace` (https://developer.apple.com/documentation/quartzcore/cametallayer/colorspace): "When a color space is present, Core Animation performs any necessary color space transformations when compositing this content. The default value is nil, indicating that the rendered content isn't color-matched."

So with a nil colour space the compositor shows the layer's bytes as the display's device RGB. This follows from the documentation and the declaration read in section 2. It was not measured on screen; see section 4.

The consequence for Fotella: bytes encoded for the monitor profile are the managed path. Bytes encoded as sRGB, which is what every iced app shows by default, are unmanaged: on a wide-gamut monitor they display oversaturated. Pre-transforming to device RGB and then having the compositor assume sRGB cannot happen on this surface, because nothing assumes sRGB. It would happen if a later change set the layer's colour space or switched to an EDR float swapchain, and the declaration check catches both (section 5).

### 4. Patch read-back

The app's own snapshot facility (`screenshot=` in the edit script, `save_png` in `fotella-app`) re-renders the window into a texture of the swapchain's format and reads it back (`iced_wgpu::Renderer::screenshot`). It shows the bytes iced hands the compositor.

The patch file is an untagged PNG of eight 160-pixel squares at sRGB values (255,0,0), (0,255,0), (0,0,255), (255,255,255), (128,128,128), (64,64,64), (200,100,50), (30,180,220), written by `display_probe`. It was opened in the lightbox with:

```text
cargo run -p fotella-app -- target/spike/patches --index target/spike/idx.sqlite --thumbs target/spike/thumbs \
  --settings target/spike/settings.json --prefs target/spike/prefs.json --window 1400x900 \
  --edit-script "open=0,perf,screenshot=target/spike/lightbox-managed.png"
```

`patch_readback` lists every colour covering at least 15,000 pixels of the 1400 x 900 shot. The transform predicts, for this monitor profile, that sRGB green becomes (1,255,0) and every other patch is unchanged (the spike-time `display_probe` printed `sRGB [0, 255, 0] -> display [1, 255, 0]` from an assumed surface; it no longer does, see "Display probe correction"). In the managed run:

```text
   19975 px  rgba [64, 64, 64, 255]
   19917 px  rgba [200, 100, 50, 255]
   19911 px  rgba [30, 180, 220, 255]
   19911 px  rgba [255, 0, 0, 255]
   19911 px  rgba [0, 0, 255, 255]
   19881 px  rgba [1, 255, 0, 255]
```

In the earlier fallback run, before the format check accepted `BGRA8Unorm`, the same patch read (0,255,0). White (255,255,255) and 128 grey merge with the stage's own white and grey and are not separable by count.

This proves that the transform ran and that iced applied no second transfer between Fotella's bytes and the layer. A double transfer would have moved the 64 and 128 greys by tens of code values. It does not prove what the compositor did after the layer. On this monitor, "not colour-matched" and "matched from sRGB to Display" differ by one code value on the green patch's red channel, so even a screen capture could only distinguish them on that one value.

### 5. The fallback rule

Revised after verification. The display is managed only when all of these hold. Otherwise it encodes for sRGB, and the report gives the platform followed by the first condition that failed, in this order:

1. The platform has a profile adapter. A stub's reason comes first, followed by the surface reason when there is one: `Display: sRGB fallback (Windows: no display profile adapter (Windows Color System is not implemented on Windows); surface declaration unreadable: ...)`, and the same for Linux and colord.
2. The live surface was read and declares no colour match: nil layer colour space, no EDR, and an 8-bit unorm layer format (`RGBA8Unorm`, `RGBA8Unorm_sRGB`, `BGRA8Unorm` or `BGRA8Unorm_sRGB`). A declared colour space, a 10-bit or float layer, or EDR is a fallback. Until the first read: `Display: sRGB fallback (macOS: the window's surface declaration has not been read yet)`.
3. A recorded on-screen measurement of the compositor covers that declaration: an entry in `COMPOSITOR_OBSERVATIONS` for this platform and this pixel format. None exists, so on macOS this is the condition that fails: `the compositor step is unmeasured: ...`.
4. The window's display is known and the system returns a profile for it. The display is the one the window's own screen names in the surface declaration, which covers a window that opens on a secondary display without moving; after that, the display containing the window's centre on each move.
5. The profile is an RGB matrix-shaper and builds the display stage. A lookup-table profile fails here: `the colour profile of display N is unusable: unsupported ICC profile: the profile is not an RGB matrix-shaper (it has lookup tables, ...)`.

The sRGB fallback round-trips all 256 grey codes and 4,913 colour triples (every 17th code on each axis) unchanged, through the current matrix stage, so a fallback shows the version 1 renderer's bytes as rendered (`the_srgb_fallback_round_trips_every_code`).

### 6. The honest option this leaves

The iced path can present correctly on macOS through a nil-colour-space layer as long as Fotella encodes for the monitor. Neither the wgpu explicit-colour-space path nor the sRGB-only path is forced. The cost is that iced's own UI chrome (theme colours, text, icons) stays unmanaged device RGB. On a wide-gamut monitor the chrome looks more saturated than designed; photos are correct. The alternative is to set the layer's colour space to the monitor profile or to sRGB and let Core Animation match everything. That would manage the chrome too, but it needs a wgpu or iced hook that sets `colorspace` on the layer, and the photo path would then encode for that declared space instead of the monitor. That choice belongs to increment 9 or later, with a wide-gamut screen to measure on.

## What landed

| Piece | Where |
|---|---|
| `DisplayTransform`: linear Rec.709 to a display profile on the CPU, RGBA8 out, leased | `fotella-image/src/display.rs` |
| Matrix-shaper stage: Rec.709-to-monitor matrix in f32, clip once, moxcms for the monitor's inverse curves only; lookup-table profiles refused (`LUT_PROFILE_REFUSED`) | same |
| `DisplayProfileSource` adapter seam with `platform()` and `adapter_missing()`; `source_for(os)`; macOS ColorSync adapter (`ColorSyncProfileCreateWithDisplayID`, `CGGetDisplaysWithPoint`, `CGMainDisplayID`); `Unsupported` typed stubs for Windows (Windows Color System) and Linux (colord) | same |
| Compositor evidence gate: `CompositorObservation`, `COMPOSITOR_OBSERVATIONS` (empty), `SurfaceDeclaration::observed_by` | `fotella-ui/src/surface.rs` |
| End-to-end acceptance test of the shipped binary | `fotella-app/tests/display_e2e.rs` |
| `DisplayTracker`: re-resolves the profile when the window's centre crosses to another display, or when the surface verdict changes | same |
| `Profile::character`, `TransferCurve`, `ProfileCharacter` (transfer and gamut for reports); `Profile::matrix_shaper`, `RawCurve`, `MatrixShaper` (raw tags for an independent reference); `Profile::from_matrix_shaper` (fixture monitor profiles); `Transform::convert_flat` (no allocation) | `fotella-image/src/colour.rs` |
| Live surface declaration probe | `fotella-ui/src/surface.rs` |
| Gallery display state, hand-off, report rows | `fotella-ui/src/display.rs`, `gallery.rs`, `gallery/settings_panel.rs` |
| App wiring: one governor, platform adapter | `fotella-app/src/main.rs` |
| Spike tools | `fotella-image/examples/display_probe.rs`, `patch_readback.rs` |

In the app:

- The lightbox's stage image is encoded for the display on its render thread; the small copy and the effect tiles on the UI thread. A frame the hand-off cannot encode is refused and reported, never shown as the renderer's bytes. The scripted `preview_mean` and `preview_hash` still describe the rendered sRGB pixels, so existing script checks are unchanged.
- The surface is read at startup and after every lightbox render. A changed verdict rebuilds the transform and re-renders.
- The surface declaration carries the window's `NSScreenNumber`; a window that opens on a display other than the main one loads that display's profile when the declaration arrives. A window move (`window::Event::Moved`) computes the window's centre in global points and asks the adapter which display holds it. Crossing to another display reloads that display's profile and re-renders. Neither path could be exercised on screen here, as this machine has one display; both are covered by tests with a fake two-display source.
- The settings panel has a Display section with one row each for the display, the transform, the surface, and the profile's transfer and gamut, warning-coloured on a fallback or a skipped frame. The `perf` script verb prints the same rows.

Settings panel rows in the spike's managed run, before the compositor gate (superseded; the app now prints the fallback rows under "Result"):

```text
Display: managed (Display, display 1)
Display transform: CPU, matrix-shaper
Surface: WgpuObserverLayer@0x... BGRA8Unorm, layer colorspace nil (not colour-matched), EDR off, window colorspace unnamed (ICC-based), display 1
Profile: transfer sampled, 1024 entries; sRGB primaries (D50 xy R 0.6484,0.3309 G 0.3212,0.5979 B 0.1559,0.0661)
```

Rows now, with a refusal forced (`a_refused_display_frame_is_reported_and_not_shown`, a one-byte governor):

```text
Display: sRGB fallback (macOS: the window's surface declaration has not been read yet)
Display transform: CPU to sRGB (fallback: ...) (last render refused 3 frames, not shown: stage: display frame:
  memory request of 64 bytes with 0 bytes active exceeds the 1 byte budget; small preview: display frame: memory
  request of 112 bytes ...; effect tile <name>: display frame: memory request ...)
Surface: the window's surface declaration has not been read yet
Grid thumbnails: sRGB bytes, the same as the sRGB fallback (they do not pass through the display transform)
Display memory: colour transform tables 65536 bytes estimated, not leased; display frames lease from the governor,
  0 bytes active across all its leases
```

## Acceptance test

### End to end: `display_patch_set_matches_monitor_transform`

`crates/fotella-app/tests/display_e2e.rs`. It runs the shipped `fotella` binary on an untagged sRGB patch image with the script `open=0,perf,screenshot=first.png,perf,screenshot=last.png,perf`, then checks three things the app produced:

1. The surface declaration the app read from its live `CAMetalLayer` (`EDIT surface ...`). The test states no verdict.
2. The final display rows. A managed row with no recorded compositor measurement fails. A fallback must start with the platform, and when the layer declares nil and no measurement exists, its reason must name the compositor step. No frame may be refused.
3. The second screenshot, which iced renders into a texture of the swapchain's format: the bytes the surface receives. Six patches (red, green, blue, 64 grey, (200,100,50), (30,180,220)) must each cover at least 15,000 pixels at the value the reported target predicts, computed through `DisplayTransform` from the same sRGB bytes. When the other target (the live monitor transform under a fallback, sRGB under a managed path) predicts a different value, that value must not cover a patch.

It needs a window server and a display, so it is `#[ignore]`d in headless runs with that reason and listed as ignored. Run with `cargo test -p fotella-app --test display_e2e -- --ignored --nocapture`; run that way, a missing window or display fails it.

Output on macos-build-host:

```text
surface: Surface: WgpuObserverLayer@0x104c11490 BGRA8Unorm, layer colorspace nil (not colour-matched), EDR off, window colorspace unnamed (ICC-based), display 1
Display: sRGB fallback (macOS: the compositor step is unmeasured: the layer declares no colour match (Surface: ...), but no on-screen measurement on macOS shows the compositor leaves a BGRA8Unorm layer unmatched)
Display transform: CPU to sRGB (fallback: macOS: the compositor step is unmeasured: ...)
Grid thumbnails: sRGB bytes, the same as the sRGB fallback (they do not pass through the display transform)
screenshot 2: [... ([64, 64, 64], 19975), ([0, 255, 0], 19917), ([200, 100, 50], 19917), ([0, 0, 255], 19911), ([30, 180, 220], 19911), ([255, 0, 0], 19911)]
patch 1: [0, 255, 0] 19917 px; the other target's [1, 255, 0] 0 px
test result: ok. 1 passed; 0 failed; 0 ignored
```

On this monitor the only patch where the fallback and the monitor transform differ is green, (0,255,0) against (1,255,0), so the pixel check discriminates by one code value on one channel. The falsifications show that is enough to fail.

Falsifications. SHA-256 before planting: `crates/fotella-ui/src/surface.rs` `273d3daae447ba47e407d895c5bffc1a9c6ba99ebe109932ce1b1ad07439fbaa`, `crates/fotella-ui/src/display.rs` `399932036885ad7e5cbc9751de16ad1396e3d7f28e6f30293b5994df2fc12d6f`.

| Run | Planted change | Result |
|---|---|---|
| F1 | `verdict` treats any nil declaration as measured (the pre-review rule) | Failed: `the app reports a managed path, but no compositor measurement is recorded: Display: managed (Display, display 1)` |
| F3, positive control | `COMPOSITOR_OBSERVATIONS` seeded with a fake macOS `BGRA8Unorm` entry | Passed: `Display: managed (Display, display 1)`, `Grid thumbnails: unmanaged (...)`, `patch 1: [1, 255, 0] 19881 px; the other target's [0, 255, 0] 36 px`. The managed path reaches the surface with the monitor transform's values |
| F2 | F3's seed kept, and `Handoff::thumb` returns the renderer's bytes untransformed | Failed: `patch 1 sRGB [0, 255, 0]: expected [1, 255, 0] for the reported target, found 0 pixels` |

After restoring, both files hashed to the values above, `grep -rn PLANTED crates/` found nothing, and the test passed again.

F2 discriminates only with F3's seed in place. Under the shipped fallback a skipped hand-off is pixel-identical to a correct one, because the sRGB fallback round-trips every code, so the shipped run cannot catch a skipped transform and does not claim to. What the shipped run does catch is a managed claim without a measurement (F1) and any fallback output that differs from the sRGB bytes.

What it does not reach: the compositor after the layer, and the panel. That is the recorded gate, not this test.

### CPU transform layer

`crates/fotella-image/tests/display_transform.rs`. These tests check the CPU transform against an independent reference. They are not the acceptance test, and since the review none of them states a surface verdict for a live claim. `cpu_transform_patch_set_matches_monitor_profile` (renamed from the old live arm) builds the transform from the live ColorSync profile directly.

The patch set has 36 linear Rec.709 patches: a 17-step grey ramp, primaries and secondaries at full and 0.214 drive, five everyday colours, a near-black, Display P3 red as a working value (1.2249, -0.0421, -0.0196), and a super-white (1.5). They go through `DisplayTransform::encode`, the code the hand-off runs. The reference shares no code with the engine. It applies the published ICC sRGB Rec.709-to-XYZ(D50) matrix, inverts the profile's colorant matrix, clips to 0..1, and inverts the profile's transfer curves by bisection on the raw tags, covering every ICC parametric type and sampled tables. Tolerance is one 8-bit code value per channel.

Each arm also runs two negative controls against the same reference: a skipped transform (linear values quantised as they are) and a doubled transfer (the reference applied twice). Both must miss by more than the tolerance, so the comparison is shown able to fail on either.

`cpu_transform_patch_set_matches_monitor_profile` is the live profile arm. It reads the main display's profile through ColorSync, parses it, builds `DisplayTransform::managed` from it directly and compares. It passes no surface verdict and claims nothing about presentation: the `report` line it prints is the CPU transform object's own label, not what the app shows. Off macOS it is `#[ignore]`d with the reason "the live profile arm needs a display profile adapter; only macOS ColorSync is implemented", which `cargo test` lists as ignored, not passed. On macOS a missing display or profile panics with "this is a failure, not a skip"; a lookup-table monitor profile fails with the refusal reason.

`a_lookup_table_monitor_profile_falls_back_with_its_reason` builds an sRGB profile with a 2-point mft2 A2B0 table added, checks the tables survive encode and parse (`lookup tables present`), and checks both the refusal and the resolved fallback. `an_unsupported_platform_reports_the_srgb_fallback_and_why` runs `source_for("windows")` and `source_for("linux")`.

Output, `cargo test -p fotella-image --test display_transform -- --nocapture`, after the gap closure:

```text
windows: Display: sRGB fallback (Windows: no display profile adapter (Windows Color System is not implemented on Windows))
windows: Display: sRGB fallback (Windows: no display profile adapter (...); surface declaration unreadable: the surface declaration probe is not implemented on Windows)
linux: Display: sRGB fallback (Linux: no display profile adapter (colord is not implemented on Linux))
linux: Display: sRGB fallback (Linux: no display profile adapter (...); surface declaration unreadable: the surface declaration probe is not implemented on Linux)
fixture sRGB: 36 patches, worst 1 and mean 0.0278 ...; skipped transform worst 73, doubled transfer worst 73
fixture Display P3: 36 patches, worst 1 and mean 0.0185 ...; skipped transform worst 117, doubled transfer worst 85
fixture wide gamma 2.2: 36 patches, worst 1 and mean 0.0370 ...; skipped transform worst 144, doubled transfer worst 85
fixture sampled Rec. 709 curve: 36 patches, worst 0 and mean 0.0000 ...; skipped transform worst 61, doubled transfer worst 62
fixture: transfer sRGB piecewise; sRGB primaries (...); lookup tables present
Display: sRGB fallback (macOS: the colour profile of display 5 is unusable: unsupported ICC profile: the profile is not an RGB matrix-shaper (it has lookup tables, or lacks colorants or curves); the engine's direct path for it clamps negative working channels before its tables, the defect the matrix-shaper stage corrects, and no independent reference checks it)
live profile arm: macOS ColorSync display 1, 3372 profile bytes
live monitor profile: transfer sampled, 1024 entries; sRGB primaries (D50 xy R 0.6484,0.3309 G 0.3212,0.5979 B 0.1559,0.0661)
live monitor profile: 36 patches, worst 1 and mean 0.0278 code values against the reference (tolerance 1); skipped transform worst 73, doubled transfer worst 73
test result: ok. 8 passed; 0 failed; 0 ignored
```

The fixture arm (`display_patch_set_matches_fixture_profiles`) always runs. Its profiles are sRGB, Display P3, a wide-gamut gamma 2.2 profile (Adobe RGB colorants), and sRGB colorants with a 1,024-entry sampled Rec. 709 curve. It exists because the live monitor is near sRGB, so the live arm alone would not show that the transform follows a profile that differs from sRGB. `a_wide_profile_is_not_encoded_as_srgb` checks that the managed output on the wide profile differs from the sRGB fallback's.

### The engine defect the fixture arm found

Before the matrix-shaper stage, the first run gave:

```text
fixture Display P3: 36 patches, worst 57 and mean 0.9167 code values against the reference (tolerance 1)
fixture Display P3:   patch 34 linear [1.2249, -0.0421, -0.0196] got [255, 57, 40] reference [255, 0, 0]
```

(255, 57, 40) is what results when the negative green and blue are clamped to zero before the matrix: 1.2249 x the first column of the Rec.709-to-P3 matrix is (1.0075, 0.0407, 0.0210) in linear P3, which encodes to (255, 57, 40). The source agrees. The working profile's linear curve is ICC parametric type 0 with gamma 1.0. moxcms 0.8.1 builds that type with `c = 0` and `d = 0` (`src/trc.rs`, lines 240 to 248) and evaluates `x < d` as `c * x + f`, which is 0 (`src/trc.rs`, lines 297 to 299). Values above one pass; values below zero become zero. The working space carries negatives by design, because input transforms leave wide-gamut source colours outside Rec.709. With the matrix applied by Fotella and the engine given in-range monitor-linear values, the same patch is (255, 0, 0) and the arm passes at worst 1.

A first fixture used a pure gamma 2.4 table. Rounded to 16 bits, its first seven entries are zero, so its inverse near black is ambiguous, and the reference and the engine picked different ends of the flat run (up to 5 codes apart). That was a fixture defect, not a transform one. The fixture now uses the Rec. 709 curve, which rises from its first entry.

## Lease accounting

| Allocation | Kind | Bytes | Lifetime |
|---|---|---|---|
| Display frame, RGBA8 | `CpuPixels` | `w x h x 4` | Until the frame drops. The frame moves into iced as `Bytes::from_owner`, so the lease is held while iced holds the bytes |
| Row scratch, f32 RGB source and destination, 16 rows | `CpuScratch` | `w x 16 x 24` | Returned when encoding ends |
| Linear copy for `encode_srgb8` | `CpuScratch` | `w x h x 16` | Returned before the call returns |
| moxcms transform state | Estimate (`ColourTransformTables`) | 64 KiB per transform, from `DisplayTransform::table_estimate` | Not leased |

`display_frames_hold_exact_leases` asserts, at 300 x 200: the frame holds exactly 240,000 bytes; while the frame lives, active bytes equal the frame and the peak equals frame plus scratch (240,000 + 115,200); after the drop the governor is settled with two leases opened and closed. Through `encode_srgb8` the peak is linear copy plus frame plus scratch (960,000 + 240,000 + 115,200). A budget one byte short of the frame is refused with `display frame: memory request of 240000 bytes with 0 bytes active exceeds the 239999 byte budget` and leaves nothing open. `debug_assert`s in `encode` check that the scratch and frame capacities equal their leases.

The lightbox holds one leased frame for the stage image, one for the small copy and one per effect tile. In the app they lease from the governor `main` builds, the same one the thumbnail cache and the version 2 executor use. Increment 7's guarantees are unchanged: no new allocation grows outside a lease, and the version 2 float path is untouched.

Changes in the gap closure:

- No new pixel allocation. The refusal path allocates nothing for pixels: a refused frame is dropped, and what is kept is a reason string per refused surface in `DisplayRuntime::refused`.
- A refusal now hides the frame instead of handing iced the renderer's bytes. The version 1 output that was shown on refusal before is no longer given to iced in that case, so a refusal no longer puts an unleased copy into iced's atlas.
- `a_refused_display_frame_is_reported_and_not_shown` forces a refusal on each hand-off path (stage, small preview, effect tile) with a one-byte governor. The first refused lease is the linear copy (`memory request of 64 bytes ... exceeds the 1 byte budget` for the 4-pixel stage). After all three refusals the governor is settled.
- The transform estimate now goes through `MemoryGovernor::report([transform.table_estimate()])`, and the `Display memory:` row prints it as `colour transform tables 65536 bytes estimated, not leased` beside the governor's exact active bytes. It never enters admission.

Not leased, with sizes:

- iced's GPU atlas copy of each frame, `w x h x 4` in GPU memory. It was unleased before this increment too, for every thumbnail and preview.
- The version 1 renderer's sRGB output that feeds the hand-off. It was outside the governor before, as recorded in increment 7's report under "version 1 byte path".
- The moxcms transform state: 64 KiB per transform, an estimate in the report, not a lease.

## v1 byte path

The version 1 dispatcher, kernels and writers are unchanged. The display transform runs after the version 1 renderer's output, on a copy, and the scripted preview hash is taken before it. After the gap closure, `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs` exits 0, and `render_version.rs` hashes to `df5f74dec59858dc9b894f0fe87841592d13d143f7c516c436f454d799c6f62f`, the value the verification recorded. No golden was regenerated. The goldens and `render_version.rs` ran in the workspace run below with no failure.

## Verification

After the gap closure:

- `cargo test --workspace --no-fail-fast`: 58 result lines, 561 passed, 0 failed, 4 ignored. The four ignored are `thumb_bench` (bench), `display_patch_set_matches_monitor_transform` (end to end, needs a window server), `unported_v2_op_returns_not_in_render_version` and `measure_isolation_cost`, the last two from before this increment. `increment7_budget` passed its 8 tests, including `carried_metadata_bomb_stays_within_budget` and `hundred_megapixel_image_stays_within_budget`, whose `/usr/bin/time -l` parents failed in the verifier's sandbox; they did not fail here. No nested child summary appears in the log, so the sum is the top-level count. The three tests added since the earlier 558 are `only_a_recorded_measurement_covers_a_declaration`, `a_refused_display_frame_is_reported_and_not_shown` and `a_lookup_table_monitor_profile_falls_back_with_its_reason`.
- `cargo test -p fotella-app --test display_e2e -- --ignored --nocapture`: 1 passed, output under "Acceptance test", run on macos-build-host's display after the falsification files were restored.
- `cargo clippy --workspace --all-targets`: no warnings or errors, after one `Iterator::last` warning in the new end-to-end test was fixed.

Before the review (kept as the record): `cargo test --workspace` gave 558 passed, 0 failed, 3 ignored, and the live run's rows read `Display: managed (Display, display 1)`. The verifier did not reproduce that run in its own process, and the managed label is now withdrawn.

`cargo fmt --check` was not a gate. The tree at HEAD is not rustfmt-clean (it reports `fotella-app/src/edits.rs`, untouched here), and this session could not run `rustfmt` on single files without an approval. New files follow the surrounding style by hand.

`Cargo.lock` gains three edges on `fotella-ui` (`fotella-image`, `objc2 0.6.5`, `raw-window-handle`) and no new package.

## What remains unproven

Increment 8 is OPEN, not met (see "Status"). Every display path now reports the sRGB fallback with its reason, which the plan accepts for an unproven path, but the plan's managed display exists on no platform.

| Item | State | The step that closes it |
|---|---|---|
| macOS compositor step | Unmeasured. The managed path is built and reaches the layer (positive control F3), but nothing records what Core Animation does after a nil-colour-space `BGRA8Unorm` layer | On a display whose profile differs from sRGB (a MacBook's built-in Display P3 panel, or a wide-gamut external monitor): add a candidate `CompositorObservation { platform: "macOS", pixel_format: 80, record: "candidate, under measurement" }` to a local build, run `display_probe` to write the monitor profile and the patch file (it prints the sRGB fallback and no prediction; take the expected values from the CPU transform tests), open the patch file with the script in "Reproduce" but without its screenshot step so the window stays open, retain the live surface declaration, then take a full-display capture after the compositor (`screencapture -x shot.png`; not `screencapture -l`, which may return the window's backing store rather than the composited output) and `cargo run -p fotella-image --example patch_readback -- shot.png 15000`. Pass: the patches match the single monitor transform within one code value and reject both sRGB pass-through and a second compositor transform; inspect the capture's embedded profile too. A colorimeter reading of the same patches is stronger. Only on a pass, keep the entry with `record` set to the path of the retained measurement. The row then reads `Display: managed (...)` and the end-to-end test enforces the managed prediction |
| Windows | Typed stub: no Windows Color System adapter, no surface probe, no compositor measurement. Its fallback reason was run through `source_for("windows")` on macOS; a Windows build was not compiled (only `aarch64-apple-darwin` is installed here) | Build and run `cargo test --workspace` and the end-to-end test on Windows; then implement the adapter (`GetICMProfileW` or the WCS display association API), a DXGI swapchain colour-space probe, and the same capture measurement |
| Linux | Typed stub: no colord adapter, no surface probe, no compositor measurement. Same evidence as Windows | Same on Linux, with colord's device profile and the compositor's (X11 or Wayland) colour management state |
| Grid thumbnails | Not display-managed. Reported in their own row. Under the current fallback their sRGB bytes are what the fallback shows; under a future managed path the row says `unmanaged` | Re-encode grid thumbnails through the hand-off when the target changes. That needs a reload path the loader does not have |
| Lookup-table monitor profiles | Refused, sRGB fallback with the reason | An extended-range route through the engine's tables, checked against an independent reference that can evaluate LUT tags |
| UI chrome | Unmanaged device RGB under `web-colors` (section 6). Not reported as a row | Set the layer colour space and encode for it (section 6), increment 9 or later |
| Profile change on the same display | Not watched. A changed profile in System Settings is picked up on the next move to another display or the next app start | Register for the ColorSync display profile notification |
| Engine defect beyond display | Any future export to a non-sRGB profile through `Transform::from_working` inherits the negative-input clamp. sRGB export is unaffected: there the matrix is the identity, so clamping at the input equals clipping at the output | Route non-sRGB export through the matrix-shaper stage |
| End-to-end test in headless runs | Ignored, so a headless workspace run does not exercise it | Run it with `--ignored` on a machine with a display before any increment that changes the display path |

## For increments 9 and 10

- Increment 9 gate, amended 2026-10-23: the verification review held increment 9 until the compositor step was measured; the increment sequencing ballot, unanimous for (a), lets it start under the conditions recorded under "Status". The matrix-shaper fix is part of increment 8 regardless.
- Increment 9's GPU display LUT must sample the matrix-shaper stage (matrix, clip, inverse curves), not `Transform::from_working`, or it will inherit the negative-input clamp. It should pass `display_patch_set_matches_fixture_profiles`, `cpu_transform_patch_set_matches_monitor_profile` and the end-to-end test at the same tolerance before it may report `Display transform: GPU LUT`. The report row is already per path (`Display transform: CPU, matrix-shaper`), so the GPU row is one more variant.
- iced's `web-colors` default means iced blends and filters in encoded space. A GPU preview that composites in linear light must not assume the swapchain encodes. Read the surface declaration rather than iced's source.
- Increment 10's wide decoders will produce working pixels outside Rec.709 more often (P3 HEIC, wide TIFF). The display stage handles them now; the engine's `from_working` direction does not.
- Keep the surface probe in the per-node backend report: a wgpu or iced upgrade that sets a layer colour space or switches to an EDR swapchain turns the display into an sRGB fallback, with the reason, instead of double-matching.

## Display probe correction

`crates/fotella-image/examples/display_probe.rs` previously built `SurfacePassThrough::Proven("display_probe: no window, assumed for the probe")` and so printed `Display: managed`, a managed label beyond its evidence (round 2 finding 1 residual; the council ballot required the fix before shipping). It now builds an `Unproven` verdict whose reason says the probe has no window, so no surface declaration is read, and the shipped compositor observation table is empty. It prints the sRGB fallback. The `[out.icc]` argument no longer depends on a managed target: it writes the main display's profile bytes straight from the adapter, and the probe prints that profile's character as an observation of the monitor.

Real output on macos-build-host (macOS), `cargo run -q -p fotella-image --example display_probe`:

```text
adapter: macOS ColorSync
main display: display 1
sRGB fallback report:
  Display: sRGB fallback (macOS: display_probe has no window, so no surface declaration is read, and the shipped compositor observation table is empty)
  Display transform: CPU to sRGB (fallback: macOS: display_probe has no window, so no surface declaration is read, and the shipped compositor observation table is empty)
monitor profile character: transfer sampled, 1024 entries; sRGB primaries (D50 xy R 0.6484,0.3309 G 0.3212,0.5979 B 0.1559,0.0661)
sRGB built-in: transfer sRGB piecewise; sRGB primaries (D50 xy R 0.6484,0.3308 G 0.3212,0.5978 B 0.1559,0.0660)
linear [1.0, 0.0, 0.0] -> display [255, 0, 0]
linear [0.0, 1.0, 0.0] -> display [0, 255, 0]
linear [0.0, 0.0, 1.0] -> display [0, 0, 255]
linear [1.0, 1.0, 1.0] -> display [255, 255, 255]
linear [0.214, 0.214, 0.214] -> display [127, 127, 127]
linear [0.0331, 0.0331, 0.0331] -> display [51, 51, 51]
sRGB [255, 0, 0] -> display [255, 0, 0]
sRGB [0, 255, 0] -> display [0, 255, 0]
sRGB [0, 0, 255] -> display [0, 0, 255]
sRGB [255, 255, 255] -> display [255, 255, 255]
sRGB [128, 128, 128] -> display [128, 128, 128]
sRGB [64, 64, 64] -> display [64, 64, 64]
sRGB [200, 100, 50] -> display [200, 100, 50]
sRGB [30, 180, 220] -> display [30, 180, 220]
```

## Reproduce

```text
cargo test -p fotella-image --test display_transform -- --nocapture
cargo test -p fotella-ui the_display_path_follows -- --nocapture
cargo test -p fotella-ui a_refused_display_frame -- --nocapture
cargo test -p fotella-app --test display_e2e -- --ignored --nocapture
cargo run -p fotella-image --example display_probe -- target/spike/display.icc target/spike/patches/patches.png
cargo run -p fotella-app -- target/spike/patches --index target/spike/idx.sqlite --thumbs target/spike/thumbs --settings target/spike/settings.json --prefs target/spike/prefs.json --window 1400x900 --edit-script "open=0,perf,screenshot=target/spike/lightbox-managed.png"
cargo run -p fotella-image --example patch_readback -- target/spike/lightbox-managed.png 15000
cargo test --workspace
cargo clippy --workspace --all-targets
```
