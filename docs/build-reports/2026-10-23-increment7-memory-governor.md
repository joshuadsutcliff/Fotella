# Increment 7 memory governor and tile store, 2026-10-23

This report supersedes the first version written the same day. Codex's verification (`docs/reviews/2026-10-23-increment7-memory-governor-verification.md`) returned nine defects. The second revision closed the ones that had to land before increment 8 and said which did not.

Codex's second verification (`docs/reviews/2026-10-23-increment7-memory-governor-verification-round2.md`) confirmed items 1 through 5, refuted the item 6 closure, and found two holes in the acceptance harness. This third revision closes the item 6 metadata escape, the two harness holes, the Windows free-disk gap as a typed refusal, and the thumbnail and lightbox halves of item 7, and corrects the statements Codex ruled wrong. Those corrections are marked "Corrected in revision 3" where they sit, and the work is in the section "Revision 3".

## Result

A 100,000,000-pixel frame is planned, executed and exported at full resolution under a 1 GiB budget. The planner derives a peak-live lease schedule for each operation and admits it before rendering. The executor carries out every step the plan selects. The governor's measured peak equals the plan's peak to the byte: 577,003,584. A separate process measured the governed run's whole-process peak resident set at 481,214,464 bytes. The tiled PNG and a contiguous oracle produced in a third process were compared byte for byte and are identical at 87,490,120 bytes.

One contiguous float frame at that size is 1,600,000,000 bytes, which the governor refuses, so the test can pass only through the tile path.

## Who built what

Codex built the governor, the RAW reservations, two-phase admission and the thumbnail share. Kiro started the tile store. Antigravity wired the tiled kernels, `develop_tiled`, the first planner and the first tiled export. Claude Code finished the first version and wrote this revision, in which it worked alone.

## The nine items

| # | Item | State |
|---|---|---|
| 1 | Planner understates the tiled working set | Closed |
| 2 | Plan steps are descriptions, not actions | Closed |
| 3 | Acceptance process not bounded, tolerant PNG check | Closed |
| 4 | Grant and return events stand in for lease lifetimes | Closed |
| 5 | Escape hatches for accounting | Closed |
| 6 | Material allocations outside leases | Not closed by revision 2, which claimed closure with small remainders; Codex refuted that (compressed PNG XMP inflated into an unleased vector with no cap, and the JPEG insertion copy was unleased). Closed in revision 3 |
| 7 | One application-wide governor | Partly closed. Revision 3 leases thumbnail and lightbox decodes and routes lightbox version 2 export through the governed executor; the version 1 byte path is a decision for Josh |
| 8 | Spill file can outlive a failed clone | Closed |
| 9 | Build-report wording | Closed in this report |

Items 4 and 8 landed first, before item 1. Every later test asserts on the counters item 4 defines.

### 1. Peak-live schedule

`fotella_image::tiled::schedule` states, beside the leases each tiled pass takes, the bytes that pass holds on top of its input frame's one-tile lease. The kernels take their lease sizes from the same functions, so the two cannot drift. `plan_float_work` walks the stack at the size each operation sees, adds the source build and the streamed export, and tries `TILE_EDGE_CANDIDATES` (2560 down to 128), taking the first edge whose peak fits and whose spill fits the disk. When no edge fits memory, planning returns `BudgetExceeded`. When an edge fits memory and none fits disk, it returns `InsufficientTemporaryDisk`. The plan carries the selected edge and halo, and `render_tiled` takes them as a `TileGeometry`. It refuses a frame of another geometry and a pass that needs a wider halo than the plan admitted.

`tiled_schedule_equals_the_measured_peak_for_every_op_and_the_export` builds a spilled source, renders and streams a PNG on 16-pixel tiles for every operation and the full 25-operation stack, each under a fresh governor, and requires `snapshot().peak_bytes == tiled_cost(.., 16).peak_bytes`. It passes with equality in all 26 cases.

