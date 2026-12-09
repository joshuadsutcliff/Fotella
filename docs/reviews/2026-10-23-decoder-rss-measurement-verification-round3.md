# Decoder RSS measurement: independent verification, round 3

Verified 2026-10-23 against `5c2069b` by Kiro, the independent verifier. I verified round 2 and found the
single-channel DNG floor breach (D1) and the false pre-lease probe premise (section 9). Round 3 claims to
have closed both. This review checks that claim. The builder was Codex. Round 1 was attacked by Claude Code.

Everything below is from code I read and commands I ran on macos-build-host. Repo HEAD confirmed
`5c2069b6f51c4ac2f03fc3c86f26a08af44cb329`. HEAD commit time `1792763177`. Worker SHA-256
`d47ee68014862b983e02bb7cf20e1e6d45a622886b07e8f41a93749c4bcd835d`, equal to the report's recorded digest
and unchanged after I rebuilt from source (`cargo build` reported nothing to do, 0.57s, same hash). Worker
mtime `1792770308`, after the HEAD commit, so the provenance guard passes. The worker source shows as
uncommitted (` M`) in the working tree; that is the round 3 probe addition, and the built binary hashes to
the recorded digest, so the measured binary matches the source at HEAD. No file the builder owns was
modified. No git write was made.

## 1. Verdict

**Round 3 holds. Both round 2 blockers are closed on this corpus.** The single-channel DNG floor breach is
fixed: the variance guard plus the resulting fixed-term lift gives that line real cushion, and it survives a
fresh run that beats both the report's fresh maximum and its own guarded point. The false pre-lease premise
is gone: the report now measures the dummy-decode probe across all sixteen files, removes the fixed bootstrap
ceiling, and sizes the probe lease against source bytes, which is what I ruled round 2 it had to do.

One thing the report does not resolve, and must not be read as resolved: the probe lease is a 252 MiB fixed
floor driven by one DNG outlier, and whether the acceptance test fits 1 GiB depends entirely on how the
governor accounts for the probe lease during the pending-decode window. If the governor holds the probe lease
and the decode lease concurrently, 1 GiB fails on the probe lease alone. That is an open governor-design
decision, not a defect in the constants. I set it out in sections 4 and 6.

## 2. Variance guard check (task 1)

The guard is the one I asked for. I recomputed every row.

- `guarded_point = max_observed + spread` holds to the byte for all twelve rows. No row is off.
- Every guarded point sits at or above the fresh decode maxima the report cites: CR2 20.65 MP guarded
  155,238,400 over fresh 151,339,008; DNG1ch 47.44 MP guarded 221,986,816 over fresh 221,921,280; DNG3ch
  34.82 MP guarded 574,636,032 over fresh 572,899,328; RAF 103.37 MP guarded 459,276,288 over fresh
  456,114,176.
- Applying the guard did not move any constant below a round 2 value I accepted. I compared round 3 reserves
  against my round 2 accepted D-form constants at every measured size. Every round 3 reserve is at or above
  the round 2 reserve: CR2 80,609,284 vs 78,485,921 and 186,286,088 vs 183,101,048; DNG3ch 207,019,702 vs
  206,394,006, 241,443,143 vs 240,713,406, 689,563,410 vs 687,479,275; RAF 176,121,499 vs 175,708,609,
  326,508,498 vs 324,813,629, 553,742,246 vs 550,110,317. DNG1ch had no round 2 accepted value because I
  rejected it; it now carries a fresh positive four-point fit.

One observation does sit above a guarded point, and it needs stating precisely so it is not mistaken for a
breach. The report's own probe ladder records `leica-q2-14bit.dng` at 223,297,536 B max RSS, which is above
the DNG1ch 47.44 MP decode guarded point of 221,986,816. That probe figure is a `decode-dummy`-path
measurement (populated source mmap plus uninitialised plane capacity), not a `decode`-path measurement. The
decode guarded point governs the decode lease; the probe lease is a separate formula (section 4). So the
decode guarded point is not below any `decode`-path observation in the report. It is below a probe-path
observation, which is leased separately. That is correct, not a defect.

## 3. Fresh floor check on the two variants I rejected in round 2 (task 2)

I reran each highest-peak file twenty times with the builder's own harness, my own run count, and recorded
the max of kernel RSS and peak footprint per trial, as the harness does.

