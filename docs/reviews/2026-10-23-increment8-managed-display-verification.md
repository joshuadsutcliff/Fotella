# Increment 8 Managed Display: Independent Verification

Date: 2026-10-23

Scope: uncommitted increment 8 work on HEAD `7906c354718df051926960dabdd03f92fc734bf2`. I read the plan, build report, changed code, tests, iced 0.14 and wgpu-hal 27.0.4 sources, and Apple’s `CAMetalLayer` and Metal pixel-format documentation. I ran the focused colour tests, forced fallback branches, planted and reverted a colour-stage defect, audited leases, checked the v1 files against HEAD, ran the full workspace with `--no-fail-fast`, and ran Clippy. I did not edit the build report, council ballot, increment 7 records, or retained source.

## Verdict

**Not met.** The CPU matrix-shaper transform matches an independent reference within one code value, and the acceptance patch set detects the old engine path. That proves the corrected CPU colour calculation for matrix-shaper profiles.

Increment 8 also requires OS profile adapters, iced and wgpu surface proof, an sRGB fallback on every unproven path, and a wide-gamut screenshot or instrument reading on each OS. The tree has one adapter, macOS ColorSync. Windows Color System and Linux colord are typed stubs. The physical compositor step has no observation. macOS still reports a managed path from a nil layer declaration despite the plan’s instruction to fall back on any unproven path.

The named acceptance test hard-codes the surface verdict and stops before iced, wgpu, Core Animation, or the screen. Grid thumbnails remain unmanaged. A lease refusal on the small preview or an effect tile silently shows untransformed sRGB bytes because those call sites discard the hand-off error. Lookup-table monitor profiles use the direct moxcms path that retains the reproduced negative-channel defect while the app reports them as managed.

`display_patch_set_matches_monitor_transform` is therefore **not met as an increment-level acceptance claim**. Its matrix-shaper fixture arm holds as a CPU transform test.

## Engine Defect Reproduction

The 57-code-value claim holds on the stated 36-patch set.

With the checked-in matrix-shaper stage, the Display P3 fixture produced:

```text
36 patches
worst error: 1 code value
mean error: 0.0185 code values
patch 34, linear Rec.709 [1.2249, -0.0421, -0.0196]
output:    [255, 0, 0]
reference: [255, 0, 0]
```

I then replaced `Stage::new` temporarily with the prior direct call to `Transform::from_working(profile)`. The same test produced:

```text
fixture Display P3: 36 patches, worst 57 and mean 0.9167 code values
patch 34 linear [1.2249, -0.0421, -0.0196]
got [255, 57, 40] reference [255, 0, 0]
```

moxcms 0.8.1 explains the result. Its one-parameter curve constructor sets `c = 0` and `d = 0`. `ParametricCurve::eval` returns `c * x + f` when `x < d`, so negative input becomes zero before the profile matrix. Applying Fotella’s Rec.709-to-monitor matrix first preserves the signed working coordinates until they reach monitor RGB, where clipping belongs.

The corrected fixture results were:

| Profile | Worst | Mean | Skipped control | Doubled-transfer control |
|---|---:|---:|---:|---:|
| sRGB | 1 | 0.0278 | 73 | 73 |
| Display P3 | 1 | 0.0185 | 117 | 85 |
| Wide gamma 2.2 | 1 | 0.0370 | 144 | 85 |
| Sampled Rec.709 curve | 0 | 0.0000 | 61 | 62 |

The broad defect statement needs one boundary. It affects transforms that feed negative working channels through moxcms before a non-identity matrix. It does not make every value or every target wrong. sRGB export is unaffected because its matrix is the working-space identity. Current lookup-table monitor profiles remain exposed because `Stage::Engine` still calls the direct path and reports `Display: managed`.

## Acceptance-Test Falsification

The planted direct-engine defect changed the SHA-256 of `crates/fotella-image/src/display.rs` from:

```text
4fba36d06995b9462253a0e56fb7d274fdab6ee29e1e2364fa9f8eae61ba02fe
```

to:

```text
e21196374919bc1394b0fcb941725bbd988c30bbdc8acbf373044da564109d6f
```

`display_patch_set_matches_fixture_profiles` failed with exit code 101 and this diagnostic:

```text
fixture Display P3: display transform off the reference by 57
```

After restoring the matrix stage, the test passed. The restored hashes are:

```text
4fba36d06995b9462253a0e56fb7d274fdab6ee29e1e2364fa9f8eae61ba02fe  crates/fotella-image/src/display.rs
ff0f940fc2f034095bfdcdcd5238b6256910c41fc7195b641d318c3a9a434a2b  crates/fotella-image/tests/display_transform.rs
```

Both match the pre-mutation values. No planted change remains.

