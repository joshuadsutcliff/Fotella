# Increment 9 GPU previews and per-operation backend report, 2026-10-23

Plan row 9: "GPU previews and per-operation report: pixel-local ops first, display LUT, actual fallback reasons." Acceptance test: `backend_report_matches_executed_nodes`.

Claude Code built this increment alone, from HEAD 39c7548, on macos-build-host (macOS, Darwin 27.0.0, Apple M4). A second agent verifies it.

The increment started under the increment sequencing ballot (`docs/reviews/2026-10-23-council-ballot-increment-sequencing.md`), both members voting (a). Increment 8 stays open. The increment 8 build report's gate sentence now records that outcome (its "Status" section and the first bullet of "For increments 9 and 10"); nothing else in that file changed.

## Result

Every render node declares its backends, precision, tiling and halo, scratch and determinism class. The executor appends one record per node it runs, naming the backend that ran it and, under a GPU or Automatic request, why any node ran on the CPU. The settings panel's Backends section and the `perf` script verb print those records. No row comes from a table compiled into the UI.

GPU kernels exist for five pixel-local tone operations: Levels, Exposure, Contrast, White balance and Saturation. They run on wgpu 27 (Metal on this machine) in version 2 interactive previews, within one 8-bit code of the CPU reference. The display transform has a GPU lookup-table stage. It arms only from a managed display target, so under increment 8's verdict, an sRGB fallback everywhere, it refuses with that verdict's reason and the CPU encodes the frame.

What this does not deliver, stated plainly:

- The app's Edit screen previews version 1 stacks, which run only on the CPU and always will. The GPU preview path is reachable through the version 2 executor (`execute_plan_with` on an interactive plan) and is exercised by the tests, but no screen in the app renders a version 2 preview yet. In the running app every preview row is CPU, with the reason `render version 1 is the frozen byte path and runs only on the CPU`.
- On this machine a GPU run costs about 9 ms before any pixel moves, so `Automatic` predicts a CPU win at every size measured, up to 2048 x 2048 with eight kernels, and the measurements agree. `Automatic` therefore runs everything on the CPU here and says why on every row.
- Sharpen, the blur family, the other pixel-local tone and colour operations, geometry, Retouch and Text have no GPU kernel. Each says so in its row.
- The display lookup table has never armed in this increment. No production path, test or fixture builds a managed verdict. (As first written this sentence was false: increment 8's gallery test injected an observation and asserted `Display: managed`. See "Corrections, 2026-10-24".)
- The Backends section's preview rows in the running app do not come from the instrumented executor. The app has no version 2 preview screen, so its preview record is rebuilt from the version 1 stack after the byte renderer ran (`record_v1`), and the panel now says so in the record's first row.
- Windows and Linux were not compiled (only `aarch64-apple-darwin` is installed).

## Corrections, 2026-10-24

Codex's independent review (`docs/reviews/2026-10-24-increments-9-and-10-verification.md`) ruled this increment not met. These are the corrections, made in place in this report and in the code.

### A managed label is unreachable from a fixture

The breach: `gallery::tests::the_display_path_follows_the_surface_and_the_monitor` built a `CompositorObservation` with the record `test: injected, not a measurement`, passed it through `DisplayConfig.compositor`, and asserted `Display: managed` for sRGB and Display P3. Two more doors stood open: `SurfacePassThrough::Proven(String)` took any string (three fotella-image tests built it, one reaching `DisplayTarget::Managed`), and `DisplayTransform::managed(display, profile)` was public, so any fixture transform reported `Display: managed` if asked.

What changed:

| Before | Now |
|---|---|
| `CompositorObservation` in `fotella-ui::surface`, public fields | In `fotella_image::display`, inside a private module. Fields private (key, wide-gamut profile, retained capture path, capture SHA-256, date, record), no constructor, no `Default`. The only instances are entries in `COMPOSITOR_OBSERVATIONS` written in that module, which is empty |
| `DisplayConfig.compositor: Vec<CompositorObservation>` | Removed. The verdict reads the retained table only |
| `SurfacePassThrough::Proven(String)` | `Proven { observation: &'static CompositorObservation, declaration }`. The reference can only come from the table |
| `DisplayTarget::Managed { display, profile }` | Also holds the `&'static CompositorObservation` |
| `DisplayTransform::managed` public | Private (`presented`), called only by `resolve` for a `Proven` verdict |
| Fixture and kernel transforms used `managed` | `DisplayTransform::for_profile`, target `DisplayTarget::Profile`. Its report reads `Display: no display verdict (a transform to <profile> for checks only)`. Both the UI's `arm` and `ArmedDisplayLut::arm` refuse it |

Two `compile_fail` doctests on `CompositorObservation` run in the suite: field syntax and `Default::default()` both fail to compile outside the module. That is the proof that a fixture cannot satisfy the gate.

The tests that proved the managed path now prove the gate without a managed label:

- `only_a_retained_observation_can_prove_the_surface` (fotella-image): the table is empty, `covering(ObservationKey { platform: PLATFORM, pixel_format: 80 })` is `None`, and any future entry must name a capture under `docs/measurements/`, a 64-character digest and a profile other than sRGB.
- `only_a_recorded_measurement_covers_a_declaration` (fotella-ui): the matching rule is checked on keys, which are not evidence. A key covers only its own platform and pixel format, and never a declared colour space.
- `the_display_path_follows_the_surface_and_the_monitor` (gallery): no injection. Every row is a fallback. An unmatched surface names the unmeasured compositor step, a declared colour space names the match, the tracked display follows moves to display 2 and back and re-resolves on each crossing, and no row contains `managed (`. The test states the one change that would flip the verdict: a retained entry with key `(PLATFORM, 80)`.
- `moving_to_another_monitor_reloads_its_profile` (fotella-image): the tracker follows displays under an unproven verdict, and the profile the managed path would load for the tracked display is checked through `profile_transform`, the step `resolve` uses.
- `the_display_lut_refuses_a_profile_transform` (fotella-gpu): a fixture Display P3 transform is refused with `PROFILE_TRANSFORM_IS_NOT_A_DISPLAY`, nothing dispatched, governor settled.

The fallback reason strings are byte-identical to before; the acceptance test and the display end-to-end test compare them verbatim. `cargo test -p fotella-app --test display_e2e -- --ignored --nocapture` ran on macos-build-host's display on 2026-10-24 and passed (1 passed), with the same fallback rows as increment 8 and `patch 1: [0, 255, 0] 19917 px; the other target's [1, 255, 0] 0 px`.

The cost of the gate: no test can build `Proven`, so `resolve`'s proven arm, `DisplayTransform::presented`, and the adapter-missing branch that omits a surface reason (`{platform}: {missing}`) have no test coverage. They run for the first time when a retained observation is entered. The profile step that arm calls (`profile_transform`) is tested directly.

### Same-device determinism, now measured

`gpu_runs_repeat_bit_for_bit_on_one_device` (`crates/fotella-gpu/tests/parity.rs`) runs each of the ten kernel cases and the ten-kernel chain three times from the same 613 x 409 source, and the lookup table three times on each of the four targets, and requires runs two and three to equal run one bit for bit. Output on this machine:

```text
adapter: Apple M4 (Metal)
Exposure { stops: 1.5 }: 3 runs, 1002868 floats each, bit-identical
...
Levels { black: -0.1, white: 2.0 }: 3 runs, 1002868 floats each, bit-identical
chain of 10: 3 runs, 1002868 floats each, bit-identical
sRGB fallback target: 3 LUT runs, 17552 bytes each, identical
fixture Display P3: 3 LUT runs, 17552 bytes each, identical
fixture wide gamma 2.2: 3 LUT runs, 17552 bytes each, identical
fixture sampled Rec. 709 curve: 3 LUT runs, 17552 bytes each, identical
```

All eleven pixel cases and all four LUT targets repeated exactly. This is one device and one driver in one process; it says nothing about another device, another driver version, or runs in separate processes.

### Where the app's preview rows come from

`BackendRecord` now carries a `provenance`: `Executed` (the default, appended by the executor as nodes run) or `RebuiltFromV1Stack`. `record_v1` sets the second, and the gallery's preview record and the app's version 1 export record keep it. `rows()` then leads with:

```text
Rows below: render version 1, rebuilt from the stack after the byte renderer ran; the byte kernels emit no record and the version 2 executor did not run
```

The acceptance test's version 2 records are `Executed`. The rows in the running app's Backends section today are all rebuilt from version 1 stacks.

## The node declaration and the executed record

`fotella-core/src/backend.rs` holds the schema:

| Type | What it carries |
|---|---|
| `NodeDecl` | name; `backends` (`Cpu`, `Gpu`) implemented in this build; `no_gpu`, the declared reason when there is no GPU kernel; `precision` (`SrgbU8`, `LinearF32`, `Source`, `Encoded`); `tiling` (`Tiles { halo }` or `WholeFrame`); `scratch_bytes_per_pixel`; `fixed_scratch_bytes`; `determinism` and `gpu_determinism` (`BitExact` or `WithinCodes { codes }`) |
| `ExecutedNode` | the declaration; the stage (`Decode`, `Preview`, `Display`, `Export`, `Encode`); the requested backend; `ran` (`Cpu`, `CpuCanonical`, `Gpu`, `GpuLut`); detail words; the fallback reason; the GPU memory when a GPU ran it |
| `BackendRecord` | the nodes in execution order; `rows()`; `check()`; `gpu_memory()` |
| `CostModel`, `Prediction` | what `Automatic` predicts with, and the prediction it acted on |

`fotella-edit/src/backend.rs` declares every operation (`decl`), the decode node, the export encode node and the version 1 record (`record_v1`). `fotella-ui/src/display.rs` declares the display node.

Where each record is written:

- `render_contiguous_governed` (the contiguous and proxy paths) appends each node after the kernel that ran it returns. A run of consecutive nodes that have GPU kernels is offered to the accelerator as one upload, one dispatch per kernel and one readback. Those nodes are recorded as GPU only after the accelerator returned its result. If the accelerator is missing, refuses a lease or fails, the CPU runs the same nodes and each row carries that reason.
- `render_tiled_recorded` appends a CPU node per operation. Under a GPU or Automatic request the reason is `the tiled path runs the canonical CPU kernels; GPU preview kernels run on contiguous and proxy frames`.
- `execute_plan_with` sets the stage. A full export records every node as `CPU canonical` and appends `Export`; under a GPU or Automatic request each carries `export ignores the backend preference in year one`. `execute_plan` is `execute_plan_with` with `Backends::cpu()`.
- `Handoff::thumb_recorded` returns the display node for the frame it encoded, from the branch that encoded it.
- The app's store (`SidecarEdits`) keeps the last export's record (decode plus the executor's nodes) behind `EditStore::last_backend_record`. The lightbox render thread records the decode, the version 1 nodes and the display node, and the gallery keeps the last one. The version 1 nodes are rebuilt from the stack after the render, not emitted by the kernels, and the record is marked `RebuiltFromV1Stack` (see "Corrections, 2026-10-24").

The panel's Backends section, in order: the last preview's rows, the last export's rows, a GPU memory row (requested and leased bytes, measured; driver padding, estimated), and a `Thumbnails:` row. The thumbnail pipeline's selection (`resolve_backend`) is unchanged and is now labelled as governing thumbnails only. `GPU_UNAVAILABLE_REASON` was "no GPU-accelerated operations are implemented yet", which this increment makes false. It now reads "thumbnail decode and scaling have no GPU implementation". The GPU button and the line under the backend row no longer say nothing is accelerated.

## Which node runs where, and why

| Node | Backend in a version 2 preview under `Gpu` | Reason when it runs on the CPU |
|---|---|---|
| Decode, RAW decode | CPU | decode is canonical on the CPU; the year-one backend table defers a GPU decode |
| Rotate, Crop, Straighten | CPU | geometry is canonical on the CPU; a GPU preview waits for parity tests |
| Levels, Exposure, Contrast, White balance, Saturation | GPU | the GPU run's own failure reason, or `no GPU accelerator: ...`, or under `Automatic` the prediction (`Automatic chose the CPU: predicted CPU 0.05 ms against GPU 9.20 ms including 307200 bytes each way (cost model measured on ...)`) |
| Fill light, Highlights, Shadows, Colour temperature, Neutral balance, Filtered B&W, Sepia, Tint | CPU | pixel-local and eligible for a GPU preview, but no GPU kernel is implemented for it yet |
| Sharpen, Soft focus, Glow | CPU | eligible for a GPU preview now that the tiled CPU path exists, but no GPU kernel is implemented for it yet |
| Red-eye, Focal B&W, Graduated tint | CPU | position-dependent, and no GPU kernel is implemented for it yet |
| Film grain | CPU | its seeded noise stream is defined on the CPU, and no GPU kernel reproduces it |
| Retouch, Text | CPU | Retouch and Text stay on the CPU in year one |
| An identity operation with a GPU kernel | CPU | the operation is the identity, so there is nothing to run |
| Any node on the tiled path | CPU | the tiled path runs the canonical CPU kernels; GPU preview kernels run on contiguous and proxy frames |
| Any node in an export, and `Export` | CPU canonical | export ignores the backend preference in year one |
| Any version 1 node (the app's Edit screen) | CPU | render version 1 is the frozen byte path and runs only on the CPU |
| Display transform under an sRGB fallback | CPU to sRGB | increment 8's fallback reason, verbatim |
| Display transform under a managed verdict (not reachable today) | GPU LUT when armed and the request allows | why the table did not arm, or the GPU run's failure |

Under `Cpu` no row carries a reason except the display node, which always names its fallback.

## Acceptance test

`crates/fotella-ui/tests/backend_report.rs`. A version 2 stack of Rotate, Levels, Exposure, Contrast, Saturation, Fill light, Sharpen and Sepia runs on a 160 x 120 frame through `plan_float_work` and `execute_plan_with` with the real GPU accelerator. Its preview goes through a `DisplayRuntime` built as the app builds it: the platform's profile adapter, the shipped `COMPOSITOR_OBSERVATIONS` (empty), the same GPU device, and the surface declaration increment 8 read from the live window (`WgpuObserverLayer`, `BGRA8Unorm`, nil colour space, no EDR). That is the production verdict: an sRGB fallback because the compositor step is unmeasured.

The report is held against evidence the recorder does not write:

1. The GPU dispatch log. `GpuContext` appends an entry per kernel dispatch after the submission that carried it. The kernels the report names as GPU must equal the kernels dispatched, in order. A CPU row with a dispatch, or a GPU row without one, fails.
2. The request. A node that ran on the CPU under a GPU or Automatic request must carry a non-empty reason (and `BackendRecord::check` must pass).
3. Increment 8's verdict. The display node must read `CPU to sRGB`, its reason must equal the live transform's fallback reason, its row must equal the `Display transform:` row of increment 8's display report, the lookup table must have refused with that same reason, and there must be no `display_lut` dispatch.

The test runs four jobs: GPU preview, CPU preview, Automatic preview and GPU-requested export. It also checks that the GPU and CPU previews agree within one code, that the governor is settled after every job, and that the GPU memory the record reports equals the exact lease of the two GPU runs.

Real output, `cargo test -p fotella-ui --test backend_report -- --nocapture --test-threads=1`:

```text
test backend_report_matches_executed_nodes ... adapter: Apple M4 (Metal)
GPU requested, preview:
  Decode: CPU (fallback: decode is canonical on the CPU; the year-one backend table defers a GPU decode)
  Rotate preview: CPU (fallback: geometry is canonical on the CPU; a GPU preview waits for parity tests)
  Levels preview: GPU
  Exposure preview: GPU (in the Levels GPU run)
  Contrast preview: GPU (in the Levels GPU run)
  Fill light preview: CPU (fallback: pixel-local and eligible for a GPU preview, but no GPU kernel is implemented for it yet)
  Saturation preview: GPU
  Sharpen preview: CPU (fallback: eligible for a GPU preview now that the tiled CPU path exists, but no GPU kernel is implemented for it yet)
  Sepia preview: CPU (fallback: pixel-local and eligible for a GPU preview, but no GPU kernel is implemented for it yet)
  Display transform: CPU to sRGB (fallback: macOS: the compositor step is unmeasured: the layer declares no colour match (Surface: WgpuObserverLayer BGRA8Unorm, layer colorspace nil (not colour-matched), EDR off, window colorspace unknown, display unknown), but no on-screen measurement on macOS shows the compositor leaves a BGRA8Unorm layer unmatched)
  dispatched: [Dispatch { kernel: "levels", pixels: 19200 }, Dispatch { kernel: "exposure", pixels: 19200 }, Dispatch { kernel: "contrast", pixels: 19200 }, Dispatch { kernel: "saturation", pixels: 19200 }]
  GPU memory: 1844224 bytes requested and leased, 252928 bytes padding estimated
GPU against CPU preview: worst 0 codes over 76800 channels
Automatic, preview:
  Decode: CPU (fallback: decode is canonical on the CPU; the year-one backend table defers a GPU decode)
  Rotate preview: CPU (fallback: geometry is canonical on the CPU; a GPU preview waits for parity tests)
  Levels preview: CPU (fallback: Automatic chose the CPU: predicted CPU 0.05 ms against GPU 9.20 ms including 307200 bytes each way (cost model measured on Apple M4 (Metal), release build, 2026-10-23))
  Exposure preview: CPU (fallback: Automatic chose the CPU: predicted CPU 0.05 ms against GPU 9.20 ms including 307200 bytes each way (cost model measured on Apple M4 (Metal), release build, 2026-10-23))
  Contrast preview: CPU (fallback: Automatic chose the CPU: predicted CPU 0.05 ms against GPU 9.20 ms including 307200 bytes each way (cost model measured on Apple M4 (Metal), release build, 2026-10-23))
  Fill light preview: CPU (fallback: pixel-local and eligible for a GPU preview, but no GPU kernel is implemented for it yet)
  Saturation preview: CPU (fallback: Automatic chose the CPU: predicted CPU 0.02 ms against GPU 9.19 ms including 307200 bytes each way (cost model measured on Apple M4 (Metal), release build, 2026-10-23))
  Sharpen preview: CPU (fallback: eligible for a GPU preview now that the tiled CPU path exists, but no GPU kernel is implemented for it yet)
  Sepia preview: CPU (fallback: pixel-local and eligible for a GPU preview, but no GPU kernel is implemented for it yet)
  Display transform: CPU to sRGB (fallback: macOS: the compositor step is unmeasured: ...)
GPU requested, export:
  Decode: CPU (fallback: decode is canonical on the CPU; the year-one backend table defers a GPU decode)
  Rotate export: CPU canonical (fallback: export ignores the backend preference in year one)
  Levels export: CPU canonical (fallback: export ignores the backend preference in year one)
  ...
  Sepia export: CPU canonical (fallback: export ignores the backend preference in year one)
  Export: CPU canonical (fallback: export ignores the backend preference in year one)
ok
test result: ok. 2 passed; 0 failed; 0 ignored
```

Fill light sits between Contrast and Saturation in the canonical operation order and has no kernel, so the four tone nodes ran as two GPU runs, as the report says. My first version of the test expected one run of four in declaration order. The record and the dispatch log both disagreed with my expectation, not with each other. The expectation was corrected.

### Planted disagreements

Git blob hashes before planting: `crates/fotella-edit/src/render.rs` `bbb7e3af2911c9f3f9a715f2bb41d6087004ecd4`, `crates/fotella-edit/src/backend.rs` `5a65220d7bc56f04c476790f19709a9ee2ddba18`.

| Run | Planted change in the production recorder | Result |
|---|---|---|
| P1 | In `render_contiguous_governed`, every node of a successful GPU run is recorded as `Ran::Cpu` with the reason `PLANTED` (so the reason check passes, and only the device evidence can catch it) | Failed: `the report says [] ran on the GPU; the device dispatched ["levels", "exposure", "contrast", "saturation"]` |
| P2 | In `cpu_node`, the reason is skipped for Fill light | Failed: `` `Fill light preview: CPU` fell back without a reason `` |

After reverting, both files hashed to the values above, `grep -rn PLANTED crates/` found nothing, and the test passed.

`the_acceptance_rule_rejects_a_disagreeing_report` keeps four falsifications in the suite. Each changes one field of a real job's record after the job ran. A GPU node reported as CPU fails with `the report says ["exposure", "contrast", "saturation"] ran on the GPU; the device dispatched ["levels", "exposure", "contrast", "saturation"]`. A CPU node under Automatic reported as GPU fails with `the report says ["levels"] ran on the GPU; the device dispatched []`. A fallback without its reason fails, and so does a display reason rewritten in the report layer (`the display node's reason Some("sRGB fallback") is not the verdict's "macOS: ..."`).

## Parity of the GPU kernels

`crates/fotella-gpu/tests/parity.rs`, on a 613 x 409 fixture frame with values from -0.2 to 4, near-zero values, and ±3.0e38 to exercise the kernels' saturation rule. A kernel passes when its float output encodes to sRGB8 within one code of the CPU kernel's (increment 8's fixture tolerance), with the float difference under 1e-5 when scaled by the larger of the result, the input and one. Alpha must be bit-identical.

```text
exposure      Exposure { stops: 1.5 }: worst 0 codes after sRGB8, worst scaled float difference 0.000e0, 250717 of 250717 pixels bit-identical
exposure      Exposure { stops: -3.25 }: worst 0 codes, 0.000e0, 250717 of 250717 bit-identical
contrast      Contrast { mult: 1.6 }: worst 0 codes, 1.141e-7, 86638 of 250717 bit-identical
contrast      Contrast { mult: 0.0 }: worst 0 codes, 0.000e0, 250717 of 250717 bit-identical
white_balance WhiteBalance { shift: 70.0 }: worst 0 codes, 0.000e0, 250717 of 250717 bit-identical
white_balance WhiteBalance { shift: -100.0 }: worst 0 codes, 0.000e0, 250717 of 250717 bit-identical
saturation    Saturation { mult: 1.8 }: worst 1 codes, 4.274e-7, 37542 of 250717 bit-identical
saturation    Saturation { mult: 0.0 }: worst 0 codes, 2.323e-7, 203750 of 250717 bit-identical
levels        Levels { black: 0.05, white: 0.9 }: worst 0 codes, 1.100e-7, 247614 of 250717 bit-identical
levels        Levels { black: -0.1, white: 2.0 }: worst 1 codes, 5.960e-8, 110015 of 250717 bit-identical
chain of 10: worst 0 codes, 10 dispatches logged
```

Exposure and White balance are bit-identical: the gains are computed on the CPU and the shader multiplies. Contrast, Saturation and Levels differ in the last bits, which is consistent with fused multiply-add and the GPU's division (not separately measured). That is why their GPU determinism class is `WithinCodes { codes: 1 }` and their CPU class `BitExact`. These figures are parity, GPU against CPU. As first written, this report also implied same-device bit determinism without a test comparing two GPU runs; that comparison now exists and passes (see "Corrections, 2026-10-24"). A first version of the float check scaled by the result alone. It failed Contrast near its 0.18 pivot, where the result is a difference of large terms, and the scale was corrected.

The display lookup table against the CPU display transform, over every 8-bit grey, every 17th code on each axis and the validation patches (4,388 pixels):

```text
sRGB fallback target: worst 0 codes, 0 of 17552 channels differ
fixture Display P3: worst 1 codes, 7 of 17552 channels differ
fixture wide gamma 2.2: worst 0 codes, 0 of 17552 channels differ
fixture sampled Rec. 709 curve: worst 1 codes, 6 of 17552 channels differ
```

The table samples the matrix-shaper stage through `DisplayTransform::stage_tables`: the Rec.709-to-target matrix and clip, then each channel's inverse curve sampled through the engine. It never uses `Transform::from_working`, which clamps negative channels before its matrix. The curve is indexed by the square root of the clipped value, with 4,096 entries. An evenly spaced table would miss a pure gamma 2.2 inverse by about 1.6 codes in its first interval; this was worked out from the curve before any table was written. These fixture profiles are increment 8's. The test builds tables from them as a kernel check. It does not arm a table or build a verdict.

## The display LUT stage while the verdict is fallback

`ArmedDisplayLut::arm` is the only way to use the table for display. It reads the transform's live target:

- `SrgbFallback { reason }`: refused, returning `reason` unchanged. Nothing is sampled, leased or dispatched (`the_display_lut_refuses_an_srgb_fallback_with_its_reason`).
- `Managed`: sample the stage, encode the validation patches on the CPU and on the GPU, and arm only if they agree within one code.

`DisplayRuntime` re-arms whenever the transform changes: at start, on a new surface declaration and on a move to another display. The hand-off carries the armed table only when one is armed and the request is not CPU. Today every arm is refused, so the hand-off encodes on the CPU and its node reads `Display transform: CPU to sRGB (fallback: <the verdict's reason>)`, which is the same string increment 8's report prints. A retained entry in `fotella_image::display::COMPOSITOR_OBSERVATIONS` covering the live declaration makes the verdict managed. The same tables, kernel, arm and report row then apply, without a kernel or schema change.

The app opens a GPU device at start when the settings ask for GPU or Automatic, and prints `GPU device: ...`. This changes behaviour: `Automatic` is the default, so every default start now opens a device whose only consumer is a table that refuses. The end-to-end test passed with that device open. Under CPU it opens none and the reason says so. Every gallery test passes `gpu: Err("gallery tests open no GPU device")`. As first written, this paragraph said increment 8's gallery test injected a compositor observation; that test asserted `Display: managed` from a fixture, which the sequencing ballot forbids. The injection is gone and cannot be written back: see "Corrections, 2026-10-24".

## Lease accounting

| Allocation | Kind | Bytes | Measured or estimated |
|---|---|---|---|
| Pixel run: upload staging, storage and readback buffers | `Gpu` | `3 x w x h x 16` | Requested size, measured, leased before creation, returned after readback |
| Pixel run: kernel parameters | `Gpu` | `256 x kernels` | Measured, leased |
| LUT run: upload staging and source | `Gpu` | `2 x w x h x 16` | Measured, leased |
| LUT run: encoded output and readback | `Gpu` | `2 x w x h x 4` | Measured, leased |
| LUT run: curves and parameters | `Gpu` | `3 x 4096 x 4 + 256` | Measured, leased |
| LUT output frame | `CpuPixels` | `w x h x 4` | Measured, held by the frame until it drops |
| LUT path linear copy in the hand-off | `CpuScratch` | `w x h x 16` | Measured, for the call |
| Driver padding | estimate | each buffer rounded up to a 64 KiB granule | Estimated, reported, never leased |
| wgpu command buffers, bind groups, pipelines, shader modules | none | not measured | Neither leased nor estimated |

The padding figure is labelled as an estimate in the record and in the panel's GPU memory row. It is not passed through `MemoryGovernor::report` as a `MemoryEstimate { kind: GpuDriverPadding }`, the way increment 8's `Display memory:` row passes its table estimate. That is the plan's category for it, and routing it there is a small follow-up. The wgpu objects in the last row have no estimate at all, because nothing in this increment measured them.

A GPU run's lease is taken before any buffer exists. A short budget refuses the run with `GPU buffers: memory request of 98560 bytes with 0 bytes active exceeds the 98559 byte budget`, leaves the frame unchanged, dispatches nothing, and the executor runs the CPU kernels with that reason (`a_short_budget_refuses_the_gpu_run_and_leaves_the_frame`). In the acceptance job the record's GPU memory, 1,844,224 bytes, equals the exact lease of the two runs: `3 x 19,200 x 16 + 768` plus `3 x 19,200 x 16 + 256`. The governor is settled after every job. Increment 7's guarantees hold: the GPU buffers lease from the same one governor, no new allocation sits outside a lease except the wgpu objects named above, and the version 2 float path's CPU leases are unchanged.

## Cost model

`crates/fotella-gpu/tests/cost_model.rs`, release build:

```text
Apple M4 (Metal): cpu_ns_per_pixel_kernel 0.8258, gpu_fixed_ns 9233958, transfer_ns_per_byte 0.13475, gpu_ns_per_pixel_kernel 0.12855 (release build)
256 x 256, 1 kernels: measured CPU 0.04 ms GPU 9.36 ms; model predicted CPU 0.05 ms against GPU 9.36 ms
256 x 256, 4 kernels: measured CPU 0.21 ms GPU 9.41 ms; model predicted CPU 0.22 ms against GPU 9.41 ms
1024 x 1024, 1 kernels: measured CPU 0.81 ms GPU 13.44 ms; model predicted CPU 0.87 ms against GPU 12.85 ms
1024 x 1024, 4 kernels: measured CPU 3.72 ms GPU 14.02 ms; model predicted CPU 3.47 ms against GPU 13.67 ms
2048 x 2048, 1 kernels: measured CPU 2.48 ms GPU 26.90 ms; model predicted CPU 3.47 ms against GPU 24.03 ms
2048 x 2048, 8 kernels: measured CPU 26.52 ms GPU 32.71 ms; model predicted CPU 27.75 ms against GPU 31.72 ms
```

`MEASURED_COST_MODEL` holds the first release run's figures (0.8269, 9,122,750, 0.1029, 0.2618). In release the test asserts that the model names the measured winner at each size. The fixed cost dominates. Every run creates its buffers, maps them, submits and waits, which costs about 9 ms on this machine. Where those 9 ms go was not profiled.

## v1 byte path

The version 1 dispatcher, kernels and writers are unchanged. The lightbox's version 1 render is recorded after it runs, from the stack it rendered; recording touches no pixel. `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs` exits 0. No golden was regenerated.

## Verification

Re-run 2026-10-24, after the corrections, on HEAD `a1b8938` plus the uncommitted crash-triage work and this round's changes:

- `cargo test --workspace --no-fail-fast`: exit 0, 608 passed, 0 failed, 4 ignored (the same four named below). Codex measured 601 on the same base; this round adds 7: the two `compile_fail` doctests, `gpu_runs_repeat_bit_for_bit_on_one_device`, `the_display_lut_refuses_a_profile_transform`, `only_a_retained_observation_can_prove_the_surface`, and the two increment 10 app export tests. `increment7_budget` passed its 8 in 355.96 s.
- `cargo clippy --workspace --all-targets`: no warnings or errors apart from the future-incompatibility note on the third-party `block` crate. One `needless_borrow` in `raw_develop.rs`, introduced by this round, was fixed.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`: exit 0.
- The GPU tests ran on `Apple M4 (Metal)`.

The original run, 2026-10-23:

- `cargo test --workspace --no-fail-fast`: exit 0, 63 result lines, 571 passed, 0 failed, 4 ignored. The four ignored are the same four as at increment 8: `thumb_bench`, `display_patch_set_matches_monitor_transform`, `unported_v2_op_returns_not_in_render_version` and `measure_isolation_cost`. `increment7_budget` passed its 8 tests in 353.55 s. Increment 8 recorded 561 passed, and this increment adds 11 tests that ran in that run (backend schema 3, adapter probe 1, parity 4, cost model 1, acceptance 2), so 572 was expected. 571 was observed. The one-test difference was not traced. The GPU tests (`parity` 4, `cost_model` 1 in its debug form, the adapter probe) and both acceptance tests ran on the M4 inside that run.
- `an_export_records_its_nodes_for_the_backend_report` was added after that run compiled. Run on its own, it passed (1 passed), printing `Decode: CPU (...)`, `Exposure export: CPU canonical (...)`, `Sharpen export: CPU canonical (...)` and `Export: CPU canonical (fallback: export ignores the backend preference in year one)`.
- `cargo test -p fotella-app --test display_e2e -- --ignored --nocapture`: 1 passed on macos-build-host's display, with the same fallback rows as increment 8 and `patch 1: [0, 255, 0] 19917 px; the other target's [1, 255, 0] 0 px`.
- `cargo test --release -p fotella-gpu --test cost_model`: passed, with the winner assertion active.
- `cargo clippy --workspace --all-targets`: no warnings or errors apart from the existing future-incompatibility note on the third-party `block` crate. One `unnecessary_mut_passed` warning in the new `stage_tables` was fixed.
- `Cargo.lock` gains the `fotella-gpu` package and edges from `fotella-ui` and `fotella-app` to it. No external package was added: wgpu 27.0.1 (default features, as iced resolves it), pollster 1.0.1 and bytemuck 1.25.2 were already locked.
- `cargo fmt --check` was not a gate, as at increment 8.

## What remains unproven or missing

| Item | State | The step that closes it |
|---|---|---|
| GPU preview in the app | Not reachable from any screen: the Edit screen previews version 1, and its preview rows are rebuilt from the stack and say so | Render a version 2 record's preview in the lightbox through `execute_plan_with` on an interactive plan, with the app's GPU device |
| GPU driver padding in the governor | Reported in the record and panel, not passed through `MemoryGovernor::report` | Pass it as a `GpuDriverPadding` estimate |
| Determinism across devices, drivers or processes | Measured on one device and driver, in one process only | Repeat the comparison across processes and on other hardware |
| GPU kernels for the remaining pixel-local ops, Sharpen and blur | None; each row says so | Port each with a parity test at the same tolerance |
| `Automatic` ever choosing the GPU | Never, on this machine, at preview sizes | Cut the per-run fixed cost (persistent buffers, staging reuse), then remeasure |
| Display LUT arm on a managed verdict | Not exercised by any test, by the ballot's condition, and unreachable from a fixture by type | A retained post-compositor observation on wide-gamut hardware, entered in `COMPOSITOR_OBSERVATIONS` with its capture and digest; then the end-to-end test under a managed verdict |
| wgpu object memory | Neither leased nor estimated | Add an estimate category per pipeline and command buffer, or measure through the driver |
| Windows, Linux | Not compiled | Build and run the suite on each |
| End-to-end test in headless runs | Still `#[ignore]`d as in increment 8 | Run with `--ignored` on a machine with a display |

## For increment 10

- Each new decoder should report its own decode node (for example `HEIF decode: CPU`) through `decode_decl`, with its own reason. The table and the rows already carry `Decode` and `RAW decode`.
- Wide sources produce working values outside Rec.709 more often. The GPU tone kernels carry them unclamped as the CPU kernels do, and the LUT applies the stage's matrix before its clip, so the validation patch with Display P3 red passes.
- Increment 10 waits until increment 9 is verified and committed, per the ballot. (It did not: increment 10 was committed as `a1b8938` before Codex's review of increment 9. Codex records this as a violated gate; this round does not repair it.)

## Reproduce

```text
cargo test -p fotella-ui --test backend_report -- --nocapture --test-threads=1
cargo test -p fotella-gpu --test parity -- --nocapture --test-threads=1
cargo test --release -p fotella-gpu --test cost_model -- --nocapture
cargo test -p fotella-core backend
cargo test -p fotella-app an_export_records_its_nodes -- --nocapture
cargo test --workspace --no-fail-fast
cargo clippy --workspace --all-targets
git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs
```
