# Decoder RSS measurement: independent verification, round 2

Verified 2026-10-23 against `5c2069b` by Kiro, the independent verifier for round 2 of the measurement
that gates increment 7. The builder was Codex. Claude Code attacked round 1. This review attacks round 2.

Everything below is from code I read and commands I ran on macos-build-host. Repo HEAD confirmed
`5c2069b6f51c4ac2f03fc3c86f26a08af44cb329`, working tree clean apart from the deliberate untracked
bootstraps and the four measurement files. Workspace tests: 509 passed, 0 failed, 3 ignored, with
`--features rawler`. Worker SHA-256 from my run of `scripts/verify-decoder-rss.sh` was
`829e8674892fc24315d6bf944c798e0c1198cee13cdcdd2c7cda4d02056858ba`, equal to the report's recorded digest.
Memory pressure level was `1` at both verifier endpoints. No file the builder owns was modified. No git
write was made. One throwaway example I built to measure the probe path was deleted; the tree is back to
its original untracked set.

## 1. Verdict

**Holds with corrections.** The arithmetic is exact to the byte, I reproduced every fit, residual, envelope,
and governor constant independently, the provenance the report lists is really recorded, and the variant
assignment is correct. Two things are wrong. The single-channel DNG reservation breaks the plan's 20 percent
floor on a fresh run of a real corpus file, the same class of defect round 1 found for CR2 and that round 2
did not close for this variant. The pre-lease probe section rests on a false premise about the decoder API
and proposes a bootstrap ceiling that cannot exist, which I confirmed by measurement.

## 2. Defects

### D1. Single-channel DNG under-reserves on a fresh run. Blocker.

The report records the 23.384 MP single-channel DNG (`adobe-5d3-cfa-16bit.dng`) high-water at 135,102,464 B
and sets `DNG CFA 1ch` to `34,525,053 + ceil(2,728,317 × D / 1,000,000)`, reserve 162,122,983 B at that
size, exactly 1.20000 over the recorded peak.

I ran that file 20 more times with the builder's own harness. Max 135,118,848 B. A separate 3-run harness
pass hit 135,151,616 B. Both exceed the recorded 135,102,464 B. Against the report's reserve:

```
162,122,983 / 135,151,616 = 1.199564   (below the required 1.20)
162,122,983 / 135,118,848 = 1.199855   (below the required 1.20)
```

The two-point fit passes exactly through the two recorded observations, so multiplying by 1.20 leaves zero
slack to absorb run-to-run variance. Any fresh run above the recorded max breaks the floor, and a fresh run
is already above it. This is D1 and D2 from round 1 reappearing on a variant round 2 did not patch. Round 2
fixed CR2 by carrying the round 1 union peak 152,584,192 B, which creates a one-time cushion for that one
size, but did not treat the underlying cause for any variant: an exact fit times exactly 1.20 has no
variance margin.

**Correction.** Do not freeze a per-variant line whose margin over its own touched observation is exactly
1.20. Add an explicit variance guard before the margin: take the per-size reserved value as
`max_observed_high_water + spread`, where `spread` is the measured run-to-run range for that size (for this
file the range across my 20 runs was 135,118,848 − 134,725,632 = 393,216 B), then apply 1.20. A corrected
two-point fit that carries my higher observation is
`34,460,792 + ceil(5,461,903 × N / 1,000,000)` in `N` form, but that alone still touches the observation and
will break on the next higher run. The guard, not a re-fit to the new max, is the fix. The cheapest durable
settlement is D5 below: a third distinct size for this variant plus the variance guard.

### D2. The harness does not assert the worker is newer than HEAD. Minor.

`scripts/verify-decoder-rss.sh` guards against a stale binary: it reads HEAD commit time and worker mtime and
exits if `we < he`. The harness, `measure-decoder-rss.rs`, records `worker_mtime_unix_seconds` (line 394) and
`repo_head` (line 417) but never compares them. A run against a worker older than HEAD would record honest
provenance and still produce numbers, and only a reader cross-checking the two fields would notice. The
report's recorded mtime 1792766500 (2026-10-23 08:41:40 −0600) is after the HEAD commit, so this run is
clean, but the harness alone does not prove it.

**Correction.** Have the harness refuse to run, or stamp a loud warning in each row, when
`worker_mtime_unix_seconds` is older than the HEAD commit time it already reads.

