# Increment 8 Managed Display: Independent Verification, Round 2

Date: 2026-10-23

Scope: uncommitted increment 8 work on HEAD `7906c354718df051926960dabdd03f92fc734bf2`. I read the revised build report, the float and RAW pipeline plan, the changed display and gallery code, and the acceptance tests. I ran each repaired branch, the ignored native end-to-end test on the macOS window server, a fresh falsification, the full workspace, Clippy, and the v1 diff check. I did not edit the build report, the first review, the council ballot, increment 7 records, or retained source.

## Verdict

**Not met.** The shipped application now follows the honesty rule on macOS. Its live `BGRA8Unorm` layer has no recorded compositor observation, so the application selects the sRGB fallback and says that the compositor step is unmeasured. The named test launches the shipped binary, reads the live layer, reads the final report, and checks the bytes iced wrote into its screenshot texture. It passed on that fallback path and failed under a fresh surface-classification defect.

The increment-level claim still requires a managed SDR path supported by an on-screen observation, the named OS adapters, and proof on each platform. No production platform can select managed status because the shipped observation table is empty. Windows and Linux remain stubs. Grid thumbnails still bypass the transform. The end-to-end screenshot stops before Core Animation and the panel, and the test is ignored in the default workspace run.

The revised tree fixes findings 1, 2, 3, and 4 for the shipped application. Finding 5 remains true with honest reporting. Finding 6 remains true with a reachable fallback policy.

## Six Findings Rechecked

### 1. Nil macOS layer reported as managed

**Refuted for the shipped application. One diagnostic-tool label remains wrong under the strict rule.**

The production decision is made in three places:

- `crates/fotella-ui/src/surface.rs:36-39` ships `COMPOSITOR_OBSERVATIONS` empty.
- `crates/fotella-ui/src/display.rs:65-84` returns `SurfacePassThrough::Proven` only when the declaration passes bytes through and `observed_by` finds a matching recorded observation. A nil layer without that record becomes `Unproven` and names the compositor step.
- `crates/fotella-app/src/main.rs:243-251` gives the shipped table to `DisplayRuntime`. The application has no alternate production table.

I ran:

```text
cargo test -p fotella-app --test display_e2e -- --ignored --nocapture
```

The live application reported:

```text
Surface: WgpuObserverLayer@0x... BGRA8Unorm, layer colorspace nil (not colour-matched), EDR off,
window colorspace unnamed (ICC-based), display 1
Display: sRGB fallback (macOS: the compositor step is unmeasured: ...)
```

The fallback is reachable on the platform under test. This run did not rely on a constructed declaration.

`crates/fotella-image/examples/display_probe.rs:32-43` remains a semantic residual. It constructs `SurfacePassThrough::Proven` without a window or observation, then prints `Display: managed` under the heading `CPU transform prediction, not a presentation claim`. The heading prevents the example from being an application presentation claim. The managed label itself is not defensible under a rule that applies to every managed label. It should say `monitor-profile transform prediction` and avoid the presentation report string.

### 2. Acceptance test hard-coded the surface verdict and stopped before iced and wgpu

**Refuted through the wgpu surface input. The compositor and panel remain outside the test.**

`crates/fotella-app/tests/display_e2e.rs:107-124` launches the shipped binary. Lines 126-182 read the live layer declaration and final display rows. Lines 184-225 inspect two iced screenshots and require six large patches to match the reported target while rejecting the other target where it differs.

The live run passed:

```text
test display_patch_set_matches_monitor_transform ... ok
test result: ok. 1 passed; 0 failed; 0 ignored
```

The second screenshot contained the fallback green `[0, 255, 0]` across 19,917 pixels and zero pixels of the monitor-profile prediction `[1, 255, 0]`. The other five checked patches also cleared the 15,000-pixel threshold.

`crates/fotella-app/tests/display_e2e.rs:21-24` states the remaining boundary correctly. The screenshot reads the texture iced supplies to the surface. It does not observe Core Animation after the layer or emitted light. Lines 88-90 also mark the test ignored, so `cargo test --workspace` does not execute the named acceptance test.