The numeric comparison is sensitive to skipped and doubled transforms. It does not pass vacuously at the CPU transform layer. Vacuity remains around that layer:

- The live test sets `SurfacePassThrough::Proven("test: managed path under test")` itself. A broken or absent live surface probe does not fail this comparison.
- The live test is ignored off macOS. A workspace run can be green on Windows or Linux without an OS adapter or surface proof.
- The test calls `DisplayTransform::encode` directly. It does not exercise `Handoff`, iced’s image atlas, the wgpu surface, Core Animation, or emitted screen values.
- A macOS fallback cannot pass the live arm because the test requires `DisplayTarget::Managed`. The application can still skip the transform after that decision when a frame lease or engine call fails.
- The main lightbox frame records a hand-off error. The small preview and effect tiles call `h.thumb(d).0`, discard the error, and show the original sRGB bytes silently.
- The current monitor is sRGB-like. Its managed output differs from sRGB by one code value on one observed channel, equal to the test tolerance. The wide fixtures prevent the CPU test from collapsing to an sRGB identity, but the live arm supplies little discrimination.

## Compositor Step

### Proven

The probe source reads the `CAMetalLayer` reached from the live `NSView`, then reads `pixelFormat`, `colorspace`, `wantsExtendedDynamicRangeContent`, the window colour space, and `NSScreenNumber`.

The retained builder run artifacts contain this live declaration:

```text
Surface: WgpuObserverLayer@0x1059d5490 BGRA8Unorm,
layer colorspace nil (not colour-matched), EDR off,
window colorspace unnamed (ICC-based), display 1
```

That line is evidence from the builder’s earlier GUI session. I could not reproduce it in the independent process. My `display_probe` run returned:

```text
adapter: macOS ColorSync
main display: no active display at (0, 0)
Display: sRGB fallback (no active display at (0, 0))
```

The native capture route also failed before capture:

```text
capture-frames: ERROR: could not resolve a screen-capture device from avfoundation list_devices
```

The dependency sources support the earlier declaration. iced’s default `web-colors` feature sets `GAMMA_CORRECTION = false`, selects an `Rgba8Unorm` image atlas, and selects a non-sRGB surface format. wgpu-hal 27.0.4 sets the Metal layer’s pixel format and EDR flag during `configure`; it does not set `colorspace`.