## 3. Model shape ruling

The report fits `peak = fixed + per_sample × N` per variant. For CR2, single-channel DNG, and RAF the fixed
term is a real worker baseline, not an artifact. My probe measurements confirm a fixed cost that does not
scale with pixels: the smallest CR2 (8.49 MP) decodes at 63.8 MB, far above `per_sample × N` alone. Collapsing
to a single `ceil(D × t/10)` multiplier, which I computed for all four variants, over-reserves badly at the
fixed-baseline small sizes: it drives RAF at 57 MP to 1.49 and single-channel DNG at 23 MP to 1.45, wasting
budget the acceptance test must fit inside. So the two-term shape is the right model. Keep it.

The objection that a two-point fit's `fixed` term is "an artifact of two samples" is correct as a statement
about confidence, not about shape. Two points cannot distinguish the true baseline from the true slope. The
remedy is a third size per variant, not a different functional form. Until that third point exists, carry the
two-term line with the variance guard from D1 and treat the constants as provisional, which the report already
says.

**Constants I would hand the governor** (D form, `D` = stored payload bytes = `width × height × channels ×
element_bytes`, element_bytes 2 for U16, 4 for F32):

| Variant | Formula | Status |
|---|---|---|
| CR2 CFA | `5,471,700 + ceil(4,301,756 × D / 1,000,000)` | holds on this corpus, provisional on two sizes |
| DNG CFA 1ch | `34,460,792 + ceil(2,730,952 × D / 1,000,000)` after adding the variance guard, then re-margin | **do not freeze**: breaks on fresh run without the guard (D1) |
| DNG LinearRaw 3ch | `ceil(3,290,385 × D / 1,000,000)` | holds, envelope ruling below |
| RAF CFA | `45,334,011 + ceil(2,441,665 × D / 1,000,000)` | holds on this corpus, provisional on curvature |

The report's `DNG CFA 1ch` constant `34,525,053 + ceil(2,728,317 × D / 1,000,000)` is the one I would not
hand to the governor as written. Everything else reproduced exactly and clears 1.20 against my runs:

```
CR2        min ratio 1.20000  (headroom 13,080,993 B at 8.49 MP)
DNG3ch     min ratio 1.20000  (headroom 40,096,406 B at 34.82 MP)
RAF        min ratio 1.20539  (headroom 93,733,997 B at 103.37 MP; my fresh 456,376,320 B still clears)
DNG1ch     min ratio 1.19956  FAIL at 23.38 MP against my fresh 135,151,616 B
```

A note the governor author must not miss: CR2, single-channel DNG, and RAF all decode to the same FTRW shape,
`Cfa / 1 channel / U16`, yet carry different multipliers. I confirmed this from the harness rows (all three
report `photometric=Cfa`, `channels=1`, `pixel_kind=0`). The governor cannot key its multiplier on the decoded
shape alone. It must key on the decoder that produced the frame (Canon CR2, DNG, Fujifilm RAF), which means
the probe record has to carry decoder identity, not only width, height, channels, and pixel kind.

## 4. Three-channel DNG envelope ruling

The unconstrained least-squares fit is `-27,777,882.234 + 5.739530454 × N`, which I reproduced. The negative
fixed term is invalid for a governor, so the report substitutes a nonnegative envelope with fixed 0 and
5.483974351 B per logical sample, touching the large point. I checked that envelope against all three points
before the margin:

```
10.45 MP (N=31,363,200):  envelope 171,994,984 vs obs 166,297,600  over +5,697,384 B  (3.4%)
12.19 MP (N=36,578,304):  envelope 200,594,481 vs obs 167,018,496  over +33,575,985 B (20.1%)
34.82 MP (N=104,467,908): envelope 572,899,328 vs obs 572,899,328  over 0 B           (touches)
```

The envelope clears all three observations before the margin and sits exactly on the largest. After the 1.20
margin, every measured point is reserved at or above 1.20, and against my fresh runs the min ratio is 1.20000
at the large point with 40,096,406 B of headroom. The envelope is safe at and below the largest measured size.