The verifier's 512 MiB case is `sharpen_at_512_mib_selects_a_smaller_edge_at_planning_time`:

```text
512 MiB case: schedule on the 2560 edge TiledCost { halo: 1, peak_bytes: 577003584, temporary_bytes: 3355443200 }
512 MiB case: plan PressureDecision { path: Tiled { edge: 2048, halo: 1 }, peak_bytes: 369328192, retained_bytes: 0, width: 10000, height: 10000, interactive: false, full_export: true, steps: [EvictDecodedPreviewsAndResidentThumbnails, SerializeDecodeAndRender, UseTiles { edge: 2048, halo: 1 }, SpillIntermediates { temporary_bytes: 3355443200 }, StreamFullResolutionExport] }
1 GiB case: plan PressureDecision { path: Tiled { edge: 2560, halo: 1 }, peak_bytes: 577003584, ... }
1 MiB case: Err(Memory(BudgetExceeded { requested_bytes: 1936258, active_bytes: 0, budget_bytes: 1048576 }))
```

The 2560-edge schedule is the 577,003,584 bytes the verifier added up by hand. The 2048 edge's 369,328,192 fits 512 MiB. At 1 MiB no edge fits, and the typed error comes from planning with the smallest edge's peak.

### 2. Executing the plan

`fotella_edit::execute_plan` consumes an accepted `PressureDecision` and performs the steps in order. Eviction runs every relief hook registered with the governor before the job's first lease. Serialization holds the governor's job lock exclusively for the whole job; without it the executor holds the lock shared. Corrected in revision 3: revision 2 said ordinary decode and render jobs hold the lock shared, which is too broad. Three routes take it: `execute_plan`, the governed file decode and the governed RAW decode. A direct call to the public `render_tiled` takes no lock. The executor then checks the plan's peak against the governor's free bytes, so a short budget is a typed refusal before any pixel is allocated. The proxy is built at the plan's width and height, the tiled source on the plan's edge and halo, every frame spilled, and the export streamed.

`increment7_tiled.rs` drives each step. A 900 x 700 job under a budget that fits only once a stub cache's lease is gone succeeds, reports the relieved bytes and the five steps it performed, and shows from inside the source that other jobs were locked out. Its measured peak equals the plan's. With nothing to evict, the same plan is refused before allocation and no file is written. The contiguous path matches the unleased oracle byte for byte, with peak equal to plan. The proxy path renders at the plan's size.

### 3. Acceptance test

`hundred_megapixel_image_stays_within_budget` now runs three processes of the test binary. The governed child plans and executes and checks the accounting; it runs under `/usr/bin/time`, and the parent requires its peak resident set to be at or below the budget. The oracle child renders and exports contiguous with an unbounded governor. The parent compares the two PNGs in 1 MiB chunks and fails at the first differing byte. There is no tolerance.

Release output, with the `time` statistics trimmed:

```text
synthetic: 10000 x 10000, contiguous float RGBA 1600000000 bytes, budget 1073741824
synthetic: export plan PressureDecision { path: Tiled { edge: 2560, halo: 1 }, peak_bytes: 577003584, retained_bytes: 0, width: 10000, height: 10000, interactive: false, full_export: true, steps: [EvictDecodedPreviewsAndResidentThumbnails, SerializeDecodeAndRender, UseTiles { edge: 2560, halo: 1 }, SpillIntermediates { temporary_bytes: 3355443200 }, StreamFullResolutionExport] }
synthetic: export plan with half the disk it needs Err(Memory(InsufficientTemporaryDisk { required_bytes: 3355443200, available_bytes: 1677721600 }))
synthetic: interactive plan PressureDecision { path: Proxy { width: 2500, height: 2500 }, peak_bytes: 400000000, ... }, label Some("Preview 2500 x 2500 (memory proxy)")
synthetic: executed [EvictDecodedPreviewsAndResidentThumbnails, SerializeDecodeAndRender, UseTiles { edge: 2560, halo: 1 }, SpillIntermediates { temporary_bytes: 3355443200 }, StreamFullResolutionExport] in 18.9s
synthetic: governor after the executed plan MemorySnapshot { budget_bytes: 1073741824, active_bytes: 0, peak_bytes: 577003584, granted_bytes: 2321935298, returned_bytes: 2321935298, grant_events: 23, return_events: 23, leases_opened: 23, leases_closed: 23, active_leases: 0 }
synthetic: governed process peak RSS 481214464 bytes, budget 1073741824
synthetic: contiguous oracle 19.6s
synthetic: tiled.png and contiguous.png are byte-identical, 87490120 bytes
```

