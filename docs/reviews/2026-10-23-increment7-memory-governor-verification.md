# Increment 7 Memory Governor: Independent Verification

Date: 2026-10-23

Scope: uncommitted increment 7 work on HEAD `5c2069b`. I treated the supplied full-workspace, synthetic 100 MP, RAF, Clippy, and v1 golden results as prior evidence. I independently read the build and measurement records, audited the new call sites, falsified the tile equivalence test, checked the v1 tree against HEAD, and ran focused lower-budget probes.

## Verdict

**Met with caveats.** The named acceptance test runs the governed tiled path on a 100 MP frame, refuses the contiguous allocation, obtains its peak from the governor, balances leased bytes, and produces an output observed to be byte-identical to the contiguous reference. The equivalence suite detects a one-pixel tiled-kernel defect.

The wider increment 7 contract is incomplete. The planner can admit a job that its renderer cannot execute, several large owned buffers are outside the governor, the pressure steps are descriptions instead of actions, export retains full-frame and encoded buffers instead of streaming, and the application does not route full-resolution work through the shared governor. The test also creates an ungoverned multi-gigabyte oracle in the same process. Its name therefore overstates what it proves.

## Defects and Exact Corrections

### 1. High: the planner understates the tiled renderer's working set

For a 10000 by 10000 sharpen render with the default edge, `plan_float_work` reports `262,553,760` resident bytes. A 512 MiB probe accepted that plan, then `render_tiled` failed with:

```text
BudgetExceeded { requested_bytes: 104857600, active_bytes: 472145984,
                 budget_bytes: 536870912 }
```

The default-edge sharpen working set is:

| Allocation | Bytes |
|---|---:|
| Spilled input image's retained tile lease | 104,857,600 |
| Padded source, 2562 x 2562 x 16 | 105,021,504 |
| Source tile, 2560 x 2560 x 16 | 104,857,600 |
| Horizontal f64 scratch, 2560 x 2562 x 24 | 157,409,280 |
| Output tile requested at failure | 104,857,600 |
| Required leased total | 577,003,584 |

The plan counts one padded tile at 40 bytes per pixel. It omits overlapping input, output, and source-tile ownership. The decision is not executable under the budget it accepts.

**Correction:** derive a peak-live allocation schedule for each operation and require the planner to admit that peak before rendering. Select a smaller edge when it makes the schedule fit. If no edge fits, return `BudgetExceeded` during planning. Pass the selected edge and pressure actions into rendering instead of reconstructing defaults.

### 2. High: significant owned allocations bypass the governor

The current tiled and export path has unleased buffers that range from one row to more than the full 1 GiB budget. The material cases are quantified under Lease Accounting Findings.

**Correction:** acquire leases before every material allocation, hold them for the allocation's lifetime, and include encoder-owned capacity in the estimate or replace full-frame encoding with a scanline encoder. Add governed constructors for tile images, text masks, retouch frozen regions, and proxies. Do not attach a lease after allocation has succeeded.

### 3. High: pressure decisions do not perform pressure relief

`plan_image_work` and `plan_float_work` return steps such as eviction, serialization, proxy use, tiling, spill, and streaming. No executor applies those steps. The acceptance test manually constructs a spilled `TiledImage` with halo 16 even though its plan reports halo 1. The renderer does not consume the plan.

**Correction:** add one execution entry point that consumes the plan and performs each selected action. Eviction must release leases before the next acquisition. Serialization must prevent overlap. Proxy and tile dimensions must come from the accepted plan. Streaming must change the export allocation schedule.

### 4. High: the acceptance process itself is not bounded to 1 GiB

The governed phase stays within declared leases. The same test later builds its contiguous oracle outside the governor. At 100 MP, the source `LinearImage` is 1,600,000,000 bytes. The contiguous sharpen operation also holds a 2,400,000,000-byte `[f64; 3]` source and a 2,400,000,000-byte horizontal buffer. The known live set reaches about 6,400,000,000 bytes before export.