Is it safe for a size the corpus does not contain? Above 34.82 MP the envelope extrapolates as a straight line
through the origin and the largest point. The three measured per-sample ratios are 5.30, 4.53, 5.48, so the
cost per sample is not monotonic and the largest measured ratio is at the largest point, which the envelope
slope matches. That makes the envelope a safe linear upper bound only if the real per-sample cost does not
rise above 5.48 at larger sizes. The corpus gives no evidence either way above 34.82 MP. The 1.20 margin is
the only cushion, and it is a multiplicative cushion, so it holds at larger sizes only if the per-sample cost
stays within 1.20 × 5.48 of the actual. **Ruling: the envelope is the correct nonnegative substitute for a
negative fixed term and is safe across the measured range. It is unproven above 34.82 MP. The governor must
either cap three-channel DNG admission at or below the largest measured size until a larger point exists, or
accept extrapolation as a documented residual risk.** The report already flags three-channel DNG as needing
more bodies and sizes, which is the right call.

## 5. RAF residual ruling

The report adds 6,203,645 B, the worst positive residual, to the fitted fixed term before the margin. I
reproduced the least-squares fit `31,574,697.243 + 4.069440474 × N` and its residuals in ascending size:
`+6,203,645; −10,309,318; +4,105,673`. The arithmetic checks: `(31,574,697.243 + 6,203,645) × 1.20 =
45,334,011`, which is the report's RAF fixed constant, and `4.069440474 × 1.20 = 4.883329`, which is the
report's per-sample 4,883,330 to rounding.

Adding the worst positive residual to the fixed term is a sound way to absorb curvature when the residuals
change sign, because it lifts the whole line to sit above the worst under-prediction regardless of where that
under-prediction falls. The sign changes (`+ − +`) mean no single slope fits all three points, so a residual
bump plus the margin is the honest conservative move. I confirmed it clears my fresh runs: my RAF 103 MP
high-water was 456,376,320 B, above the report's recorded 456,327,168 B, and the RAF formula still reserves
550,110,317 B there, ratio 1.20539. **Ruling: the RAF absorption method is correct and the result holds,
including against a fresh run that beats the recorded peak.** The reason RAF survives a fresh high and
single-channel DNG does not is exactly the residual bump: RAF carries cushion above its touched points,
single-channel DNG does not.

## 6. Margin definition ruling

The plan says observed high-water plus 20 percent. Rule as written and intent diverge by variant.

- CR2 and single-channel DNG: the two-point line passes through both observations, so ×1.20 is exactly 20
  percent over each measured point. Satisfies the rule as written. Fails the intent, because the intent of a
  safety margin is to survive the next real run, and with zero slack it does not (D1).
- Three-channel DNG: ×1.20 is applied to an envelope already above two of three observations, so the true
  margin over those observations is larger than 20 percent (42.9 percent at 12.19 MP). Over-satisfies the
  rule. The margin at an unmeasured larger size is unknown.
- RAF: ×1.20 is applied to fit plus worst positive residual, so the true margin over observations exceeds 20
  percent at measured points. Over-satisfies the rule.

**Ruling: the formulas satisfy the plan's rule as written for all four variants at the measured sizes, except
single-channel DNG once a fresh run is admitted. They satisfy the intent for three-channel DNG and RAF, and
fail the intent for CR2 and single-channel DNG because the margin has no variance cushion on a touched point.**

## 7. Harness provenance check

Every field the report lists is really populated, and the digest is real, not a constant.

- `worker_sha256` (lines 375 to 392): shells `/usr/bin/shasum -a 256` on the canonicalized worker path and
  takes the first whitespace field. The value in my run matched the verifier script's independent `shasum` of
  the same binary, so it is a real digest of the launched worker.
- `repo_head` (lines 402 to 422): real `git rev-parse HEAD`. My run carried `5c2069b6...`, equal to actual
  HEAD.
- `worker_mtime_unix_seconds` (lines 394 to 400): real mtime from file metadata.
- `worker_path` and `worker_path_source` (lines 423 to 429): reports `FOTELLA_RAW_WORKER` versus
  `derived_release_path` honestly, so a swapped worker is visible.
- observed high-water (lines 201 to 207): `[maximum_resident_set_size_bytes, peak_memory_footprint_bytes]
  .into_iter().flatten().max()`, the larger of the two kernel metrics for that trial, as the report states.
- run count parameterized (lines 77 to 81 for `--runs`, line 107 `for run_number in 1..=runs`), file list
  parameterized (line 87, every non-flag argument). The report's commands match.
- `macos_memory_pressure_level` (lines 435 to 443): real `sysctl kern.memorystatus_vm_pressure_level`. My
  runs recorded `1`.