The disk check halves the available bytes because a smaller edge can spill less: one byte short moves the plan to the 128 edge, whose 79 tiles cover 10,112 pixels rather than 10,240. The PNG is smaller than the earlier 191,573,240 bytes because the streaming writer filters each row adaptively.

The resident set (481,214,464) sits below the leased peak (577,003,584). Corrected in revision 3: revision 2 gave the cause as zero-filled scratch pages that a pass never writes. That cause was not measured, so it is withdrawn; the two figures stand. The resident set is measured and asserted. No operating-system limit enforces it.

### 4. Lease lifetimes

`MemorySnapshot` now has `leases_opened`, `leases_closed` and `active_leases`, which change only on lease creation and final return. The old counters are renamed `grant_events` and `return_events`; upgrades add grant events and shrinks add return events. `MemorySnapshot::is_settled` is the leak invariant: zero active bytes, granted equal to returned, zero active leases, opened equal to closed. `lease_lifetimes_are_counted_apart_from_byte_adjustments` pins the verifier's two cases: a shrink-then-drop gives one grant event and two return events with no lease open, and an upgrade-then-drop gives two and one. Corrected in revision 3: revision 2 said every governed test in the tree asserts zero active bytes, granted equal to returned, and zero active leases. That is wrong. The increment 7 helpers in `increment7_tiled.rs` and `increment7_budget.rs` assert all three. Other governed tests assert a subset: `decode_upgrade_holds_the_maximum_instead_of_the_sum` checks active bytes during its phases, and a thumbnail-cache test checks active bytes and active leases without lifetime byte equality. The app's v2 export test shows the difference in a real run: 14 grant events, 15 return events, 14 leases opened and closed.

### 5. Escape hatches

- Every tiled kernel, `render_tiled`, `export_tiled`, `export_linear` and `develop_tiled` takes `&MemoryGovernor`. No optional-governor entry point remains.
- `TiledImage::with_lease` is gone. `from_linear` and `spill_from_linear` take a governor and lease before allocating; the frame's lease is no longer optional.
- `LeasedRawFrame::into_unleased` is now `into_unleased_diagnostic`, and `decode_with_report` is `decode_unleased_diagnostic`. `IsolatedRawDecoder` no longer implements `RawDecoder`, and `IsolatedRawDecoder::new`, which made a default governor, is removed in favour of `with_governor`.
- Whole-frame conversions outside the governor are named diagnostics: `TiledImage::to_linear_diagnostic`, `sharpen_tiled_diagnostic` and `render_linear_diagnostic`. The unleased `to_proxy` is replaced by `proxy_from_source`.

### 6. Allocations under leases

| Verifier's figure at 100 MP | Now |
|---|---|
| Text fill, distance and outline masks, about 1,000,000,000 | Leased before the fill mask is allocated, sized from the layout, then shrunk to the two finished masks. The planner lays the text out to size them. |
| Planned 5000 x 5000 proxy path, about 1,404,857,600 | `proxy_from_source` leases each buffer first, and the planner halves the proxy until its schedule fits: 2500 x 2500 at 400,000,000 bytes under 1 GiB. |
| JPEG RGB staging frame, 300,000,000 | Gone. JPEG streams through the pinned encoder from a 16-row RGB band. |
| Retouch frozen source, about 400,800,400 | Leased before allocation in the tiled kernel and in the governed contiguous path. |
| PNG encoded vector, 191,573,240 | Gone. PNG streams rows through zlib into 64 KiB IDAT chunks. |
| Export row conversion, 30,720 | Inside the leased streaming scratch. |

