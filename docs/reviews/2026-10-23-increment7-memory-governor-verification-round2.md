# Increment 7 Memory Governor: Independent Verification, Round 2

Date: 2026-10-23

Scope: uncommitted increment 7 work on HEAD `5c2069b`. I treated the supplied Clippy, golden, seven-test tiled, and six-test release RAF results as evidence and did not repeat those commands. I read the changed planner, executor, tiled kernels, export path, RAW path, app wiring, and tests. I then ran focused probes for float references, larger-radius schedules, lease lifetimes, spill cleanup, streamed metadata, and the app's version 2 route.

## Verdict

**The claim that items 1 through 6 are closed is refuted.** Items 1 through 5 hold for the governed version 2 executor. Item 6 is only partly closed. Every large allocation quantified in the first review is now leased, removed, or isolated, but compressed PNG XMP can expand into an unbounded unleased `Vec`, and JPEG metadata insertion duplicates carried metadata outside the lease schedule. A valid plan can therefore stay below 1 GiB while export exceeds it.

The literal row 7 acceptance test is **met with caveats**. The supplied RAF run measured the governed child at 759,398,400 bytes, below 1,073,741,824, and compared its 159,404,873-byte PNG strictly against an oracle produced in another child. The test does not cover carried metadata, skips the RSS assertion when `/usr/bin/time` is absent, and returns successfully without running when its role variable is already present in the parent environment.

## Items 1 Through 6

### 1. Peak-live planner schedule: confirmed for renderer leases

The planner now walks the operation stack at each operation's current dimensions. Its tiled schedule includes source construction, the input frame's retained one-tile lease, operation scratch, overlapping output frames, the largest halo, export scratch, and spill size. The kernels derive their lease requests from the same `tiled::schedule` functions.

The earlier sharpen arithmetic now agrees with the code and observed lease peak:

| Live allocation at edge 2560 | Bytes |
|---|---:|
| Input frame tile lease | 104,857,600 |
| Padded source, 2562 x 2562 x 16 | 105,021,504 |
| Source tile | 104,857,600 |
| Horizontal f64 scratch, 2560 x 2562 x 24 | 157,409,280 |
| Output tile | 104,857,600 |
| Peak | 577,003,584 |

At edge 2048 the same schedule is 369,328,192 bytes. This explains the supplied result: a 512 MiB plan selects 2048, a 1 GiB plan selects 2560, and a 1 MiB budget fails during planning.

I added a temporary schedule probe over soft focus, glow, retouch, text, and a mixed rotate, crop, straighten, retouch, soft-focus, glow, film-grain, and text stack. It tested 257 x 193 and 513 x 389 frames at edges 128 and 256, including larger radii than the existing per-operation test. In every case `tiled_cost(...).peak_bytes` equalled the governor's measured peak. The temporary probe was removed.

I found no operation or stack where the planner understates the leases requested by the renderer. This ruling covers declared leases. It does not convert the lease peak into a complete heap or RSS bound. Item 6 records the remaining escape.

### 2. Plan executor: confirmed with a public-API caveat

`fotella_edit::execute_plan` is the only entry point that accepts a `PressureDecision`. It:

- calls `relieve_pressure` only when the accepted steps contain eviction;
- takes the exclusive job lock only when the steps contain serialization, otherwise the shared lock;
- builds a proxy at the plan's width and height;
- builds tiled input with the plan's edge and halo;
- derives spill from `SpillIntermediates`;
- calls tiled render with the same geometry; and
- streams export on the tiled full-export branch.

`render_tiled` compares the frame's edge and halo with `TileGeometry` and returns `PlanMismatch` on a mismatch. It also refuses an operation whose needed halo exceeds the admitted halo. The supplied `render_tiled_refuses_a_frame_the_plan_did_not_describe` result pins the first check.

The low-level render and export functions remain public, so the executor is one coherent plan-consuming route rather than the only way to render. `PressureDecision` is also public data that a caller can alter. Planner-produced decisions carry consistent steps and geometry; the executor does not authenticate that provenance.

### 3. Oracle isolation and strict comparison: confirmed

The parent creates one exclusive work directory from its PID and nanosecond timestamp, then starts the governed and oracle roles as separate processes. The oracle's contiguous `LinearImage` and unbounded governor therefore never enter the governed process.

The parent compares file lengths and then compares 1 MiB chunks. The first unequal byte causes a panic with its offset and both values. There is no decoded-pixel tolerance.