The one gap is D2: the harness records mtime and HEAD but does not compare them.

## 8. Variant assignment check

Correct. The variant comes from the decoded FTRW layout and channel count, not the extension. From the harness
rows I read:

```
iphone12pro-8bit.dng   layout=LinearRaw ch=3 kind=0   4032x3024   make=Apple model=iPhone 12 Pro
adobe-5d3-rgb-*.dng    layout=LinearRaw ch=3 kind=0   3960x2640   make=Canon
GY7A7559-Pano.dng      layout=LinearRaw ch=3 kind=0   9371x3716   make=Canon
iphone6s-16bit.dng     layout=Cfa       ch=1 kind=0   4032x3024   make=Apple
adobe-5d3-cfa-16bit.dng layout=Cfa      ch=1 kind=0   5920x3950   make=Canon
```

The iPhone 12 Pro DNG decodes to three-channel LinearRaw despite its `8bit` filename, and rawler writes it as
`U16` (pixel kind 0). No file is in the wrong variant group. Two DNGs sit in the single-channel CFA group and
three DNGs sit in the three-channel LinearRaw group purely on decoded layout, which is what the report claims.
The only caveat is the one in section 3: decoded shape does not uniquely pick a multiplier, so the governor
must also carry decoder identity.

## 9. Pre-lease probe ruling

The report says the governor cannot lease before a worker reads the source, proposes a phased protocol where
the worker parses metadata under a small bootstrap ceiling, returns a bounded record, and waits in the same
process for the parent to authorize decode. It asserts a rawler API that decodes pixels while discovering the
fields does not meet the pre-allocation requirement, implying no lighter path exists.

That premise is **wrong**, and the bootstrap ceiling it proposes **cannot exist** as described. I read the
rawler 0.8.0 API and measured the lighter path.

- rawler exposes `decode_dummy` (`lib.rs:237`), which calls `raw_image(file, params, dummy=true)`, and
  `get_decoder` plus `raw_metadata` (`decoders/mod.rs:339`). So a dimensions-discovering path without
  materializing pixels does exist.
- `raw_metadata` returns `RawMetadata`, which carries `exif`, `make`, `model`, `lens`, `unique_image_id`,
  `rating` and **no width, height, or cpp** (`decoders/mod.rs`, struct definition). It is insufficient for the
  governor on its own.
- `decode_dummy` returns a `RawImage` with correct `width`, `height`, `cpp`, `photometric`, and `bps` and a
  zero-length data buffer. The dummy branch of `alloc_image` calls `PixU16::new_uninit`, which is
  `Vec::with_capacity(width × height)` (`pixarray.rs:76`): it reserves the full plane capacity as untouched
  virtual memory but writes no pixels.

So the right probe is `decode_dummy` (dimensions, no pixels), not a hand-rolled metadata parse. But measuring
it kills the bootstrap-ceiling idea. I built a throwaway example, ran it under `/usr/bin/time -l`, then deleted
it:

```
dummy  RAF 103 MP (_DSF3980.RAF, 105 MB on disk):  maximum resident set size 246,759,424 B
full   RAF 103 MP:                                 maximum resident set size 456,065,024 B
dummy  CR2 8.5 MP (eos20d-raw.cr2, 7.5 MB on disk): maximum resident set size  46,694,400 B
full   CR2 8.5 MP:                                  maximum resident set size  63,799,296 B
```

`RawSource::new` memory-maps the source with `.populate()` and `MADV_WILLNEED` (`rawsource.rs:29 to 40`),
which faults the whole file into resident memory before any decode. So the dummy probe's RSS scales with the
**file size**, not just the header. The 103 MP RAF probe sits at 246 MB resident, which is larger than the
full decode of the 8.5 MP CR2 at 64 MB. A single fixed small bootstrap ceiling cannot be both above every
metadata parse and below every full decode: the metadata parse of a large compressed file already exceeds a
small file's full decode. The report's "small bootstrap ceiling" is not achievable with this source-loading
strategy.

Attacking the three sub-questions the task names:

- Is the bootstrap ceiling always smaller than every real decode? No. The dummy probe of the 103 MP RAF (246
  MB) exceeds the full decode of the 8.5 MP CR2 (64 MB).