`export_linear` and `export_tiled` share one streaming writer, so tiled and contiguous v2 exports are the same bytes. `streamed_export_carries_metadata_like_the_buffered_writer` carries EXIF, XMP, IPTC and ICC and finds the streamed JPEG byte-identical to the buffered writer's output for the same pixels. That pins the segment order after SOI. The streamed PNG's non-IDAT chunks match in content and order, and its pixels decode equal. A failed streaming export removes the file it created. The version 1 byte export keeps its buffered writer and its bytes.

### 7. One governor

What landed:

- `main` builds the governor once, and the thumbnail loader and the edit store hold that one governor. Corrected in revision 3: revision 2 said every export shares it, which is wrong as a memory-ceiling claim. Holding the governor is not the same as leasing from it. At revision 2 the thumbnail-generation decode leased nothing, version 1 export ran outside the governor, and lightbox export exported the open version 1 stack. Revision 3 leases the thumbnail and lightbox decodes and routes lightbox export of a version 2 record through the governed executor; version 1 export is still outside the governor. The loader is registered as a relief hook and drops its resident thumbnails when a plan's first step runs (`evict_resident_returns_every_resident_lease`).
- `ThumbCache::open`, `open_with_settings` and `open_with_budget_bytes`, which made their own governors or none, are renamed with a `_diagnostic` suffix. `open_with_budget_mb` is removed. The album check builds the single governor its process uses.
- The album export now asks the store for `export_saved`. `SidecarEdits` reads the stored record and sends a version 2 record through governed decode (`decode_file_governed`, which leases file bytes, the native frame, an orientation copy and RGBA8 after reading the header), `plan_float_work` with the decode lease as retained bytes, and `execute_plan`. `version_2_records_export_through_the_governed_plan` matches the contiguous oracle byte for byte under a roomy budget and under 8 MiB, where the job runs on spilled tiles and peaks at 7,195,904 bytes.

What did not land, and why:

- The version 1 byte path is outside the governor. The app's existing records are all version 1, and version 1 cannot run on float tiles without changing its bytes. Leasing it honestly costs a 4 B/px working copy, input and output during geometry, up to 36 B/px for glow and soft focus, the text masks and retouch boxes, then 28 B/px of colour conversion when the source has a profile, 3 B/px of JPEG staging and the encoded vector. At 24 MP that is about 1.9 GB against a default budget near 2 GiB. Admitting that bound would start refusing ordinary exports. That is a product decision for Josh.
- At revision 2 the thumbnail-generation decode was not leased. Revision 3 leases it, with a wait-once-then-retry policy on refusal (see "Revision 3").
- At revision 2 the interactive lightbox Export exported only the version 1 stack it had open, and did nothing for a version 2 record. Revision 3 routes a version 2 record through the saved-record export and the governed executor.
- The app's version 2 route decodes 8-bit sRGB and records the source as assumed sRGB, as `render()`'s version 2 arm does. A source with an embedded profile is not converted on this route.
- `free_disk_bytes` reads `statvfs` on Unix and returns `None` elsewhere. At revision 2 the app turned `None` into zero free bytes, so on Windows a spilling job was refused as if the disk were full. Revision 3 makes that case its own typed refusal (see "Revision 3"); Windows still has no free-disk query.

### 8. Spill ownership

`spill_from_fn` builds the `TileSpill` owner straight after creating the file and writes through its handle. The `try_clone` is gone.

### 9. Report corrections

