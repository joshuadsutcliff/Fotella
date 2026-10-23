# Decoder worker memory model, 2026-10-23

## Scope

Round 3 adds a variance guard to every decode point, expands single-channel DNG to four decoded sizes,
checks each provisional constant against twenty fresh runs, and measures rawler's dummy-decode probe across
the full corpus. Nothing in this report is frozen.

The four decode variants are Canon CR2 CFA, Fujifilm RAF CFA, single-channel DNG CFA, and three-channel DNG
LinearRaw. Every decoded frame measured here uses FTRW pixel kind 0, `RawPixels::U16`.

```text
N = width * height * channels
E = storage element bytes from the FTRW pixel kind: U16 = 2, F32 = 4
D = N * E
```

`bits_per_sample` does not select `E`. Products, sums, and rounded division require checked `u64`
arithmetic.

## Code and provenance

The worker now has a measurement-only command:

```text
FOTELLA_RAW_WORKER_PROBES=1 fotella-raw-worker probe decode-dummy FILE
```

It opens one `rawler::RawSource`, gets `Decoder::format_hint()` from that source, calls `decode_dummy`, and
prints width, height, channels, photometric layout, declared bits, anticipated storage kind, and decoder
identity. The gate matches the existing containment probes. With the environment variable absent, the
command returns `probes are disabled`. The production `decode` branch and FTRW v1 path are unchanged.

The measurement harness gained `--probe`. It launches that gated command through `/usr/bin/time -l` and
records maximum RSS, peak memory footprint, source bytes, the probe record, and binary provenance. The
normal decode mode now reads HEAD's commit timestamp and refuses a worker whose mtime predates it. A check
with `/usr/bin/false` as the selected worker stopped with the expected stale-worker error before launch.

All round 3 rows carry:

| Item | Value |
|---|---|
| Repo HEAD | `5c2069b6f51c4ac2f03fc3c86f26a08af44cb329` |
| HEAD commit time | `1792763177` |
| Worker SHA-256 | `d47ee68014862b983e02bb7cf20e1e6d45a622886b07e8f41a93749c4bcd835d` |
| Worker mtime | `1792770308` |
| Worker path | `/Users/josh/Github/fotella/target/release/fotella-raw-worker` |
| Host | macOS arm64 |
| Memory pressure | level `1` in every round 3 row |

The corpus remained read-only under `/Users/josh/Fotella-Corpus/raw`. Hermes hash-checked the two added DNG
files against the publisher manifest on 2026-10-23.

## Variance guard

For each file, the range is its largest minus smallest kernel-accounted observed high-water across the
recorded round 2 harness and verifier trials, Kiro's rechecks, and the round 3 ladder. At a decoded size with
several files, `spread` is the largest within-file range. This keeps camera-body differences in the size's
maximum while treating run variance as the guard. Kiro's reviewed 20-run Adobe DNG range is included.

Round 1 polling rows lack kernel maximum RSS and peak footprint. Their maxima remain part of the historical
union, while their sampled lows do not set a kernel variance range. Round 3 exceeded the old CR2 union high,
so that exception no longer changes a guarded point.

Each point passed to a fit is:

```text
guarded_point = max_observed_high_water + spread
required_reserve_at_point = 1.20 * guarded_point
```

The ladder inputs are:

| Variant | MP | Max observed B | Spread B | Guarded point B |
|---|---:|---:|---:|---:|
| CR2 CFA | 8.486560 | 65,404,928 | 1,769,472 | 67,174,400 |
| CR2 CFA | 20.646144 | 152,731,648 | 2,506,752 | 155,238,400 |
| DNG CFA 1ch | 12.192768 | 84,213,760 | 2,867,200 | 87,080,960 |
| DNG CFA 1ch | 15.253504 | 94,535,680 | 98,304 | 94,633,984 |
| DNG CFA 1ch | 23.384000 | 135,184,384 | 458,752 | 135,643,136 |
| DNG CFA 1ch | 47.443968 | 221,839,360 | 147,456 | 221,986,816 |
| DNG LinearRaw 3ch | 10.454400 | 166,379,520 | 425,984 | 166,805,504 |
| DNG LinearRaw 3ch | 12.192768 | 168,493,056 | 8,011,776 | 176,504,832 |
| DNG LinearRaw 3ch | 34.822636 | 572,899,328 | 1,736,704 | 574,636,032 |
| RAF CFA | 26.697888 | 146,423,808 | 344,064 | 146,767,872 |
| RAF CFA | 57.231360 | 254,164,992 | 802,816 | 254,967,808 |
| RAF CFA | 103.367232 | 456,376,320 | 2,899,968 | 459,276,288 |

## Fits and residuals

CR2 still has two distinct decoded sizes. Its guarded two-point line is
`5,711,736.488 + 3.621176514 * D`. It passes through both guarded points and stays provisional.

The four-point single-channel DNG least-squares fit is:

```text
guarded_peak = 39,785,673.253 + 1.934394013 * D
```

| MP | Guarded point B | Residual, guarded point minus fit B |
|---:|---:|---:|
| 12.192768 | 87,080,960 | +124,052 |
| 15.253504 | 94,633,984 | -4,164,263 |
| 23.384000 | 135,643,136 | +5,389,724 |
| 47.443968 | 221,986,816 | -1,349,513 |

The raw intercept remains positive at 39,785,673 bytes. The operational line lifts its fixed term by the
5,389,724-byte worst positive residual before applying 1.20. The fixed term therefore survives a real
four-point fit.

Three-channel DNG's guarded least-squares fit remains invalid for a governor because its intercept is
`-21,624,945.808`. Its operational line uses a zero fixed term and the smallest origin envelope that clears
all three guarded points. The envelope is measured only through 34.822636 MP.

RAF's guarded fit is `30,755,660.422 + 2.052214187 * D`. Residuals in ascending size are
`+6,432,643; -10,689,870; +4,257,228` bytes. The operational fixed term absorbs the 6,432,643-byte worst
positive residual before the 1.20 scale.

## Provisional decode constants

The integer formulas round the variable term upward:

| Variant | Fixed B | B per 1,000,000 payload B | Formula |
|---|---:|---:|---|
| CR2 CFA | 6,854,084 | 4,345,412 | `fixed + ceil(4,345,412 * D / 1,000,000)` |
| DNG CFA 1ch | 54,210,477 | 2,321,273 | `fixed + ceil(2,321,273 * D / 1,000,000)` |
| DNG LinearRaw 3ch | 0 | 3,300,360 | `ceil(3,300,360 * D / 1,000,000)` |
| RAF CFA | 44,625,964 | 2,462,658 | `fixed + ceil(2,462,658 * D / 1,000,000)` |

The guard changes the constants by these byte amounts compared with fitting the same latest maxima without
the spread. A negative delta comes from the fit moving cost between its fixed and variable terms. Every
guarded point was checked against the final integer formula.

| Variant | Fixed delta B | Variable delta B per 1,000,000 payload B | Reserve delta at largest measured D B |
|---|---:|---:|---:|
| CR2 CFA | +1,505,881 | +36,380 | +3,008,094 |
| DNG CFA 1ch | +1,782,488 | -26,343 | -717,145 |
| DNG LinearRaw 3ch | 0 | +9,975 | +2,084,135 |
| RAF CFA | -686,413 | +20,588 | +3,569,836 |

The corresponding unguarded comparison formulas are:

```text
CR2 CFA:            5,348,203 + ceil(4,309,032 * D / 1,000,000)
DNG CFA 1ch:       52,427,989 + ceil(2,347,616 * D / 1,000,000)
DNG LinearRaw 3ch:              ceil(3,290,385 * D / 1,000,000)
RAF CFA:           45,312,377 + ceil(2,442,070 * D / 1,000,000)
```

## Fresh-run floor check