### 3. Lease refusal silently showed untransformed bytes

**Refuted.**

`crates/fotella-ui/src/display.rs:95-110` makes `Handoff::thumb` return `Result<Thumb, String>` and has no raw-byte substitute. `crates/fotella-ui/src/gallery.rs:1735-1771` turns a refused stage into an error, omits a refused small preview, filters out refused effect tiles, and records every reason.

I ran `a_refused_display_frame_is_reported_and_not_shown`. With a one-byte governor, the observed report named three refusals:

```text
stage: memory request of 64 bytes
small preview: memory request of 112 bytes
effect tile Sharpen: memory request of 80 bytes
```

The test observed no small preview, no effect tile, a stage refusal, and a settled governor. The deciding assertions are at `crates/fotella-ui/src/gallery.rs:6824-6874`.

### 4. Lookup-table monitor profiles used the defective direct engine path

**Refuted.**

`crates/fotella-image/src/display.rs:279-293` rejects every profile that cannot supply matrix-shaper tags. `DisplayTransform::managed` at lines 383-395 cannot construct a managed target after that refusal. `resolve` at lines 608-635 converts the error into a platform-named sRGB fallback.

I ran `a_lookup_table_monitor_profile_falls_back_with_its_reason`. The fixture retained its lookup tables through encode and parse. The observed report was:

```text
Display: sRGB fallback (macOS: the colour profile of display 5 is unusable: unsupported ICC profile:
the profile is not an RGB matrix-shaper ...)
```

No LUT profile reaches the former direct managed engine path.

### 5. Grid thumbnails were unmanaged

**Confirmed. The report now says so.**

`crates/fotella-ui/src/gallery.rs:3867-3873` loads grid results with `to_thumb`. That function at lines 4772-4777 wraps the decoded sRGB bytes directly in an iced handle. It has no display hand-off. `crates/fotella-ui/src/display.rs:208-216` reports either that the grid bytes equal the sRGB fallback or that they are unmanaged under a managed target.

The gallery state test printed:

```text
Grid thumbnails: sRGB bytes, the same as the sRGB fallback (they do not pass through the display transform)
```

The native end-to-end run printed the same row. The current production fallback makes those bytes correct for the selected fallback. A future managed lightbox path would leave the grid unmanaged.

### 6. Windows and Linux were typed stubs

**Confirmed. Their fallback behavior holds in the shared selector. Their target builds remain unproven.**

`crates/fotella-image/src/display.rs:133-164` selects `Unsupported` for Windows Color System and colord. Lines 185-203 return the typed error from every adapter method. `resolve` at lines 613-625 gives the missing adapter priority and includes an unreadable-surface reason when present.

I ran `an_unsupported_platform_reports_the_srgb_fallback_and_why`. It observed:

```text
windows: Display: sRGB fallback (Windows: no display profile adapter
(Windows Color System is not implemented on Windows))
linux: Display: sRGB fallback (Linux: no display profile adapter
(colord is not implemented on Linux))
```

The second arm for each platform also named the missing surface probe. This machine has only `aarch64-apple-darwin` installed, so neither platform-specific build, window surface, nor compositor ran.

## Honesty Rule

The shipped macOS application proves these facts:

- ColorSync supplies display 1 and a 3,372-byte matrix-shaper profile with sRGB primaries and sampled transfer curves.
- The live iced and wgpu layer is `BGRA8Unorm`, has a nil colour space, and has EDR off.
- The shipped observation table is empty, so the application selects the sRGB fallback.
- The fallback bytes reach iced's screenshot texture unchanged for the checked patches.
- A managed transform can produce monitor-profile bytes in CPU tests and in an injected positive control.

The tree still assumes that any future `CompositorObservation` entry represents a valid retained measurement. The type stores a platform, pixel format, and free-form record string. It cannot check that the artifact exists, used a wide-gamut display, separated one transform from two, or measured the stated OS compositor. Windows and Linux behavior is inferred from shared stub code because those builds did not run.