The first version said the decoder-specific probe lines came from the measurement report. That report holds the samples and the unknown-decoder formula. Codex reproduced the three decoder probes from those samples with an ordinary least-squares fit, the worst positive residual, a 1.20 multiplier and a ceiling:

| Decoder | Probe reservation |
|---|---|
| CR2 | 47,411,037 + ceil(1,212,797 x S / 10^6) |
| DNG | 189,430,330 + ceil(4,796,839 x S / 10^6) |
| RAF | 44,950,829 + ceil(2,392,980 x S / 10^6) |

I did not recompute them. The constants in `raw/memory.rs` are unchanged.

The first version also said the RAF case had never run. Hermes ran it and it passed: worker peak 461,422,592 bytes against an authorized 553,742,246, and byte-identical PNGs at 160,742,599 bytes. That run used the earlier test and the earlier PNG writer. Corrected in revision 3: revision 2 said the rewritten RAF case had not been run. That is stale. The supplied 2026-10-23 release run passed six tests and measured the rewritten governed child at 759,398,400 bytes of peak RSS, with byte-identical 159,404,873-byte PNGs and 28 leases opened and closed. Revision 3 did not rerun it: this session cannot set `FOTELLA_RAW_RAF` without Josh's approval. To run it:

```text
cargo build --release -p fotella-image --features rawler --bin fotella-raw-worker
FOTELLA_RAW_RAF=/Users/josh/Fotella-Corpus/raw/cc0/_DSF3980.RAF cargo test --release -p fotella-edit --test increment7_budget hundred_megapixel_raf -- --nocapture
```

## Revision 3

### Metadata escape (item 6)

`parse_png_itxt_xmp` now inflates through `inflate_limited`, which reads at most `MAX_INFLATED_XMP_BYTES + 1` bytes (16 MiB plus one) and never grows its output past that. A packet that inflates further is `ExportError::XmpRead` with the reason "compressed PNG XMP packet inflates past the 16 MiB carry limit". The constant's doc states the rationale: ordinary packets are kilobytes, this writer's JPEG export holds at most one APP1 segment of XMP (65,504 bytes after the 29-byte header, from its own length check) regardless, and 16 MiB is 1.6 percent of a 1 GiB budget.

`metadata_read_bytes` is replaced by `metadata_lease_bytes(policy, format)`, which the planner reads through `ExportShape`, so the whole metadata lifetime is in the schedule. Under `CarryFrom`, with `F` the source length and `A` the inflate allowance (16 MiB plus one for a PNG source, zero otherwise), the lease is `6F + 2A`, one standard JPEG XMP segment, the output profile's write bytes and a 1 MiB parser-state allowance. The doc comment breaks `6F` down; its `2F` for the image decoder's internal buffers is an assumed bound, not a measurement. After parsing, the lease settles to the parsed vectors' capacities plus the writer's copies, growing first if the bound missed. Under `Strip` the lease is the output profile's write bytes.

Parser-owned copies changed so the bound holds. The image decoder is dropped after it yields EXIF. JPEG segments are visited by a callback instead of collected into a vector, and IPTC payloads are counted first and stored at exact capacity. The JPEG writer builds its insertion buffer once at the leased size and appends the XMP, IPTC and ICC segments into it. The version 1 writers call the same append functions through their old wrappers, so their bytes are unchanged.

`increment7_tiled.rs` built its export shape by hand with zero metadata bytes. Under `Strip` the lease now includes the PNG output profile copies, so the shape comes from `metadata_lease_bytes`, and the schedule test still finds measured peak equal to planned peak in all 26 cases.

The new acceptance case `carried_metadata_bomb_stays_within_budget` carries metadata from a 1,326,197-byte PNG whose compressed XMP inflates to 1,342,177,280 bytes, under the 1 GiB budget, in a governed child under `/usr/bin/time`. It requires the export to be refused with the limit error, no output file, settled counters, and the child's RSS at or below the budget. It then carries a valid 2 MiB compressed iTXt payload (UTF-8 spaces, not XMP markup) in the same process under a fresh governor. A `debug_assert` in the JPEG writer checks that the insertion buffer's length equals the capacity the lease admitted.