Stale artifacts cannot satisfy the assertion in the ordinary harness path. `create_dir`, rather than `create_dir_all`, rejects an existing case directory. Both exports use `create_new`, and the comparison reads the two paths below the directory passed to both children.

Two harness caveats remain:

- If `/usr/bin/time` does not exist, `run_child` returns `None` and `run_case` skips the RSS assertion.
- If `FOTELLA_INC7_ROLE` is present before the parent test starts, both parent tests return at once and Cargo reports success. The harness can therefore pass vacuously through inherited environment, although it cannot pass by reading an older PNG.

### 4. Active lease counter: confirmed

`leases_opened` and `active_leases` increment only after `admit` succeeds in `try_acquire_with_share`. `active_leases` decrements and `leases_closed` increments only in `close_lease`. The only call to `close_lease` is the final-return path used by `release` and `Drop`. `upgrade_to` and `shrink_to` change byte and event counters without changing lease lifetime counters.

`lease_lifetimes_are_counted_apart_from_byte_adjustments` pins both required cases. Shrink then drop reports one grant event and two return events while one lease opens and closes. Upgrade then drop reports two grant events and one return event while one lease opens and closes.

The increment 7 tiled helper and the acceptance helper require all three requested invariants: zero active bytes, granted bytes equal returned bytes, and zero active leases. I reran the focused core lifecycle test; it passed.

The build report's wider sentence that every governed test in the tree asserts all three invariants is wrong. For example, `decode_upgrade_holds_the_maximum_instead_of_the_sum` checks active bytes during its phases, and a thumbnail-cache test checks active bytes and active leases without checking lifetime byte equality. This wording error does not weaken the increment 7 acceptance checks.

### 5. Escape hatches and acquire-before-allocate order: confirmed under the stated restriction

`TiledImage::with_lease` is gone. `from_linear`, `spill_from_linear`, `from_source`, tiled kernels, governed render, streamed export, and tiled RAW development require `&MemoryGovernor`. In `spill_from_fn`, the shared-or-mapped tile lease is acquired before the tile `Vec` is allocated. The in-memory constructor follows the same order.

The RAW escapes are renamed `into_unleased_diagnostic` and `decode_unleased_diagnostic`. `IsolatedRawDecoder` no longer implements `RawDecoder`, and `IsolatedRawDecoder::new` is gone; production construction requires a governor. Whole-frame tile and render conversions carry diagnostic names.

The restriction is naming and call-site discipline, not Rust visibility. The diagnostic functions remain public. `ThumbCache` also retains optional-governor diagnostic constructors. The build report's claim that no optional-governor entry point remains holds only for the tiled, render, export, and develop functions listed in that sentence. It is false if read across the workspace.

### 6. Material unleased allocations: partly confirmed, overall closure refuted

All figures from the first review were addressed in the governed version 2 path:

- The 400,000,000-byte full PNG RGBA8 staging frame is gone.
- The observed 191,573,240-byte encoded PNG vector is gone. IDAT payloads are emitted in 65,536-byte chunks.
- The 300,000,000-byte JPEG RGB frame is replaced by a 16-row, 480,000-byte RGB band at width 10,000.
- The prior 30,720-byte row conversion omission is inside the stream lease. At width 10,000, total PNG stream scratch is 1,674,114 bytes and total JPEG stream scratch is 1,968,576 bytes.
- The roughly 400,800,400-byte retouch frozen source is leased before allocation and appears in the schedule.
- The roughly 1,000,000,000 bytes of text masks are leased before fill allocation, then the lease shrinks after the outline phase. Planning lays out the text to obtain the same size.
- The earlier 5000 x 5000 proxy estimate of roughly 1,404,857,600 bytes can no longer run under 1 GiB. Proxy buffers acquire leases first, and the planner selects 2500 x 2500 with a 400,000,000-byte schedule.
- The roughly 6,400,000,000-byte contiguous sharpen oracle remains unleased by design, but now runs in its own process.

The closure fails in metadata handling. `metadata_read_bytes` leases the compressed source file length. `parse_png_itxt_xmp` then calls `ZlibDecoder::read_to_end` on a fresh unleased `Vec` with no decompressed-size cap. A small PNG can therefore expand carried XMP beyond 1 GiB after the plan has admitted the compressed file. `metadata_lease.shrink_to(min(descriptive_bytes, lease_bytes))` cannot account for an expansion larger than the source-file lease. The JPEG streaming writer also builds an unleased `insert` vector containing copied XMP, IPTC, and ICC segments while the descriptive metadata remains live.