A presentation label of `Display: managed` is not defensible without an on-screen observation. A layer declaration and Apple documentation support a hypothesis about Core Animation. They do not observe its output. Production follows this rule now because the observation table is empty. The `display_probe` example should stop printing the presentation label from its assumed verdict.

## Fresh Acceptance-Test Falsification

I planted a defect in a new surface stage, `SurfaceDeclaration::passes_bytes_through` at `crates/fotella-ui/src/surface.rs:85-89`. The mutation removed live `BGRA8Unorm` value 80 from the accepted 8-bit formats. This location is distinct from the earlier direct colour-engine mutation, the earlier `verdict` mutation, and the hand-off skip.

Hashes:

```text
before  273d3daae447ba47e407d895c5bffc1a9c6ba99ebe109932ce1b1ad07439fbaa
planted 9e630cecedabb61ae01be6e595a6fff98e0144bb448c09c00bf8b59498cea444
```

The live test failed with exit code 101 at `crates/fotella-app/tests/display_e2e.rs:176`:

```text
with no measurement the reason must name the compositor step: Display: sRGB fallback
(macOS: the surface is colour-matched or not an 8-bit unorm layer (... BGRA8Unorm,
layer colorspace nil ...))
```

After the inverse patch:

```text
273d3daae447ba47e407d895c5bffc1a9c6ba99ebe109932ce1b1ad07439fbaa  crates/fotella-ui/src/surface.rs
71035e2555786f875ae6ea144c6a20beb6ffb1f6eb041143fb1e500ce584cb40  crates/fotella-app/tests/display_e2e.rs
```

The surface hash matches the pre-mutation value, the acceptance-test file never changed, the stale mutation pattern was absent, and the same ignored end-to-end test passed after restoration. No temporary defect remains.

## Workspace and Clippy

I ran `cargo test --workspace --no-fail-fast` outside the restricted sandbox so the existing macOS RSS harness could call its system tools. The completed log contained 58 top-level result lines:

```text
561 passed
0 failed
4 ignored
```

The four ignored tests were `thumb_bench`, the named display end-to-end test, `unported_v2_op_returns_not_in_render_version`, and `measure_isolation_cost`. I ran the display test separately with `--ignored`; it passed before falsification and after restoration.

`cargo clippy --workspace --all-targets` exited 0. It produced zero Clippy lints and zero errors. Cargo printed one existing future-incompatibility warning for `block v0.1.6`.

## V1 Finding

This command exited 0:

```text
git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs
```

`crates/fotella-edit/tests/render_version.rs` retained SHA-256:

```text
df5f74dec59858dc9b894f0fe87841592d13d143f7c516c436f454d799c6f62f
```

No v1 golden or render-version file changed.

## Required Before Increment 9

1. Record the macOS compositor result on a display whose profile differs materially from sRGB. Add a candidate local `CompositorObservation` for the live pixel format, print both the monitor-transform and double-transform predictions, run the shipped patch window, capture that window after Core Animation, read the patch values and embedded profile, and retain the evidence. Add the observation table entry only after the values match one transform and reject two. A colorimeter reading covers the panel as well.
2. Replace the `display_probe` presentation string with prediction-only wording. It must not print `Display: managed` from a fabricated `Proven` verdict.
3. Implement and run the Windows Color System and Linux colord adapters, the platform surface probes, and the same compositor measurement on those systems. A ratified plan amendment may defer a platform while keeping its fallback. The current plan requires the three OS paths.
4. Route grid thumbnails through the active display hand-off before any production managed path can turn on. An amended scope could exclude the grid, but the current display claim has no such boundary.
5. Retain LUT profiles in the named sRGB fallback until an extended-range table path matches an independent LUT reference. The current refusal is honest and does not require the defective engine path to ship.
6. Keep the named native test as a recorded hardware gate. A default workspace pass cannot stand in for it because the test is ignored and stops before the compositor.

The exact macOS closing step is out of reach here. The attached display profile has sRGB primaries, and the live monitor transform differs from the fallback on the checked set by only one green code value. This machine has no known wide-gamut panel attached. Windows and Linux hardware are also outside this host. Increment 9 must wait for those records or for Josh to ratify a narrower platform and surface scope.