- Can the metadata parse itself exceed the ceiling? Yes, for the same reason: the mmap-populate of a 105 MB
  source is itself most of the probe cost, and it is unbounded by any fixed ceiling because corpus files will
  grow.
- Does keeping the process alive while the parent decides create an unaccounted resource? Yes. Between probe
  and authorization the worker holds the populated mmap resident, so the parent must account for a live
  process whose RSS is already file-size-scaled, times the number of concurrent pending leases. The report's
  protocol does not budget for that resident probe cost; it treats the probe as near-free.

**Ruling: the pre-lease probe design does not hold.** A correct design keys on two facts the report missed:
the probe's resident cost is dominated by source loading, not header parsing, and rawler already gives
`decode_dummy` for dimension discovery. The simpler design that meets the plan's "reject unknown dimensions
before allocation" requirement is: (1) the worker opens the source and calls `decode_dummy` to get width,
height, cpp, photometric, and decoder identity, computes `D` with checked arithmetic, and emits a bounded
record, rejecting zero or overflowing dimensions before any pixel allocation; (2) the governor's probe lease
must itself be sized against a probe multiplier derived from source file size, not a fixed ceiling, because
the populated mmap is resident during the probe; (3) the worker holds one process and one open source from
probe through decode so the file cannot change underneath the lease, and the parent counts the probe's
resident cost against the budget for the whole pending window. The phased protocol's single-process,
single-source idea is sound. Its fixed-ceiling assumption and its claim that no pixel-free API exists are not.

## 10. What must be settled before increment 7 lands

Blockers, must settle first:

- **D1, single-channel DNG floor breach.** Cheapest settlement: add the variance guard from D1 and a third
  distinct single-channel DNG size, then re-fit and re-margin. Without this the governor under-reserves a real
  corpus file today.
- **Pre-lease probe cost model (section 9).** Cheapest settlement: measure `decode_dummy` RSS across the
  corpus as a function of source file size (I have the two endpoints; a full ladder is one short harness run),
  fit a probe-lease formula on source bytes, and replace the fixed bootstrap ceiling with it. The governor
  cannot lease safely before this exists, because the probe itself allocates.

Carried as documented residual risk, settle later:

- **Two-size fits for CR2 and single-channel DNG.** Settle by adding one more distinct size per variant.
  Carryable because the margin holds on the measured corpus once D1's guard is in place; the risk is only that
  the fixed/slope split is imprecise.
- **Negative fixed term for three-channel DNG.** Settle by adding a second large body and a second mid body so
  a positive shared fixed term can be fit. Carryable behind the envelope plus the admission cap in section 4.
- **F32 output.** Settle by running the ladder once a float decode path exists. Carryable because no corpus
  file is F32 today; the D denominator already uses the storage element kind, so the arithmetic is ready.
- **Cross-OS behavior.** Settle in three-OS CI with the same harness, which the plan already schedules.
  Carryable because increment 7's acceptance test runs on one host.
- **Memory pressure above level 1.** Settle by re-running under induced pressure, where the footprint metric
  guards the compressed-page case the report already designed for. Carryable because the governor leases
  against the max of RSS and footprint.
- **Production sampler overshoot.** Settle by instrumenting the real RSS sampler against a decoder, not a
  page-touching probe. Carryable because the report adds a 2 MiB ceiling cushion and keeps a recoverable kill
  path.

## 11. What the builder got right that a careless reader would doubt

- Every byte of the four fits, the three-channel envelope, the RAF residual bump, and all four governor
  constants reproduces exactly from the ladder table. I recomputed each from scratch with exact rational
  arithmetic.
- `worker_sha256` is a real digest of the launched binary, not a baked constant, and it matched the verifier
  script's independent hash of the same worker.
- Observed high-water really is the max of kernel RSS and peak footprint per trial, so a compressed-memory run
  where resident size falls is still guarded.
- The variant assignment really comes from decoded layout and channel count. The iPhone 12 Pro DNG is
  three-channel LinearRaw despite its `8bit` filename, exactly as claimed.
- CR2 and RAF hold against fresh runs that beat the report's recorded peaks (my CR2 and RAF highs both cleared
  their formulas), because those lines carry cushion. The report was honest that the single-channel DNG line
  is thin.
- The report freezes no constant and labels the three-channel DNG line a conservative multiplier rather than a
  credible baseline fit. That restraint is correct and a careless reader might mistake it for indecision.

[kiro 2026-10-23]