The acceptance cases use `MetadataPolicy::Strip`, so neither path is exercised by their settled counters or RSS readings.

## Regression Checks and Build-Report Claims

I found no renderer or spill-cleanup regression in the requested probes:

- `cargo test -p fotella-edit --test increment6_float_reference -- --nocapture` passed 23 tests, with one ignored. The version 2 contiguous renderer still matches the frozen bit-level float references.
- The plan-geometry refusal is present in code and the supplied focused test passed.
- A temporary spill probe forced the tile-fill closure to fail after the spill file was created. The call returned the injected error, the temporary directory was empty, and the governor settled. The cleanup owner is constructed immediately after file creation, so fill, write, and flush failures all drop it. Rust's [Windows `OpenOptions` defaults](https://doc.rust-lang.org/stable/std/os/windows/fs/trait.OpenOptionsExt.html) include delete sharing, and [Windows deletion semantics](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-deletefilea) complete deletion after the final handle closes, so the owner also covers the open-handle case.
- `cargo test -p fotella-export failed_streamed_export_leaves_no_file -- --nocapture` passed.
- The exclusive work directory, `create_new` outputs, and explicit child paths prevent stale-artifact success.
- `cargo test -p fotella-export streamed_export_carries_metadata_like_the_buffered_writer -- --nocapture` passed.
- `cargo test -p fotella-app version_2 -- --nocapture` passed. The roomy case peaked at 23,800,000 leased bytes. The 8 MiB case used spilled tiles, peaked at 7,195,904, and ended with granted equal to returned and 14 leases opened and closed.

The child-role environment bypass is a regression in the rewritten harness. It does not affect the supplied run, whose child output proves the parent path ran.

The build report contains these wrong or unproven statements:

| Claim | Ruling |
|---|---|
| Item 6 is closed with only small remainders | Wrong. Compressed PNG XMP has no expansion cap or lease, and JPEG metadata insertion is unleased. |
| Every governed test in the tree asserts all three lease invariants | Wrong. Several tests assert a subset. The increment 7 helpers assert all three. |
| Ordinary decode and render jobs hold the shared job lock | Too broad. `execute_plan`, governed file decode, and governed RAW decode take locks. Direct public `render_tiled` calls do not. |
| `main` makes the governor shared by thumbnail loading, the edit store, and every export | Wrong as a memory-ceiling claim. Thumbnail decode is unleased, version 1 export is ungoverned, and lightbox export calls `EditStore::export` with its open version 1 stack. The report later discloses these gaps. |
| The rewritten RAF case was not run | Stale. The supplied 2026-10-23 run passed six tests and measured the rewritten governed child. |
| Encoder state has a 1 MiB bound | Unproven. The code calls it an estimate and supplies no measurement or upstream proof. |
| RSS is below the lease peak because untouched zero-filled pages are not resident | Unproven causal explanation. The two measurements hold; the stated cause was not measured. |
| The release test takes 38.9 seconds | Limited to the synthetic run recorded in the report. The supplied run with RAF took 103.71 seconds. |

## Falsification and Revert Proof

I planted a defect in the contiguous version 2 contrast dispatcher, a different site from the prior tiled soft-focus and builder film-grain mutations. The mutation changed `tone::contrast(&mut image, *mult)` to `tone::contrast(&mut image, *mult + 0.01)`.

`v2_record_renders_float_with_the_documented_contrast_formula` failed with exit code 101 at its bit-exact assertion. Its diagnostic included these unequal f32-bit arrays:

```text
left:  [[1061668041, 1036916626, 3180583756, 1065353216],
        [1047512281, 3161171760, 3183215012, 1056997505],
        [1068861332, 3182599856, 1058598384, 0],
        [3174218936, 1052559946, 1068303654, 1050319515]]
right: [[1061601339, 1036987174, 3180359588, 1065353216],
        [1047488216, 3159789536, 3182973420, 1056997505],
        [1068792546, 3182362336, 1058552010, 0],
        [3173821372, 1052518007, 1068238562, 1050319515]]
```

The defective file hash was `10827c0a84512a5f3735a60902cce23c0b4df2ceb2594ecdd054711f7bfd1800`. I reverted the mutation and reran the same exact test; it passed. Both pre-mutation hashes match their post-revert values:

```text
render.rs SHA-256
28609fe1863e59f0c3905ddb41a9be60a79751f88e488c9ac2ef435c98dfa149

git diff -- crates/fotella-edit/src/render.rs | shasum -a 256
0b2bd1618fb652ad0d8d74a3260bbe00bb216070d617e55555067b529e73fe62
```

No planted change remains.

## Remaining Unleased List

| Allocation or route | Byte figure | Can break 1 GiB? |
|---|---:|---|
| Gather `fx` and `fy` tables | 40,992 for sharpen at edge 2560; about 47,360 for soft focus at radius 200 | No |
| Red-eye ellipse copy | 16 bytes per region, 128 bytes at the eight-region limit | No |
| PNG compressed XMP expansion | Unbounded `read_to_end`; compressed file length is the only lease | Yes |
| JPEG metadata insertion copy | Carried XMP plus IPTC plus ICC; IPTC total can approach source-file size | Yes when the admitted schedule is near the ceiling |
| PNG/JPEG encoder internal state | 1,048,576-byte estimate | Unproven. The estimate may be low. |
| Spilled frame retained tile lease | 104,857,600 at edge 2560 after the constructor tile drops | No escape. This is conservative phantom capacity. |
| Public diagnostic contiguous oracle | About 6,400,000,000 for 100 MP sharpen | Yes, outside the governed child |
| Version 1 app path | About 80 B/px, roughly 1.9 GB at 24 MP | Yes |
| Colour-managed version 2 contiguous input | 16 B/px, 1,600,000,000 at 100 MP | Yes |
| Thumbnail-generation decode | File bytes plus about 7 B/px for an RGB JPEG | Possible for a large source; ungoverned |

The first review's large version 2 render allocations are closed. The remaining 40,992-byte, 47,360-byte, and 128-byte vectors cannot threaten a 1 GiB budget. Metadata expansion can. The application routes listed in the final three rows also remain outside the promised process-wide ceiling.

## Acceptance-Test Ruling

**Row 7's `hundred_megapixel_image_stays_within_budget` is met with caveats.** The current test proves a meaningful case: 100,000,000 pixels, contiguous float allocation refused, planner-selected tiles executed, whole-process RSS below 1 GiB in the supplied macOS run, strict encoded-byte equality against a separate oracle process, and full lease settlement. The RAF case supplies the real-image run: 759,398,400-byte peak RSS, 159,404,873-byte byte-identical outputs, 28 leases opened and closed, and zero active bytes or leases.

For a proper unconditional acceptance gate, RSS measurement must be mandatory, the parent must reject a pre-set role variable, and a `CarryFrom` case must cover compressed metadata under the same budget. An OS hard limit would strengthen the sampler assertion, but the measured assertion can satisfy the row once it cannot silently disappear. Evidence is currently macOS-only.

## What Must Land Before Increment 8

1. Cap compressed PNG metadata before decompression or lease a proven decompressed bound. Put JPEG insertion and parser-owned metadata copies inside the schedule. Add a governed `CarryFrom` case that would fail on a compressed metadata bomb.
2. Make the acceptance harness fail when RSS cannot be measured. Clear or reject an inherited `FOTELLA_INC7_ROLE` in parent mode.
3. Finish the application-wide ceiling required by the first review: route lightbox version 2 export through `export_saved`, account for thumbnail decode, and make an explicit governed refusal or migration policy for version 1.
4. Resolve the colour-managed version 2 input path. Its current contiguous 16 B/px frame cannot meet the 100 MP ceiling.
5. Supply a Windows free-disk query so planned spill jobs are not treated as zero-disk failures there.

The first review's planner, executor, streamed export, oracle isolation, and lease-lifetime corrections have landed. Increment 8 remains blocked by the item 6 metadata escape and the original application-wide governor requirement.

## What the Fix Pass Got Right

The 577,003,584-byte sharpen schedule is the true declared-lease peak, and edge selection now happens during planning. The executor applies accepted eviction, locking, proxy, tile, spill, and stream choices. Geometry substitution is refused. The oracle is in another process and the output check is strict. Lease lifetime counters have the right semantics. Tile storage acquires its lease before allocation. The spill owner covers every post-create error path, including Windows delete-on-close semantics. Streaming removed the two largest export staging buffers. Version 2 contiguous output still matches all 23 active frozen float-reference tests, while version 1 goldens remain untouched according to the supplied evidence.