The test also allows the PNG files to differ if decoded channels differ by at most one. That assertion does not prove byte identity, although the reported run happened to produce identical bytes.

**Correction:** run the governed workload in a subprocess with an RSS sampler or OS memory limit. Generate the oracle in a separate process, or compare against a frozen digest produced independently. If byte identity is the contract, replace the tolerance fallback with strict encoded-byte equality.

### 5. Medium: grant and return event counts do not represent live leases

`MemoryLease::shrink_to` records a return event, and `upgrade_to` records a grant event. A single 800-byte lease shrunk and dropped reports one grant and two returns. A lease upgraded and dropped reports two grants and one return. Equal event counts in the 100 MP runs are accidental. The byte totals and zero active bytes are valid leak checks.

**Correction:** add an `active_leases` counter changed only by lease creation and final drop, or separate allocation-lifetime counters from byte adjustment events. Tests should require zero active bytes, equal granted and returned bytes, and zero active leases. Rename the existing event counters if they remain.

### 6. Medium: public compatibility paths can escape accounting

`decode_with_report` converts the governed decoded frame with `into_unleased`, and the `RawDecoder::decode` compatibility method returns that payload. `TiledImage::with_lease` allocates through `from_linear` before attaching a lease. Render and export APIs accept `None`, so production callers can bypass the governor.

**Correction:** require the leased frame and governed tile constructor on production paths. Restrict unleased conversion and optional-governor entry points to tests or explicitly named diagnostic APIs. Acquire the tile lease before `from_linear` allocates.

### 7. Medium: the application has no full-resolution governed call chain

`fotella-app` creates a governor for the thumbnail cache. It has no caller of `plan_float_work`, `render_tiled`, or `export_tiled_with_governor`. `IsolatedRawDecoder::new` can also create a separate default governor. The code proves isolated library behavior, not one application-wide ceiling.

**Correction:** inject one shared governor into decode, thumbnails, rendering, and export. Route the app's full-resolution action through plan, action execution, tiled render, and streaming export. Remove production creation of independent default governors.

### 8. Low: a rare spill setup error can leave a file behind

`spill_from_fn` creates the spill file before `try_clone`. If the clone fails, no `TileSpill` owns the path and its cleanup code never runs.

**Correction:** construct the cleanup owner immediately after file creation and write through its file handle. The clone is unnecessary.

### 9. Documentation: decoder probe constants are reproducible but not printed in their cited source

The build report says its probe lines come from the measurement report. That report contains the measurements and the unknown-decoder formula, but does not state the three decoder-specific probe formulas. Independent recomputation reproduces them exactly, so the constants hold and the attribution is incomplete.

**Correction:** add the per-decoder regression method and resulting coefficients to the measurement or build report. Do not describe unpublished derived values as lines already present in the source report.

## Falsification Result

I planted a defect in a different kernel from the build report's film-grain mutation. In the tiled soft-focus radial geometry, I changed the x sample coordinate from `x + 0.5` to `x + 1.5`.

The focused equivalence test failed with exit code 101 and this pixel-level message:

```text
softfocus (spill false): pixel 274 channel 0: tiled 0.54653996 vs contiguous 0.54652625 (diff 0.000013709068)
```

After reverting the mutation, the same test passed: one passed, zero failed. The restored SHA-256 of `crates/fotella-image/src/tiled.rs` is:

```text
a723d48a4b3aa6b9b75965befecacb20663864263a8d310ac29300356fc2b6df
```

That matches the pre-mutation hash. Hashes of every other audited builder file also match their pre-test values. No planted change remains.

## Lease Accounting Findings

The governor's byte accounting is active rather than cosmetic. `try_acquire` rejects an over-budget request, upgrades reserve only the delta, shrink and drop return bytes, and leases use RAII. The 512 MiB render failure returned to this snapshot:

```text
active_bytes: 0
peak_bytes: 472145984
granted_bytes: 577044544
returned_bytes: 577044544
grants: 4
returns: 4
```

