# Increments 9 and 10: Independent Verification, Round 2

Date: 2026-10-24

Scope: the uncommitted correction tree on `a1b89389edb42426961d50102063ad42aea5ce93`. The crash-triage changes in `crates/fotella-core/src/panic_log.rs`, their wiring, and `docs/build-reports/2026-10-24-fotella-crash-triage.md` were excluded from this review.

## Verdicts

### Increment 9: not met

The correction closes the managed-label fixture breach. It adds a direct GPU-against-GPU repeatability test and labels the live preview report as a version 1 reconstruction. The increment still does not deliver GPU previews in the application. No screen renders a version 2 interactive plan through the instrumented executor. The only version 2 GPU preview paths are executor and test paths.

Memory accounting also remains incomplete. GPU padding is outside the governor estimate, and the report identifies wgpu object memory as unmeasured. These gaps leave the increment's application-preview and bounded-memory claims unmet.

### Increment 10: not met

The JPEG, PNG and TIFF version 2 application export route now enters the shared decoder contract. Native 16-bit PNG samples reach the executor, and embedded input profiles drive the conversion. The RAW contract has a non-test library entry, `IsolatedRawDecoder::decode_source`, but no application path calls it. RAW thumbnails, previews and exports do not exist. The hard sequencing gate also remains historically violated because increment 10 proceeded before increment 9 was verified and committed.

## Managed-label finding

The current tree closes the reported breach.

`CompositorObservation` lives in the private `retained` module in `crates/fotella-image/src/display.rs`. Its fields are private: the observation key, wide-gamut profile, capture path, capture SHA-256, date and record path. It has no public constructor and no `Default`. The shipped `COMPOSITOR_OBSERVATIONS` slice is empty. Two compile-fail doctests check that an external caller cannot construct or default the type.

The consuming path retains the evidence token:

- `SurfaceDeclaration::observed` can return only a reference from `COMPOSITOR_OBSERVATIONS`.
- `verdict` produces `SurfacePassThrough::Proven(&'static CompositorObservation)` only from that lookup.
- `resolve` is the only caller of private `DisplayTransform::presented`, and it passes that retained reference into `DisplayTarget::Managed`.
- `DisplayTransform::for_profile` creates `DisplayTarget::Profile`. Both the UI display arm and the GPU lookup-table arm refuse that target.

No existing safe Rust fixture, report field or public code path can produce a managed label without a table entry. A unit test placed inside the private `retained` module could construct the private value, and a source edit could add a false table row. The current fixtures cannot do either without changing production source. Arbitration matches the observation key. It does not open the capture or recompute its digest at runtime, so the retention claim depends on review of the private table entry.

`gallery::tests::the_display_path_follows_the_surface_and_the_monitor` now verifies fallback labels for the empty table. It identifies `(PLATFORM, 80)` as the key a retained observation would have to match. The test does not fabricate an observation and does not assert a managed label. A genuine matching table entry would make `observed` return `Some`, change the verdict to `Proven`, and send `resolve` through the managed arm.

## Determinism and preview provenance

The same-device determinism claim now has a direct comparison. `gpu_runs_repeat_bit_for_bit_on_one_device` runs ten individual kernels and the ten-kernel chain three times from one 613 by 409 source, then compares every output `f32` bit. It also runs each of four display lookup-table targets three times and compares their bytes. The test passed on the Apple M4 Metal device used for this review. The evidence covers one device, driver and process. Cross-device, cross-driver and cross-process determinism remain unproven, and the build report says so.

Preview provenance is now plain. `BackendRecord` carries `Provenance::Executed` or `Provenance::RebuiltFromV1Stack`. `record_v1` sets the latter, and `rows()` emits a lead row stating that the byte renderer ran without version 2 executor records. The increment 9 report says the live Backends preview rows come from reconstruction of the version 1 stack. Version 2 acceptance rows come from the instrumented executor.

## Production routing

### RAW

`IsolatedRawDecoder::decode_source` is production library code. It calls `decode_leased_with_report`, wraps the leased frame with `DecodedSource::from_raw`, and returns the shared contract with the worker report. `DecodedSource::raw_frame` exposes the retained frame to RAW plan and develop code.

The stronger production-routing claim is false. Repository search finds no non-test caller of `IsolatedRawDecoder::decode_source`. The real-DNG tests call it only when `FOTELLA_RAW_DNG` is set. No application screen, thumbnail path or export path decodes RAW. The updated build report states this accurately.

