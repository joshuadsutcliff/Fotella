# Increments 9 and 10: Independent Verification

Date: 2026-10-24

Scope: increment 9 at `4cd079a`, increment 10 at `a1b8938`, and the working tree described under “Measured tree.” I read both build reports, the increment sequencing ballot, the changed code, and the acceptance tests. I planted one new fault per increment, restored both files, ran the focused GPU and decoder tests, ran the full workspace, ran Clippy, and checked the version 1 files.

## Verdicts

### Increment 9: not met

The version 2 executor report passes its acceptance test and agrees with the device dispatch log on this Apple M4. The ballot still has an unsatisfied hard condition. `gallery::tests::the_display_path_follows_the_surface_and_the_monitor` injects a `CompositorObservation` whose record says `test: injected, not a measurement`, then asserts `Display: managed` for sRGB and Display P3 (`crates/fotella-ui/src/gallery.rs:5023-5057`). The ballot forbids any test fixture or report field from labeling a display node managed until retained post-compositor observation on wide-gamut hardware covers the live declaration. Increment 9 added a missing-GPU result to keep that test from arming the LUT, but the managed report label remains.

The shipped GPU parity claim holds. The declared same-device bit determinism claim is unproven because the parity test compares one GPU result with the CPU result and never compares two GPU results bit for bit. The application also has no version 2 preview screen, so its live preview report comes from the version 1 stack reconstruction rather than the instrumented GPU executor.

### Increment 10: not met

The TIFF acceptance slice holds from a governed 16-bit file decode through the native-depth tile source and the version 2 working frame. The wider one-contract and end-to-end claims are false:

- `DecodedSource::from_raw` has no caller outside its two unit tests. The RAW worker does not return the shared result contract in a production path.
- `SidecarEdits::export_v2` routes only TIFF through `decode_source_file_governed`. JPEG and PNG still use `decode_file_governed`, RGBA8, and `AssumedSrgb` (`crates/fotella-app/src/edits.rs:132-191`). A tagged JPEG or PNG can therefore lose its declared input colour in the application path, and a 16-bit PNG narrows to 8 bits.
- TIFF depth reaches the executor, then the current export writes 8-bit JPEG or PNG. Thumbnails and version 1 rendering also decode TIFF to RGBA8 and ignore its profile. The 16-bit and colour claim holds for the new contract path, not for the product end to end.
- `capture_still` produces a leased `CapturedStill` that the version 2 executor can render. It does not create a file, add a catalog asset, or record video provenance as an export colour record.
- The sequencing ballot required increment 10 to wait for increment 9 to be verified and committed. Increment 10 was built and committed before this review, so that gate was violated.

## Falsification results

### Increment 9

I changed the device dispatch log in `crates/fotella-gpu/src/lib.rs`, a different site from the builder's recorder faults and Hermes's copied-record mutations. A real saturation dispatch was logged as `white_balance` while execution and the backend record stayed unchanged.

The acceptance test failed with:

```text
the report says ["levels", "exposure", "contrast", "saturation"] ran on the GPU;
the device dispatched ["levels", "exposure", "contrast", "white_balance"]
```

The first sandboxed run could not see Metal. The same command outside the sandbox used `Apple M4 (Metal)` and reached the planted disagreement.

Restoration proof:

- Before Git blob: `bb28f644fc488530f0655ac1a3bd8b3a237428f9`
- After Git blob: `bb28f644fc488530f0655ac1a3bd8b3a237428f9`
- Before and after SHA-256: `9e2b42d159f3b2c9641b2553fb6639df47f22d060ae3ea727d67b5c3aeeb03d7`
- `git diff --quiet -- crates/fotella-gpu/src/lib.rs`: exit 0

The reverted acceptance suite then passed 2, failed 0.

### Increment 10

I narrowed the untagged U16 conversion in `convert_run`, after native samples had already entered the contract. The builder narrowed the `ImageRgb16` decode arm instead, so this attacked a separate stage.

The acceptance test failed with:

```text
executor: sample 0 = 0x2000 decoded to 0.014443844,
expected 0.014350239651263492
(an 8-bit path gives 0.014443843596092545)
```

Restoration proof:

- Before Git blob: `8269e97d972ee28a33f7cda298a4658982242baf`
- After Git blob: `8269e97d972ee28a33f7cda298a4658982242baf`
- Before and after SHA-256: `78b6386770588602a60bc644eaeeaf3a34f6f91d9ac6bd2d421b84f003fec915`
- `git diff --quiet -- crates/fotella-image/src/source.rs`: exit 0

The reverted acceptance test then passed 1, failed 0. It printed a worst depth error of `7.120e-9`, kept 96 same-high-byte pairs distinct in both paths, and produced Display P3 red as `[1.2251202, -0.042033516, -0.01965198]`.

## Increment 9 findings

### Executed versus reported

The version 2 path records successful GPU nodes only after `PixelAccelerator::run` returns (`crates/fotella-edit/src/render.rs:1108-1135`). A CPU node is appended after its CPU operation completes. Export adds its encode row only after the writer succeeds. The display handoff sets `GpuLut` only after LUT encoding succeeds and otherwise records the CPU branch and its reason (`crates/fotella-ui/src/display.rs:168-209`). UI rows come from `BackendRecord::rows`.

The acceptance rule compares GPU rows with `GpuContext`'s dispatch log. My dispatch-log fault proved this comparison sees a disagreement outside the report recorder. `BackendRecord::check` also rejects a GPU row on an undeclared backend, missing GPU memory, a GPU run under a CPU request, and every GPU or Auto CPU fallback without a reason (`crates/fotella-core/src/backend.rs:245-265`).

The guarantee has two scope limits:

- The acceptance test inserts a synthetic decode row even though its source is already an `Srgb8TileSource`.
- The application's current preview is version 1. `record_v1` rebuilds rows by walking the stack after rendering (`crates/fotella-edit/src/backend.rs:272-292`); those rows are not emitted by the byte kernels that ran.

For the exercised version 2 paths, every fallback had a reason. GPU request, CPU request, Auto, export, no-kernel nodes, geometry, display fallback, and two separated GPU runs all matched their branches.

### GPU parity, determinism, and Auto

Fresh release results on `Apple M4 (Metal)`:

- Ten pixel-kernel cases differed from their CPU references by 0 or 1 sRGB code. Scaled float error stayed below `1e-5`; alpha matched bit for bit.
- The ten-kernel chain differed by 0 codes and logged ten dispatches.
- Four display transforms over 4,388 pixels each differed by 0 or 1 code.
- The short-budget test refused 98,560 requested bytes under a 98,559-byte budget, dispatched nothing, and returned every lease.

The GPU determinism declaration says one device and driver return the same bits. No test runs the same GPU input twice and compares the float buffers. Parity holds; determinism remains unproven.

`Auto` calls `CostModel::predict` with pixel count, kernel count, transfer bytes in both directions, measured fixed cost, and per-pixel terms (`crates/fotella-core/src/backend.rs:281-344`). A fresh release run measured CPU faster at all six sampled sizes, and the shipped model predicted CPU at all six. The model's fixed cost is stale on this run: 9.12 ms shipped versus 1.15 ms freshly measured. It chose the same winner, so the policy predicts rather than assumes a GPU win.

### Sequencing-ballot conditions

| Condition | Result |
|---|---|
| Production may not arm a managed monitor LUT before retained observation | Holds. `COMPOSITOR_OBSERVATIONS` is empty and `arm` returns the live fallback reason. |
| A test fixture or report field may not label the display managed before retained observation | Fails. The gallery test injects a record labeled `not a measurement` and asserts managed report rows. |
| Display fallback reason must come verbatim from increment 8's verdict | Holds. `thumb_recorded` clones the target's reason, and the acceptance test compares it with the display report and LUT refusal. |
| Increment 9 must test an sRGB fallback in its own acceptance | Holds. The test uses the shipped empty observation table and a live nil-colour-space BGRA8Unorm declaration. |
| Increment 8 remains open | Holds in the build records. |
| Increment 10 waits for verified and committed increment 9 | Fails. Commit `a1b8938` landed before this independent review. |

## Increment 10 contract findings