Apple documents that Core Animation performs colour conversion when a `CAMetalLayer` colour space is present, and that nil means the rendered content is not colour-matched: [Apple CAMetalLayer colorspace](https://developer.apple.com/documentation/quartzcore/cametallayer/colorspace). Apple also documents that `_sRGB` Metal formats apply sRGB conversion while `BGRA8Unorm` is plain normalized storage: [Apple MTLPixelFormat](https://developer.apple.com/documentation/metal/mtlpixelformat).

The saved iced screenshot artifact contains the large patch interiors at the expected handed-off values, including green at `[1, 255, 0]`, dark grey at `[64, 64, 64]`, and the other listed patches unchanged. This proves what iced rendered into its screenshot texture for that historical run. It does not observe Core Animation after the layer.

### Assumption

No independent evidence records the values after Core Animation composites the layer or the values emitted by the monitor. A nil colour space plus Apple’s contract supports the claim that Core Animation performs no colour match. The end-to-end physical result remains unproven.

The closing step is a hardware run on a known wide-gamut display, such as a MacBook built-in Display P3 panel or a calibrated wide-gamut external monitor. Record the live layer declaration and both one-transform and double-transform patch predictions, then capture the window with:

```text
screencapture -x -o -l <window-id> shot.png
cargo run -p fotella-image --example patch_readback -- shot.png 15000
```

The local `screencapture` usage confirms `-x`, `-o`, and `-l<windowid>`. Inspect the capture’s embedded profile as well as its channel values. A colorimeter reading of the same patches is stronger because it includes the display hardware. The plan asks for this observation on each OS. A macOS run closes only the macOS path.

## Fallback Paths Executed

| Path | Observed report | Ruling |
|---|---|---|
| Current macOS process with no active display | `Display: sRGB fallback (no active display at (0, 0))` | Executed through `platform_source`; holds |
| Forced adapter returns no profile | `Display: sRGB fallback (the system returned no colour profile for display 77)` | Executed through `resolve_display`; holds |
| Unreadable surface declaration | `Display: sRGB fallback (surface declaration unreadable: no layer)` | Executed through the gallery state test; holds |
| Declared sRGB layer | `Display: sRGB fallback (the surface is colour-matched or not an 8-bit unorm layer (...))` | Executed through the gallery state test; holds |
| Windows typed stub | `Display: sRGB fallback (no display profile adapter for Windows (Windows Color System is not implemented))` | Executed on macOS by constructing the same stub; report holds |
| Linux typed stub | `Display: sRGB fallback (no display profile adapter for Linux (colord is not implemented))` | Executed on macOS by constructing the same stub; report holds |

The actual Windows and Linux `cfg` selections, platform profile APIs, live surfaces, and compositors were not executed. This machine has only the `aarch64-apple-darwin` Rust target installed. Those paths remain unproven and unbuilt as adapters.

## Lease and V1 Findings

The new CPU pixel allocations use the increment 7 governor:

| Allocation | Observed accounting at 300 by 200 |
|---|---:|
| RGBA8 display frame | 240,000 bytes, held until `DisplayFrame` drops |
| Two 16-row RGB f32 scratch buffers | 115,200 bytes, returned after encode |
| Linear RGBA f32 copy in `encode_srgb8` | 960,000 bytes, returned before the call returns |
| Peak for `encode_srgb8` | 1,315,200 bytes |

The focused lease test passed. A 239,999-byte governor refused the 240,000-byte frame request with:

```text
display frame: memory request of 240000 bytes with 0 bytes active exceeds the 239999 byte budget
```

The refusal left zero active leases. The frame and row buffers have debug capacity checks against their lease. The test infers the linear copy from the governor peak; it does not inspect that vector’s capacity directly.

`Bytes::from_owner(frame)` retains the `DisplayFrame`, so its CPU pixel lease follows the bytes into iced. The same hand-off is used for the lightbox stage, small preview, and effect tiles. Grid thumbnails remain on the old ungoverned byte path and are not colour-transformed.

The moxcms state has a typed `ColourTransformTables` estimate of 65,536 bytes and no lease. Nothing calls `table_estimate`, so the application’s memory report never includes it. The claim that the estimate exists holds. The claim that it is reported at runtime is wrong.

iced’s GPU atlas copy remains unleased. The version 1 renderer’s source RGBA8 remains outside the governor, as documented in increment 7. I found no new Fotella-owned display frame, row scratch, or linear copy that allocates before its lease.

The v1 check passed:

```text
git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs
exit 0
```

`crates/fotella-edit/tests/render_version.rs` retained SHA-256:

```text
df5f74dec59858dc9b894f0fe87841592d13d143f7c516c436f454d799c6f62f
```

No v1 golden or `render_version.rs` change is present.

## Workspace Results

`cargo test --workspace --no-fail-fast` ran every target. Top-level counts were:

```text
555 passed
3 failed
3 ignored
```

The failures were:

1. `display_patch_set_matches_monitor_transform`: ColorSync found no active display in this process. This is the increment 8 live-arm failure.
2. `carried_metadata_bomb_stays_within_budget`: its child test passed, then `/usr/bin/time -l` exited unsuccessfully because sandboxed `sysctl kern.clockrate` was denied.
3. `hundred_megapixel_image_stays_within_budget`: its 100 MP child passed with a 577,003,584-byte governed peak, then the same `sysctl` denial failed the parent harness.

The raw sum of every `test result` line is 557 passed because the two increment 7 child-process summaries are printed inside their parent failures. Excluding those nested summaries gives the 555 top-level count above. The builder’s 558 passed, zero failed, three ignored result was not reproduced in this verifier process.

`cargo clippy --workspace --all-targets` exited 0 with no Clippy diagnostic. Cargo printed its existing future-incompatibility warning for `block v0.1.6`.

## Required Before Increment 9

1. Run and retain the wide-gamut macOS compositor measurement. Until it passes, macOS must report sRGB fallback because the plan says every unproven presentation path falls back.
2. Add Windows Color System and Linux colord profile adapters, then prove each platform’s iced and wgpu surface declaration and compositor with the same patch method. An explicit plan amendment may defer those platforms while keeping their paths labelled fallback.
3. Add an end-to-end acceptance arm that consumes the live surface verdict, uses the application hand-off, and verifies the renderer output. Keep the hardware compositor observation as a separate recorded gate. Remove the hard-coded `SurfacePassThrough::Proven` from the live acceptance claim.
4. Refuse managed status for lookup-table monitor profiles until their negative-channel path matches an independent reference, or replace the direct engine transform with a correct extended-range route.
5. Propagate transform failures from the small preview and effect tiles into the backend report. Add a forced lease-refusal test for each hand-off path. Bring grid thumbnails through the display transform or state a narrower product scope in the plan.
6. Feed the 64 KiB transform estimate into the application memory report. Keep the GPU atlas copy labelled unleased.
7. Record a green full-workspace run in an environment with the required display and process-inspection permissions. Keep the live hardware test separate from headless unit coverage so absence of a display is explicit rather than mistaken for colour correctness.

Increment 9 must not start while the compositor path is labelled managed from documentation alone. The matrix-shaper fix can land as part of increment 8, with the remaining display paths held in sRGB fallback until their evidence exists.