### JPEG, PNG, TIFF and export depth

`SidecarEdits::export_v2` now calls `decode_source_file_governed` for every supported JPEG, PNG and TIFF source, uses the contract's tile source, and passes the decoded colour record into export. The removed branch no longer turns JPEG and PNG into RGBA8 before the executor.

Native `u16` samples are normalized from their full 16-bit values in the contract conversion. The application test `png_exports_keep_sixteen_bits_and_their_declared_profile` distinguishes the native render from an 8-bit truncation and passed. Its tagged PNG arm also proves that the declared profile changes the rendered pixels. JPEG shares the same `decode_inner` ICC extraction and application export route. There is no tagged-JPEG application fixture, so that route is established by common production code rather than a direct application test.

No new input narrowing appears before the executor. No output descriptor is newly mislabelled. Every saved JPEG or PNG still narrows to 8-bit sRGB at the export boundary and embeds Fotella's sRGB profile. The export `ColourRecord` separately records the measured source profile and the sRGB output profile. The updated report now limits the native-depth guarantee to file decode through the executor's working frame. It says saved exports, version 1 renders, thumbnails and lightbox previews remain 8-bit.

## `capture_still` wording

The report now describes the result precisely. `capture_still` returns a leased `CapturedStill` containing a renderable linear image, timing, source video colour and diagnostics. It writes no file, creates no catalog asset, retains no durable source-video provenance and creates no export colour record. The report states, "Calling it a still asset would overstate it." This wording holds.

## Falsification results

### Increment 9

I planted a defect in a production site that the prior review, builder report and Hermes falsifications did not use: the fallback report arm in `crates/fotella-image/src/display.rs`. The defect changed the fallback label to a managed label without an observation.

`cargo test -p fotella-ui the_display_path_follows_the_surface_and_the_monitor -- --nocapture --test-threads=1` failed with exit 101 at the assertion that an unobserved surface reports sRGB fallback. After restoring the file, the same command passed with 1 passed and 0 failed.

- Git blob before and after: `2258abd173893b5ea6972f1c0b616f475b21b76c`
- SHA-256 before and after: `7ff3914f5ee3cabf0ad3d951b60a08fce70cc4acd60274a6dbb8921fedca0544`
- Residual planted marker search: none

### Increment 10

I planted a defect in `crates/fotella-app/src/edits.rs`, another production site outside the earlier falsifications. The defect sent the contract-decoded version 2 export through a second RGBA8 decode and `Srgb8TileSource`, inserting an 8-bit detour.

`cargo test -p fotella-app png_exports_keep_sixteen_bits_and_their_declared_profile -- --nocapture --test-threads=1` failed with exit 101 because the export no longer equalled the native 16-bit render. After restoring the file, the same command passed with 1 passed and 0 failed.

- Git blob before and after: `74153d84dc7b721e684122c85c340e5e159ed53b`
- SHA-256 before and after: `c3c6938f43a5535b8c5d4e6ee9616bd06252cb5413f6909ce8a4d6185fe50aa0`
- Residual planted marker search: none

## Measured commands and counts

Measured revision: `a1b89389edb42426961d50102063ad42aea5ce93`, plus the uncommitted correction tree and the excluded crash-triage additions.

- `cargo test --workspace --no-fail-fast`: exit 0, 608 passed, 0 failed, 4 ignored.
- `cargo test --workspace -- --list` and the ignored listing: 612 total tests, comprising the 608 run tests and 4 ignored tests.
- `cargo clippy --workspace --all-targets`: exit 0, 0 Fotella warnings and 0 errors. Rust emitted the existing future-incompatibility notice for third-party `block v0.1.6`.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`: exit 0.

The first sandboxed workspace run could not access Metal, the live display or required macOS `sysctl` data. The counts above come from the unrestricted rerun on the host.

## What remains unmet

Increment 9 still lacks an application screen that renders a version 2 interactive preview through `execute_plan_with` and the app GPU device. GPU padding and wgpu object memory remain outside complete governor accounting.

Increment 10 still lacks an application RAW route that calls `IsolatedRawDecoder::decode_source`. The required increment 9 commit gate was not met before increment 10 work began. Saved output remains 8-bit sRGB by declared scope. Direct application coverage for a tagged JPEG is absent, although JPEG follows the same contract route as the passing tagged-PNG case.