| Variant and file | My fresh runs | My fresh maximum B | Reserve B | My worst ratio |
|---|---:|---:|---:|---:|
| CR2, `josh/GY7A7702.CR2` | 20 | 151,322,624 | 186,286,088 | 1.231052 |
| DNG CFA 1ch, `cc0/leica-q2-14bit.dng` | 20 | 223,297,536 | 274,471,281 | 1.229173 |

Both clear 1.20. The CR2 reserve and the DNG1ch reserve I computed match the report's reserves to the byte
(186,286,088 and 274,471,281).

The single-channel DNG result is the one that settles round 2. My fresh maximum of 223,297,536 B is above the
report's fresh maximum of 221,921,280 B and above the guarded point of 221,986,816 B, yet the floor still
holds at 1.229. That is the fix working. In round 2 the DNG1ch line touched its observations at exactly 1.20
and broke on the first fresh run above the recorded peak. In round 3 the guard and the resulting fixed-term
lift (54,210,477 B, up from round 2's 34,525,053 B) carry about 23 percent cushion over the touched point,
so a fresh run above the guarded point no longer breaks the floor. This is the specific defect I raised and
the specific claim the builder was not allowed to self-report, and it is closed by my own measurement.

The 223,297,536 B value appeared once in twenty runs and equals the probe-ladder figure for the same file,
so it is a real high-water on this host, not noise. The floor holds against it.

## 4. Freeze or carry ruling per variant (task 3)

The plan's rule is observed high-water plus 20 percent. My round 2 margin ruling was that an exact fit times
exactly 1.20 has no variance cushion and must not be frozen, and that a line with a real fixed-term cushion
is safe to carry. Applying both:

| Variant | Formula (D form) | Ruling |
|---|---|---|
| CR2 CFA | `6,854,084 + ceil(4,345,412 * D / 1,000,000)` | **Carry provisional.** Holds on this corpus (my fresh ratio 1.231). Still two decoded sizes, so the fixed/slope split is unproven. Do not freeze until a third CR2 size exists. |
| DNG CFA 1ch | `54,210,477 + ceil(2,321,273 * D / 1,000,000)` | **Freeze candidate.** Four-point positive-intercept fit, and it survives my fresh run above its guarded point. The round 2 blocker is closed. I would freeze this one, with the residual note that all four bodies are not yet spread across many camera makes. |
| DNG LinearRaw 3ch | `ceil(3,300,360 * D / 1,000,000)` | **Carry provisional, admission-capped.** Zero fixed term is a nonnegative envelope, not a fit; the real intercept is negative. Safe at and below 34.822636 MP. Unproven above it. |
| RAF CFA | `44,625,964 + ceil(2,462,658 * D / 1,000,000)` | **Carry provisional.** Holds (my round 2 fresh RAF cleared, report's fresh ratio 1.214). Residual signs change, so the curvature is absorbed by the fixed-term bump, which is sound but rests on three sizes. |

What the governor must do when a variant's fit is provisional: for CR2 and RAF, the line is safe to lease on
this corpus, so the governor may use it, but it must treat sizes far above the largest measured point as
extrapolation and cap or flag admission there, because the fixed/slope split and the curvature are not pinned.
For three-channel DNG the governor must cap admission at or below 34.822636 MP until a larger point exists, or
accept extrapolation above that size as a documented residual risk. The envelope is a linear upper bound that
is only safe if per-sample cost does not rise above the largest measured ratio, and the corpus gives no
evidence above 34.82 MP.

The governor must also key reservation on decoder identity, not decoded shape. CR2, single-channel DNG, and
RAF all produce one U16 CFA channel yet carry different multipliers. The report's reservation key
`(decoder_identity, photometric_layout, channels, storage_kind)` is correct, and the probe record carries
`decoder_identity`, which I confirmed in the worker code.

## 5. Probe-lease attack (task 4)

The source-size RSS line `264,139,860 + ceil(4,077,292 * S / 1,000,000)` clears the high-water at every
corpus point. I recomputed all sixteen. The weakest ratio is 1.20000008 at `GY7A7559-Pano.dng`, matching the
report. Every other point is over-reserved, several by multiples.

Over-reservation at the small end is severe. The smallest source, `eos20d-raw.cr2` at 7,489,116 B, has a
probe high-water of 46,972,928 B and is leased 294,675,173 B, an over-reservation of 247,702,245 B, ratio
6.27. The fixed term alone is 264,139,860 B = 251.9 MiB. Every CR2 and RAF probe pays most of that fixed
floor for a cost the panorama DNG alone reaches, because the parent cannot know decoder identity before the
probe runs.

**Ruling: a 252 MiB fixed probe lease is not acceptable for a governor whose whole budget may be 1 GiB.** It
is a quarter of the budget spent before a single pixel is decoded, and it is driven by one three-channel DNG
outlier whose `decode-dummy` cost is dominated by the populated source mmap, which I established in round 2
(`RawSource::new` maps with `.populate()` and `MADV_WILLNEED`). Charging every probe the panorama's worst
case wastes most of the budget on CR2 and RAF.

The cheaper probe, given that the resident cost is dominated by the populated source mmap: size the probe
lease by the source mmap plus a bounded decoder working margin, not by a single corpus-wide worst-case line.
Two routes, in order of preference:

1. **Key the probe lease on decoder identity the same way the decode lease is keyed.** `get_decoder` reads
   the format hint from the source header before any pixel work (the probe already calls it). A CR2 or RAF
   probe can then lease against a much smaller per-decoder probe line instead of the panorama-driven line.
   The three-channel DNG path keeps the large lease because it genuinely needs it; CR2 and RAF stop paying
   for it.
2. **Stop faulting the whole source resident for the probe.** The 252 MiB floor exists because `.populate()`
   pre-faults the entire file. If the probe opened the source without `MADV_WILLNEED` prepopulation, the
   dummy pass would touch only the pages the header and dimension discovery need, and the probe lease would
   track header cost, not file size. This needs a rawler source-construction path that does not prepopulate,
   which rawler 0.8.0 does not expose on `RawSource::new`, so route 1 is the one available without a rawler
   change.

## 6. Acceptance-test budget arithmetic (task 6)

`hundred_megapixel_image_stays_within_budget` does not exist in the repo yet; it is an increment 7 test. I
computed the budget it would need from the settled constants and the representative 100 MP file, the
103.367232 MP RAF `_DSF3980.RAF` (11808 x 8754, source 105,414,880 B).

Components:

- RAF decode reserve at 100 MP: `44,625,964 + ceil(2,462,658 * 206,734,464 / 1,000,000)` = 553,742,246 B =
  0.516 GiB.
- Probe RSS lease at that source size: `264,139,860 + ceil(4,077,292 * 105,414,880 / 1,000,000)` =
  693,947,107 B = 0.646 GiB. The fixed term alone is 0.246 GiB.
- One float tile working set: a 2560 x 2560 RGBA F32 tile is 104,857,600 B = 100.0 MiB. (If the working set
  is instead the whole 100 MP frame as F32 RGBA, that is 1.540 GiB on its own, which exceeds 1 GiB before any
  lease; the tile store must work in bounded tiles, not a full float frame, for any budget to hold. That is a
  tile-store constraint the governor depends on.)
- Thumbnail share: one 256-edge RGBA8 thumbnail is 262,144 B = 256 KiB, negligible against the decode.

Totals, by how the governor accounts for the probe lease during decode:

| Accounting | Peak B | GiB | 1 GiB | 2 GiB |
|---|---:|---:|:--:|:--:|
| decode + tile + thumb, probe released before decode | 658,861,990 | 0.614 | fits | fits |
| max(probe, decode) + tile + thumb, probe lease upgraded to decode lease | 799,066,851 | 0.744 | fits | fits |
| probe + decode summed, probe lease held through decode | 1,352,809,097 | 1.260 | **fails** | fits |

The decisive number: the probe lease (0.646 GiB) plus the decode reserve (0.516 GiB) is 1.162 GiB before the
tile is added, so if the governor holds the probe lease concurrently with the authorized decode, **1 GiB
cannot pass on the probe lease plus decode lease alone**, and 2 GiB is required. If the governor releases or
upgrades the probe lease at the moment decode is authorized, so the two never sum, 1 GiB passes with 0.26 GiB
to spare.

The report's protocol text says "while authorization is pending, the parent counts the live worker's full
probe lease against the global budget" and "the open source and its file identity remain pinned through
decode." Read literally, the probe lease is held through decode, which is the summed case that fails 1 GiB.
The report does not state that the probe lease is released or converted when the decode lease is acquired.
**This is the one thing increment 7 must pin before the acceptance test can target 1 GiB:** the lease must be
an upgrade (hold the maximum of probe and decode, not the sum) so the probe lease and the decode allocation
do not both count at peak. With that upgrade rule, 1 GiB is achievable. Without it, the test must target 2
GiB, and the 252 MiB probe floor is the reason.

## 7. Corrected probe protocol vs the code (task 5)

The report says the `probe decode-dummy` command measures the rawler path and exits, and that increment 7
must add the wait-and-authorize phase without reopening the source. **That is achievable with rawler 0.8.0.**

I read the API. rawler exposes both `decode_dummy(rawfile: &RawSource)` and
`decode(rawfile: &RawSource, params: &RawDecodeParams)` (lib.rs:237 and lib.rs:218). Both take the open
source by shared reference and neither consumes it. `decode_dummy` is `LOADER.decode(source, params, dummy=true)`;
the full decode is `dummy=false`. So increment 7 can open one `RawSource`, call `decode_dummy` for the probe,
hold the process and the open source while the parent authorizes, then call `decode(&source, &params)` for the
full decode, all without reopening and without a second mmap. The dominant resident cost, the populated source
mmap, is paid once.

Obstacles to name, both bounded:

- The production path today uses `rawler::decode_file(path)` (rawler_adapter.rs:37), which builds a fresh
  `RawSource` internally (lib.rs:204, decoders/mod.rs:1103). Increment 7 must rewrite the worker to construct
  the source once and call the source-taking `decode`, not `decode_file`. This is a worker rewrite, not a
  rawler limitation.
- `decode` and `decode_dummy` each re-run `get_decoder` inside `decode_unsafe`, and the probe also calls
  `get_decoder` explicitly, so the header is parsed three times across probe plus full decode. That is CPU,
  not memory; the single open source is reused, so no second file load. Acceptable, worth noting so increment
  7 does not treat the probe's decoder identity as free to carry forward into the decode call.

## 8. What must be fixed before increment 7 starts

Blocking design decisions, not constant defects:

- **Pin the lease accounting rule.** The probe lease and the decode lease must not both count at peak. Make
  the decode lease an upgrade of the probe lease (hold the maximum, not the sum). Without this the acceptance
  test cannot target 1 GiB, by the arithmetic in section 6: probe 0.646 GiB plus decode 0.516 GiB is 1.162
  GiB before the tile.
- **Replace the single corpus-wide probe line with a decoder-keyed probe lease.** The 252 MiB fixed floor is
  driven by the panorama DNG and is wasteful for CR2 and RAF. Key the probe lease on the format hint the probe
  already reads (section 5). This also shrinks the summed-case peak if the summed rule is kept for safety.

Carryable as documented residual risk, settle later:

- Three-channel DNG above 34.822636 MP. Admission cap or documented extrapolation until a larger body exists.
- CR2's two-size fit. Add a third distinct CR2 size to pin the fixed/slope split.
- F32 output. No corpus file is F32; the D denominator already uses the storage element kind.
- Cross-OS behaviour. All round 3 rows came from one Apple host.
- Memory pressure above level 1. The governor leases against the max of RSS and footprint, which guards the
  compressed-page case.

## 9. What the builder got right that a careless reader would doubt

- The single-channel DNG line now survives a fresh run above its own guarded point (my 223,297,536 B, ratio
  1.229). In round 2 the same variant broke the floor on the first fresh run. The guard plus the fixed-term
  lift is the reason, and it is real, not a re-fit to a new maximum.
- Every guarded point reproduces to the byte as `max + spread`, every fresh ratio reproduces to the sixth
  decimal, and no round 3 constant dropped below a round 2 value I had accepted.
- The worker's production `decode` branch is untouched in the diff. The added `probe decode-dummy` command is
  gated on `FOTELLA_RAW_WORKER_PROBES=1` and exits 2 with `probes are disabled` when the variable is unset. I
  read the diff and the gate.
- The harness now refuses a stale worker in `provenance()`, which both the decode and probe paths call before
  launch, closing round 2's D2. The report's `/usr/bin/false` stale-worker check stopping before launch is
  consistent with that code path.
- rawler 0.8.0 really does expose a source-taking `decode` alongside `decode_dummy`, so the "no reopen"
  requirement is met by the API, not a hope.

[kiro 2026-10-23]