I found no byte lease that survives an error path. The accounting covers only declared leases, so its peak is not a process-memory peak.

| Unleased or late-leased allocation | 100 MP byte figure | Can break 1 GiB? |
|---|---:|---|
| PNG RGBA8 output | 400,000,000 leased | No by itself |
| PNG encoded `Vec<u8>` | 191,573,240 observed, unleased | No with the known current buffers, but encoder capacity is unbounded by the governor |
| Export row conversion omitted from allowance | 30,720 at edge 2560 | No |
| JPEG RGB staging frame | 300,000,000, unleased | Possible with encoded output and encoder internals |
| Retouch frozen source at radius 0.5 | about 400,800,400, unleased | No by itself; it invalidates smaller admitted budgets |
| Gather x and y tables | 40,992 for sharpen; about 47,360 for soft focus | No |
| Text fill, distance, and outline masks | about 1,000,000,000 combined | Yes when other resident work remains |
| Planned 5000 x 5000 proxy sums, counts, output, and tile | about 1,404,857,600 | Yes |
| Contiguous sharpen oracle | about 6,400,000,000 | Yes |

The proxy function is not wired into the accepted path, which is why it does not affect the reported 609,745,920-byte governed peak. It would violate the budget when the stated pressure action becomes executable. The spilled `TiledImage` retains a 104,857,600-byte resident-tile lease after its construction tile is dropped. That is conservative phantom capacity and partially masks undercounted allocations; it does not make them accounted.

Temporary artifact confinement holds. The test sets `TMPDIR` to its unique work directory before creating spill or raw-frame paths. PNG paths are joined to the same root, export uses `create_new`, and comparisons read those explicit paths. The test cannot pass by reading or writing a result artifact outside that directory.

A smaller tile edge is handled: the equivalence test renders with edge 16. The planner cannot choose that edge. A deliberately smaller 512 MiB budget receives a typed error without leaking leased bytes, but only after the planner incorrectly approves the default edge.

## V1 Byte-Path Finding

The v1 byte path is untouched.

The `render.rs` diff has one existing-code hunk inside `render_float`. It factors the v2 operation loop into `render_float_ops` and adds v2 tiled planning and rendering APIs. The `render()` match arm that selects `RenderVersion::V1` is unchanged. No new call from that arm reaches the float path.

All 39 tracked files under `crates/fotella-edit/tests/goldens/`, plus `render_version.rs`, are byte-identical to HEAD. The working-tree and HEAD SHA-256 for the golden manifest are both:

```text
be7b91faeebc39a2c5899db8209805cf8fd319c6b60d821bfd30debf2eb7d445
```

I did not regenerate any golden.

## Constant Traceability Result

| Constant or formula | Source ruling |
|---|---|
| `DEFAULT_TILE_EDGE = 2560` | Stated hand choice. Its 104,857,600-byte RGBA32F tile arithmetic holds. It is not measured. |
| `DEFAULT_TILE_HALO = 16` | Stated hand default. Kernels request their own halos. It is not measured. |
| RGBA32F pixel = 16 bytes | Type-derived from `[f32; 4]`. |
| Thumbnail budget divisor 8 | Stated policy choice. It is not measured. |
| Sampler cushion 2,097,152 | Traces to the reported 2 MiB page-touch cushion and remains provisional. |
| DNG linear cap 34,822,636 | Traces to the largest measured three-channel case authorized by the round 3 ruling. |
| CR2 decode `6,854,084 + ceil(4,345,412D / 10^6)` | Exact match to the measurement report. |
| DNG CFA decode `54,210,477 + ceil(2,321,273D / 10^6)` | Exact match. |
| DNG linear decode `ceil(3,300,360D / 10^6)` | Exact match within the frozen cap. |
| RAF decode `44,625,964 + ceil(2,462,658D / 10^6)` | Exact match. |
| F32 use of decode formulas | Disclosed provisional substitution by element size. The source has no F32 measurements. |
| Unknown probe `264,139,860 + ceil(4,077,292S / 10^6)` | Exact match to the measurement report. |
| CR2 probe `47,411,037 + ceil(1,212,797S / 10^6)` | Reproduced from the report's samples using OLS, worst positive residual, 1.20 multiplier, and ceiling. The report does not print this formula. |
| DNG probe `189,430,330 + ceil(4,796,839S / 10^6)` | Reproduced by the same method. The report does not print it. |
| RAF probe `44,950,829 + ceil(2,392,980S / 10^6)` | Reproduced by the same method. The report does not print it. |
| `CHUNK_PIXELS = 65,536` | Disclosed engineering choice. It is not measured. |
| Test budget 1,073,741,824 | Exact 1 GiB arithmetic. |