Before the fix, in release:

```text
metadata-bomb: plan PressureDecision { path: Contiguous, peak_bytes: 16777216, ... steps: [] }
metadata-bomb: governor after the job MemorySnapshot { ... active_bytes: 0, peak_bytes: 16777216, granted_bytes: 20294775, returned_bytes: 20294775, ... active_leases: 0 }
metadata-bomb-governed: child peak RSS 2742173696 bytes
metadata-bomb: the compressed XMP bomb was not refused: Ok(())
```

The governor reported a 16,777,216-byte peak and settled while the process reached 2,742,173,696 bytes: the inflated packet and its iTXt copy were outside every lease. After the fix:

```text
metadata-bomb: refused: reading XMP from .../bomb.png: compressed PNG XMP packet inflates past the 16 MiB carry limit
metadata-bomb: governor at the end MemorySnapshot { ... active_bytes: 0, peak_bytes: 46824528, granted_bytes: 60456016, returned_bytes: 60456016, ... active_leases: 0 }
metadata-bomb: carried a 2 MiB packet into 2429780 bytes
metadata-bomb: governed process peak RSS 43827200 bytes, budget 1073741824
```

The refused job's plan was 47,967,314 bytes and its measured peak 46,824,528; the carried job's plan was 40,023,266 and its peak 38,880,480.

### Harness (round 2 caveats)

`run_child` fails when `/usr/bin/time` is missing for a measured child, with: `<role>: /usr/bin/time is missing, so the child's peak RSS cannot be measured; the RSS assertion is mandatory and the test fails rather than skip it`. A missing peak figure already failed. The RSS is printed before the exit status is checked, which is how the before-fix figure above was recorded. Every parent test calls `assert_parent`, which panics when `FOTELLA_INC7_ROLE` is set in its environment instead of returning. Neither failure path was executed here: this machine has `/usr/bin/time`, and this session could not launch Cargo with the variable set.

### Windows free disk (item 3)

No Windows target is installed in this toolchain, so a `GetDiskFreeSpaceExW` arm could not be compile-checked, and none was landed. Instead `MemoryError::TemporaryDiskUnmeasured { required_bytes }` names the case, and `fotella_core::disk_refusal` turns the zero-disk `InsufficientTemporaryDisk` into it when `free_disk_bytes` returned `None`. The app's version 2 export passes planning errors through it. A job that fits without spilling still runs. Test: `an_unmeasured_disk_is_its_own_refusal`.

### Application-wide ceiling (item 7, cheap half)

`ThumbLoader` decodes through `decode_governed`, which uses `decode_file_governed` and grows the lease by the downscaled buffer before allocating it, for cache misses and for every other edge, including the lightbox. A refusal waits once for jobs in flight (takes the job lock exclusively and lets it go) and retries; a second refusal is the error. The ungoverned `decode` remains for the version 1 export. Test: `decodes_lease_from_the_shared_governor`.

The lightbox Export exports the open stack when it holds a version 1 stack, as before. With no version 1 stack, which is how it holds a version 2 record, it calls `export_saved`, which the app's store sends through the governed plan and executor. A sidecar that cannot be read now reports its reason on Export instead of doing nothing. Test: `lightbox_export_of_a_version_2_record_exports_the_saved_record`. The version 1 governed policy is not attempted: it is Josh's decision.

### Verification

`cargo test --workspace` exit 0, every test binary passing (`increment7_budget` 8 passed in 356.81 s debug; `increment6_float_reference` 23 passed, 1 ignored; `render_version` 9 passed). `cargo clippy --workspace --all-targets` clean apart from the existing future-incompatibility note on the third-party `block` crate. Release `increment7_budget`: 8 passed in 39.09 s, synthetic RSS 481,198,080, byte-identical 87,490,120-byte PNGs, lease peak 577,003,584. `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs` exits 0.