After the guarded constants were computed, the highest-peak file in each variant ran twenty more times.
The ratio is the formula's reserve divided by the fresh raw maximum. The required floor is 1.20.

| Variant and file | Fresh runs | Fresh maximum B | Reserve B | Worst fresh ratio |
|---|---:|---:|---:|---:|
| CR2, `GY7A7702.CR2` | 20 | 151,339,008 | 186,286,088 | 1.230919 |
| DNG CFA 1ch, `leica-q2-14bit.dng` | 20 | 221,921,280 | 274,471,281 | 1.236796 |
| DNG LinearRaw 3ch, `GY7A7559-Pano.dng` | 20 | 572,899,328 | 689,563,410 | 1.203638 |
| RAF, `_DSF3980.RAF` | 20 | 456,114,176 | 553,742,246 | 1.214043 |

Leica reached 221,921,280 bytes, above its earlier 221,839,360-byte ladder maximum. It remained below the
221,986,816-byte guarded point, and the precomputed formula cleared 1.20. Round 3's ten-run ladder also set
a new CR2 union high of 152,731,648 bytes and an Adobe CFA DNG high of 135,184,384 bytes before the
constants were computed.

## Probe cost ladder

Each corpus file ran the gated dummy-decode probe ten times. `Source B` is the file length. Both memory
columns are the maximum over those trials.

| File | Decoder | Source B | Decoded shape | Max RSS B | Max footprint B |
|---|---|---:|---|---:|---:|
| `eos20d-raw.cr2` | CR2 | 7,489,116 | 3596 x 2360 x 1 CFA | 46,972,928 | 34,193,912 |
| `iphone6s-16bit.dng` | DNG | 10,227,467 | 4032 x 3024 x 1 CFA | 84,819,968 | 69,059,112 |
| `GY7A7683.CR2` | CR2 | 21,083,382 | 5568 x 3708 x 1 CFA | 60,817,408 | 34,472,440 |
| `GY7A7692.CR2` | CR2 | 22,931,010 | 5568 x 3708 x 1 CFA | 62,619,648 | 34,374,136 |
| `pentax-k20d-raw.dng` | DNG | 24,223,433 | 4864 x 3136 x 1 CFA | 95,813,632 | 66,060,840 |
| `GY7A7676.CR2` | CR2 | 26,921,835 | 5568 x 3708 x 1 CFA | 66,682,880 | 34,439,672 |
| `xt3-14bit-compressed.RAF` | RAF | 27,313,968 | 6384 x 4182 x 1 CFA | 90,980,352 | 58,458,640 |
| `GY7A7718.CR2` | CR2 | 28,360,369 | 5568 x 3708 x 1 CFA | 68,009,984 | 34,341,368 |
| `GY7A7702.CR2` | CR2 | 29,119,830 | 5568 x 3708 x 1 CFA | 68,861,952 | 34,406,880 |
| `iphone12pro-8bit.dng` | DNG | 29,195,592 | 4032 x 3024 x 3 LinearRaw | 167,411,712 | 132,776,512 |
| `adobe-5d3-cfa-16bit.dng` | DNG | 48,382,640 | 5920 x 3950 x 1 CFA | 135,315,456 | 81,412,696 |
| `gfx50s-14bit-compressed.RAF` | RAF | 50,106,976 | 9216 x 6210 x 1 CFA | 137,379,840 | 82,068,032 |
| `adobe-5d3-rgb-uncompressed.dng` | DNG | 63,674,890 | 3960 x 2640 x 3 LinearRaw | 166,494,208 | 97,337,920 |
| `leica-q2-14bit.dng` | DNG | 87,194,624 | 8424 x 5632 x 1 CFA | 223,297,536 | 130,646,664 |
| `GY7A7559-Pano.dng` | DNG | 103,828,566 | 9371 x 3716 x 3 LinearRaw | 572,899,328 | 463,717,240 |
| `_DSF3980.RAF` | RAF | 105,414,880 | 11808 x 8754 x 1 CFA | 246,956,032 | 136,364,656 |