No implemented numeric constant conflicts with the measurement evidence or Kiro's round 3 freeze ruling. The build report's claim that the measurement report contains the decoder-specific probe lines is wrong. It contains the data from which they can be derived.

The build report's statement that the RAF case was never run is now stale. The supplied later run passed. That changes the evidence record, not the code.

## Acceptance-Test Ruling

**The plan row 7 acceptance test is met with caveats.** The literal test `hundred_megapixel_image_stays_within_budget` passes and makes a meaningful contiguous-path check: 100,000,000 pixels at 16 bytes require 1,600,000,000 bytes, which a 1,073,741,824-byte governor refuses. Its `609,745,920` peak comes from `governor.snapshot()`, not a comment. The supplied RAF result provides a second large real-image case.

The test proves that the allocations instrumented by this path stay under the governor's ceiling. It does not prove total resident memory stays under that ceiling, and its same-process oracle exceeds it by several gigabytes. The lower-budget probe proves that planning is not a sound admission test. The PNG assertion permits one channel code of drift.

For the acceptance claim to hold without caveats, the governed workload needs process-level RSS enforcement, complete or conservatively bounded leases, executable pressure decisions, strict output equality, and an oracle isolated from the governed process.

True streaming export belongs to increment 7 because row 7 calls for tiled full export and the pressure order ends in stream encode. Executable eviction, serialization, proxy degradation, and tiling also belong to increment 7 because the row names them as the mechanism for staying under budget. Application wiring is not required to demonstrate the literal test function, but the plan promises one application-wide budget and provides no later integration increment. It must land before increment 8. Managed display conversion itself belongs to increment 8.

## What Must Land Before Increment 8

The cheapest safe sequence is:

1. Fix planner arithmetic and select a tile edge from the true operation peak. Add the 512 MiB sharpen case as a planning test.
2. Make the accepted plan executable. Use its tile edge and halo, and perform eviction and serialization before new acquisitions.
3. Put text masks, proxy buffers, retouch frozen regions, and export staging under leases. Acquire before allocation.
4. Replace full-frame export staging with scanline PNG and JPEG encoding, or prove a conservative encoder bound and lease it until streaming lands.
5. Route the application through one injected governor for decode, thumbnails, render, and export. Remove independent production governors and unleased escape paths.
6. Split the 100 MP oracle from the governed process, enforce or sample process RSS, and require strict PNG bytes.
7. Correct the lease event invariant and add an active-lease count.

Items 1 through 6 must land before increment 8 starts. Item 7 can accompany them and is cheap. The remaining measurement residuals from round 3, including F32 output, additional operating systems, pressure above level 1, DNG above 34.82 MP, and a third CR2 size, can remain documented risks while the frozen bounds retain their stated scope.

## What the Builders Got Right

The governor rejects over-budget acquisition and returns leased bytes on the tested render error path. The tile equivalence test is sensitive to a small geometry defect and reports the exact operation, spill mode, pixel, channel, values, and difference. The 100 MP contiguous admission check is non-vacuous. Temporary files are rooted under a unique test directory. The v1 dispatcher, goldens, and manifest were preserved byte for byte. The frozen decoder formulas match the authorized measurement record, including the cap on three-channel DNG. The supplied synthetic and RAF runs returned every granted byte and produced byte-identical PNGs in those executions.