## Open, with figures

| Item | Bytes |
|---|---|
| Gather `fx`/`fy` tables in `gather_padded_with_halo`, unleased | 40,992 for sharpen at edge 2560; about 47,360 for soft focus |
| Red-eye ellipse vector, unleased | 16 per region |
| Little CMS transform tables | Estimate category, unleased |
| Encoder state | Leased as a 1 MiB estimate. Corrected in revision 3: revision 2 called it a bound. No measurement or upstream proof supports that word |
| `render()` version 2 arm | Ungoverned whole-frame render; reachable, used only by tests |
| Version 1 byte path in the app | About 80 B/px across decode, apply and export; 1.9 GB at 24 MP |
| Thumbnail-generation decode | Leased in revision 3. The decoded pixels, once handed to the gallery, are outside the governor: a thumbnail at most 256 px on a side, a lightbox image at most 2560 px |
| Cached-thumbnail PNG decode | Unleased; a 256-edge thumbnail is at most 262,144 bytes of RGBA |
| `ThumbPool` decode (`fotella-thumb`) | Unleased. The app does not use `ThumbPool`; the bench does |
| Process memory | Resident set measured and asserted, not enforced by an OS limit |
| Spilled frame's retained tile lease | 104,857,600 at edge 2560, conservative: the tile buffer is freed after construction |
| Windows free-disk query | Not implemented. Revision 3 refuses a spilling job there with `TemporaryDiskUnmeasured`; a job that fits without spilling runs |
| Metadata parse state | Inside the metadata lease as a 1 MiB allowance (image decoder state, inflater window and tables), an estimate, not a measurement. The image decoder's buffers are charged at twice the source file, an assumed bound |
| PNG iCCP inflate on the version 1 route | `read_png_icc` still inflates without a cap. It runs only on the ungoverned version 1 export, which reads the source profile; the version 2 export never reads it |
| Colour-managed version 2 export | `decode_working_file` returns a contiguous frame at 16 B/px, 1,600,000,000 bytes at 100 MP, with no tiled form, so a profile-tagged source cannot be governed until a tiled ICC input transform exists. That transform is unscheduled. The app route assumes sRGB and retains the RGBA8 decode at 4 B/px, 400,000,000 bytes at 100 MP, which with the 2560-edge sharpen schedule leaves 96,738,240 bytes of a 1 GiB budget. |

## v1 byte path

The version 1 dispatcher, kernels and buffered writer are unchanged. `git diff --quiet HEAD` over `crates/fotella-edit/tests/goldens` and `render_version.rs` exits 0. SHA-256 of `render_v1_sha256/manifest.txt` is `be7b91faeebc39a2c5899db8209805cf8fd319c6b60d821bfd30debf2eb7d445`, the value Codex recorded at HEAD. No golden was regenerated.

## Debug runtime

In the debug profile `cargo test --workspace` uses, the acceptance test took 358.93 s in the final clean `cargo test --workspace` run (exit 0, no failures, clippy clean), against 178 s before this revision. The governed and oracle runs are now separate processes, and the streaming PNG writer tries five filters per row, which is slow unoptimised. In release the synthetic case took 38.9 s. Corrected in revision 3: revision 2 gave 38.9 s as the release time of the whole test. It applies only to the synthetic run recorded above; the supplied 2026-10-23 release run with the RAF case took 103.71 s.

## Reproduce

```text
cargo test --workspace
cargo clippy --workspace --all-targets
cargo test -p fotella-edit --test increment7_tiled -- --nocapture
cargo test --release -p fotella-edit --test increment7_budget -- --nocapture
cargo test -p fotella-app version_2 -- --nocapture
```