`DecodedSource` is a coherent result type. It carries family, dimensions, orientation state, native bit depth, channels, alpha, input colour, pixels, optional preview, and diagnostics (`crates/fotella-image/src/source.rs:56-305`). Untagged rasters record the sRGB assumption, TIFF records the IFD 0 assumption, and RAW conversion records missing orientation, white balance, and matrices. The code defines `DiagnosticKind::Fallback`, but no current decoder path emits it because no current path falls back.

The governed TIFF contract keeps U16 samples and the parsed ICC profile. Both whole-frame conversion and tile conversion read those native values. The acceptance path proves native depth and colour through the executor. An unreadable ICC tag becomes a colour error, while catalog probing marks it refused.

Wide-gamut input stays extended through the tested matrix-shaper path. Display P3 red kept its above-one red channel and negative green and blue channels. A lookup-table input profile has no extended-range fixture, so that case remains unproven.

`Cargo.lock` gains only dependency edges for `fotella-video`. The edges point to internal crates and the already locked `thiserror 1.0.69`. TIFF is a feature on the pinned `image 0.25.10`; increment 10 adds no external package.

`VideoFrame` carries primaries, transfer, matrix coefficients, range, timestamp, and duration (`crates/fotella-video/src/frame.rs:35-135`, `272-279`). Capture follows those fields into linear Rec.709 without a clamp, keeps 10-bit distinctions, and reports its BT.709, unspecified-field, and chroma assumptions. The scene-light reading of BT.709 versus BT.1886 still needs a ruling.

The capture seam reaches the version 2 executor through `CapturedStill::tile_source`. Calling the result a still asset overstates it. The repo has no persistence, catalog registration, or provenance link for that captured frame.

## Lease findings

Increment 9 leases the exact requested wgpu buffer sizes before buffer creation. Pixel runs cover upload, storage, readback, and parameter buffers. LUT runs cover their GPU buffers, the CPU output frame, and the handoff's linear copy. The backend record labels requested bytes as measured and leased, while driver padding is estimated.

The lease claim has gaps:

- Driver padding is carried in `GpuMemory` but does not enter `MemoryGovernor::report` as a GPU padding estimate.
- Command buffers, bind groups, pipelines, and shader modules have no lease or estimate.
- Increment 9 creates no Fotella-owned wgpu texture. The iced atlas texture remains outside this accounting, as recorded during increment 8.

Increment 10 leases YUV plane bytes as `MemoryKind::Queue` before allocation and leases an external texture's caller-supplied requested bytes as `MemoryKind::Gpu` before wrapping it. `CapturedStill` leases `width * height * 16` bytes before its pixel vector. `FrameQueue` holds frames that already own those leases, enforces frame and leased-byte ceilings, and drains them under pressure. The `VecDeque` storage and queue bookkeeping are outside the governor.

## Measured tree and counts

The measured Git revision was `a1b89389edb42426961d50102063ad42aea5ce93`. Claude's crash-triage dispatch added uncommitted tracked edits and new files while this review ran, including panic-log code and tests. The full run therefore measures HEAD plus that dirty crash-triage work, not commit `a1b8938` alone.

- `cargo test --workspace --no-fail-fast`: exit 0, 601 passed, 0 failed, 4 ignored. `cargo test --workspace -- --list` listed 605 tests, which matches that split. The two passes above the committed increment 10 count are crash-triage tests.
- `cargo clippy --workspace --all-targets`: exit 0. The only notice was the existing future incompatibility warning for third-party `block v0.1.6`.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`: exit 0.

## What must land next

Increment 9 needs the fake managed-display report fixture removed or changed to assert fallback until a retained wide-gamut compositor observation exists. Add a repeated-run, bit-for-bit GPU determinism test. Route GPU padding through the governor's estimate report, state the unmeasured wgpu and iced allocations in the backend UI, and connect a version 2 preview to the application before calling GPU previews a live feature.

Increment 10 needs one production decode route for every contract family. RAW must enter `DecodedSource`; JPEG and PNG version 2 work must move to the contract under a render-version decision that preserves old stacks. Add a 16-bit or float output if “end to end” includes the saved file. A captured video frame needs a lossless file, catalog registration, source-video timestamp provenance, and an export colour record before it is a still asset. Lease or estimate the queue container, and settle the BT.709 scene-light versus BT.1886 reading.