Let `S` be source file bytes. Ordinary least squares over the per-file maxima gives:

```text
RSS       = -2,107,072.757 + 3.397742950 * S
footprint = -7,481,769.211 + 2.398124553 * S
```

Source size alone is a poor predictor across decoder paths. The panorama DNG sits 222,223,623 bytes above
the RSS line and 222,205,176 bytes above the footprint line. Applying 1.20 and clamping the negative fixed
term to zero still under-reserves that file by 149,559,946 RSS bytes and 164,924,584 footprint bytes. At the
smallest corpus endpoint, the same lines under-reserve by 16,437,615 RSS bytes and 12,642,108 footprint
bytes. The largest endpoint is over-reserved by 182,851,215 and 166,993,015 bytes, respectively.

A corpus-safe single-line envelope adds the worst positive residual to each fixed term before applying the
1.20 margin:

```text
probe_rss_lease(S) = 264,139,860 + ceil(4,077,292 * S / 1,000,000)
probe_footprint_lease(S) = 257,668,088 + ceil(2,877,750 * S / 1,000,000)
```

The weakest corpus ratios are 1.20000008 for RSS and 1.20000012 for footprint, both at
`GY7A7559-Pano.dng`. The price is large over-reservation on CR2 and RAF because the parent cannot know
decoder identity before the probe. This formula is evidence for this corpus and rawler 0.8.0. Larger source
files and new decoder paths remain extrapolations.

## Corrected probe protocol

The round 2 fixed bootstrap ceiling is removed. Increment 7 needs one worker process and one open
`RawSource` from probe through full decode:

1. The parent reads source file size and acquires a probe lease from the source-size formula.
2. The worker opens the source once, calls `decode_dummy`, rejects zero or overflowing dimensions with
   checked arithmetic, and returns a bounded record.
3. The record carries decoder identity, width, height, channels, storage kind, photometric layout, checked
   sample count, stored payload bytes, and source identity.
4. The parent selects the decoder-specific formula, acquires or upgrades to the full decode lease, then
   authorizes pixel allocation in the same process.

While authorization is pending, the parent counts the live worker's full probe lease against the global
budget. That accounting covers the populated source mmap and worker baseline for every pending probe. The
open source and its file identity remain pinned through decode. Concurrent pending probes each consume a
lease.

The new `probe decode-dummy` command measures the rawler path and exits. It does not add the production
wait-and-authorize transport. Increment 7 must add that phase without reopening the source.

## Decoder identity rule

CR2 CFA, single-channel DNG CFA, and RAF CFA all produce the same FTRW shape: one U16 CFA channel. Their
decode constants differ. Reservation selection therefore keys on
`(decoder_identity, photometric_layout, channels, storage_kind)`. Width and height determine `D`; decoded
shape alone cannot select a multiplier.

## Crop and decoded geometry

Rawler's `RawImage` carries `active_area` and `crop_area`. `to_frame` drops both, and FTRW v1 has no crop
field. The measured geometry remains the full sensor readout with masked border. Leasing against that full
readout over-reserves. A later FTRW version must carry crop fields before the tile store fixes its geometry.

## What this settles and what it does not

Round 3 closes the fresh-run floor breach on this corpus, gives single-channel DNG a four-point positive
fixed-term fit, measures dummy-decode cost across all sixteen files, removes the fixed bootstrap ceiling,
and makes stale-worker measurement fail closed.

These items remain open:

- Three-channel DNG above 34.822636 MP. The origin envelope has no evidence above that size.
- CR2's fixed and slope split. It still comes from two decoded sizes.
- F32 output. Every measured frame stores U16 samples.
- Cross-OS behavior. All round 3 rows came from one Apple host.
- Memory pressure above level 1.
- The production sampler's decoder-specific overshoot. The existing 2 MiB cushion came from a page-touching
  probe.
- Probe source sizes and decoder paths outside this corpus. The safe source-only line is driven by one DNG
  outlier and wastes substantial budget on other formats.
