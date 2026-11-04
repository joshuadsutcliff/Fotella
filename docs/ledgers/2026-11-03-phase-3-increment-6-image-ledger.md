# Phase 3 increment 6, image crate ledger

Code commit `9cbcc7a` on `p3i6-image`, based on `98dd1b0`. Finishes a Codex lane that stopped on its usage limit, against the ruling at `Prep/2026-11-03-Measured-Reservations-Ruling-Kiro.md` in the vault.

## What landed

Decoder identities CR3, NEF, ARW, RW2, ORF and PEF with `MeasuredAdmissionCap`, the content-signature table with its `ftyp` parser, the extension re-tiering and WebP decode (from the Codex lane). Three clippy fixes in this pass: two in `ext.rs`, plus a test module before other items in `rawler_adapter.rs` that the two lib errors had hidden from clippy.

## The cap defect: option 2 for CR3, with one deviation

Measurement was possible, so I measured instead of extrapolating. Six CC0 full-frame samples from raw.pixls.us were fetched, each digest matched the site's index, and each ran five times on the same worker binary as the original 130 runs (hash re-checked before the run). The measurement corrected the brief's geometry. 8192 x 5464 is the published active area. The worker reports 8352 x 5586 for the R5 and 8480 x 5650 for the R5 Mark II, and admission uses the worker's figure. A cap raised to 44,761,088 would still have refused both.

CR3 key before: 349,470,720 B, 33,729,696 pixels, 31,581,690 source bytes. After: 556,754,535 B, 47,912,000 pixels, 73,484,232 source bytes. Set by `canon-eos-r5-4693.cr3` (peak 461,815,808 B) and `canon-eos-r5-mark-ii-7881.cr3` (geometry).

| Body | Pixels | Source B | Verdict |
|---|---:|---:|---|
| EOS R5 Mark II full frame, RAW, sample 7881 | 47,912,000 | 54,439,072 | admitted, decoded end to end |
| EOS R5 full frame, RAW dual pixel, sample 4693 | 46,654,272 | 73,484,232 | admitted, decoded end to end |
| EOS R7, M6 Mark II | 33,729,696 | 31,581,690 | admitted |
| Fixture, R5 Mark II crop | 19,213,824 | 7,564,960 | admitted, decoded end to end |
| EOS R6 Mark II, crop sample | 10,280,832 | 13,503,634 | admitted |

Deviation from "leave the hard cap": the CR3 pixel cap is hard, the CR3 source-byte cap is not. File size on one body follows ISO and detail, so a hard cap at the largest sample would refuse the next, busier frame from the same R5. Above the source cap each extra byte reserves 1.20 B and the grade becomes `ProvisionalExtrapolation`. Evidence: at each CR3 geometry the peak rose at most about 1.0 B per source byte from smallest to largest file, and a test asserts it stays within 1.20. If the rate is wrong, the sampler kills the worker and the user gets a refusal, not an out of memory.

Option 1 was not chosen for the other five: both RW2 samples share one geometry and the others have two each, so a slope would be invented. They keep hard caps. Cost: every CR3, however small, now reserves 556,754,535 B, up 59%. This fixes the requirement and lowers CR3 concurrency under the governor.

## Falsifiability

- Driver and frozen rows: `crates/fotella-image/measurements/raw-reservations/`. `results.tsv` holds 160 runs over 32 files with the worker hash, rawler version, corpus digest, a digest per file and a source address for the six new files. The driver refuses any other worker build. The 130 older rows were converted from `measurements.jsonl` by script.
- Tests: `measured_keys_recompute_from_the_committed_runs` derives guarded, required and both caps from the rows and compares them to `MEASURED_KEYS`; `a_changed_run_changes_the_derived_reservation` stops that becoming a tautology; `linked_rawler_is_the_measured_version` checks the pin against `Cargo.lock`; `evidence_names_its_build_corpus_and_every_sample` checks the header against constants and driver; `full_frame_cr3_bodies_are_admitted` stops the crop fixture masking the defect.
- Removed the test that fed the constants back into themselves. The CR3 literals in `recorded_cr3_probe_is_admitted` and the fixture test moved to the new derived value, which is a data change and not a weakened test.
- Mutation checks, each reverted: the old CR3 tuple failed 5 tests, ARW plus one byte failed 3, a pin of 0.8.1 failed 2.

## Guard formula: the range rule stands

`max + k * max(stddev, floor)` with k = 3 and a 1 MiB floor (so the minimum guard exceeds the largest range seen) moves the six reservations by +1.2 MB to +3.5 MB, at most 2.2%. The largest range across 160 runs is 2,506,752 B. For CR3 the 1.20 multiplier adds 92.8 MB and the range term 2.1 MB, so the multiplier is the safety slab and a tight sample does not get thin headroom. The risk that matters is between files: 48.0 MB across R5 samples at one geometry, which no jitter term captures and more samples do. Keeping the rule also keeps one rule across all nine formats. The ruling's criticism of it as a statistic is correct; it just does not move the outcome.

## Left alone on purpose

`probe_reservation` granting `Unknown` a lease while `decode_reservation` refuses it, and the header-hint against worker-identity check in `supervise_managed`. Neither was touched. The two changed lines in `isolated.rs` are the Codex lane's semicolons.

## Gate

1. `cargo test -p fotella-image`: 197 passed, 0 failed, 23 ignored, exit 0.
2. `cargo clippy -p fotella-image --all-targets -- -D warnings`: exit 0.
3. `cargo fmt -p fotella-image -- --check`: exit 0.
4. By hand, ignored by default: the full-frame CR3 test (4 samples) and the five corpus format tests passed.

## Left open

- **Still refused at admission:** NEF above 25,709,376 pixels or 23,073,359 B (full-resolution D850, Z 7, Z 7II, Z 8, Z 9, uncompressed Z 6). ARW above 24,337,152 pixels or 25,631,488 B (A7R III, IV, V, A7CR, A1, RX1R III, uncompressed A7 III). RW2 above 20,550,656 pixels or 24,204,288 B (S1R, S1R II, S5 family, GH6, G9 II, high-resolution modes). ORF above 20,420,640 pixels or 21,820,729 B (every high-resolution mode). PEF above 24,709,120 pixels or 28,663,115 B (full-resolution K-1, K-1 II, 645D, 645Z).
- That list names bodies checked against the caps and is not exhaustive: any other body over a limit is also refused. CC0 samples for most exist in the same index and runs take seconds, so this is cheap to close.
- **CR3:** above 47,912,000 pixels refused; the largest CR3 in the site index is the R5 family. Bodies inside the caps but never measured, such as R1, R3, R6 Mark III, are provisional. Any body missing from rawler 0.8.0's tables fails regardless.
- **Platforms:** macOS arm64 only. Linux and Windows are unmeasured, and the ruling's surfaced caveat for those builds is not done; it belongs outside this crate.
- **Tripwire is half built:** a rawler bump fails a test, a worker code change does not, and nothing re-measures automatically.
- The worker predates the identity mappings, so the probe identity it printed read UNKNOWN; the rows drop that field and the test keys on file extension. The mappings do not change decoding.
- The six full-frame files are not in a corpus release, since `ci/` is outside this lane, so CI cannot run their ignored test. Compression modes are not all sampled, and five runs per file sample jitter rather than bodies.

[claude-code 2026-11-03]

## Five-format width follow-up, 2026-11-04

Eight additional CC0 files from raw.pixls.us were measured with the unchanged committed driver. Each file ran five times in a fresh release worker process. The high water remained the larger of peak RSS and peak physical footprint, with `guarded = max + (max - min)` and `required = ceil(1.20 * guarded)`. The worker was the original pinned artifact, SHA-256 beginning `d4061268`, preserved in the completed P3-I6 worktree. A rebuild from the current checkout had a different digest and was rejected by the driver, so none of its output entered the evidence.

| File | Body and mode | Licence | Source |
|---|---|---|---|
| `sony-ilce-7rm5-6231.arw` | Sony A7R V, uncompressed | CC0 1.0 | [raw.pixls.us 6231](https://raw.pixls.us/getfile.php/6231/nice/Sony%20-%20ILCE-7RM5%20-%2014bit%2014bit%20uncompressed%20(3:2).ARW) |
| `sony-ilce-7rm5-6232.arw` | Sony A7R V, lossless compressed large | CC0 1.0 | [raw.pixls.us 6232](https://raw.pixls.us/getfile.php/6232/nice/Sony%20-%20ILCE-7RM5%20-%2014bit%20(4:3).ARW) |
| `nikon-d850-1842.nef` | Nikon D850, 14-bit uncompressed | CC0 1.0 | [raw.pixls.us 1842](https://raw.pixls.us/getfile.php/1842/nice/Nikon%20-%20D850%20-%2014bit%2014bit%20uncompressed%20(3:2).NEF) |
| `panasonic-dc-s1r-3652.rw2` | Panasonic S1R, full resolution | CC0 1.0 | [raw.pixls.us 3652](https://raw.pixls.us/getfile.php/3652/nice/Panasonic%20-%20DC-S1R%20-%203:2.RW2) |
| `panasonic-dc-s5m2-7793.rw2` | Panasonic S5 II, 96 MP high resolution | CC0 1.0 | [raw.pixls.us 7793](https://raw.pixls.us/getfile.php/7793/nice/Panasonic%20-%20DC-S5M2%20-%2014bit%20(3:2).RW2) |
| `pentax-645z-2404.pef` | Pentax 645Z, full resolution | CC0 1.0 | [raw.pixls.us 2404](https://raw.pixls.us/getfile.php/2404/nice/Pentax%20-%20645Z%20-%2014bit%2014bit%20compressed%20(4:3).PEF) |
| `pentax-k-1-mark-ii-7127.pef` | Pentax K-1 II, pixel shift | CC0 1.0 | [raw.pixls.us 7127](https://raw.pixls.us/getfile.php/7127/nice/Pentax%20-%20K-1%20Mark%20II%20-%2014bit%20(3:2).PEF) |
| `om-system-om-1-5285.orf` | OM-1, 80 MP tripod high resolution | CC0 1.0 | [raw.pixls.us 5285](https://raw.pixls.us/getfile.php/5285/nice/OM%20System%20-%20OM-1%20-%2016bit%20(4:3).ORF) |

The repository JSON named every file as Creative Commons Zero and supplied the URL and digest. Each downloaded SHA-256 matched that record. `results.tsv` carries the full digest and all forty run rows.

| Format | Reservation arithmetic from the highest guarded sample | Reservation B | Pixel cap arithmetic | Source cap B |
|---|---|---:|---|---:|
| ARW | `ceil(1.20 * (353,730,560 + (353,730,560 - 351,830,016)))` | 426,757,325 | 9,728 x 6,656 = 64,749,568 | 134,701,056 |
| NEF | `ceil(1.20 * (322,273,280 + (322,273,280 - 322,027,520)))` | 387,022,848 | 8,288 x 5,520 = 45,749,760 | 98,180,608 |
| RW2 | `ceil(1.20 * (489,324,544 + (489,324,544 - 488,931,328)))` | 587,661,312 | 12,008 x 8,008 = 96,160,064 | 140,763,136 |
| PEF | `ceil(1.20 * (289,931,264 + (289,931,264 - 289,570,816)))` | 348,350,055 | 8,384 x 6,208 = 52,047,872 | 176,227,099 |
| ORF | `ceil(1.20 * (334,036,992 + (334,036,992 - 333,725,696)))` | 401,217,946 | 10,400 x 7,792 = 81,036,800 | 65,458,688 |

The worker geometries are larger than the advertised active image in several cases. They admit the bodies named in the follow-up brief: A7R V at 9,504 x 6,336 = 60,217,344 pixels, A1 at 49,766,400, D850 and Z 9 at 45,441,024, S5 II at 24,000,000, S1R at 8,368 x 5,584 = 46,726,912, K-1 II at 7,360 x 4,912 = 36,152,320, 645Z at 51,121,152, and OM-1 high resolution at 10,368 x 7,776 = 80,621,568. Five named unit tests use the recorded full-resolution worker probes and assert admission with `Provisional` evidence.

### Common bodies and modes still refused

The measured width closes the previously listed ARW, NEF and PEF body gaps. No larger common-body case was found for those formats in the current raw.pixls.us index. The measured OM-1 file closes the specific 80 MP ORF gap, while larger source files from other high-resolution bodies remain outside the hard ORF source cap. RW2 still has wider high-resolution modes.

| Format | Body or mode | Pixel arithmetic | Source bytes | Reason refused |
|---|---|---:|---:|---|
| RW2 | Panasonic S5 high resolution | 12,096 x 8,018 = 96,985,728 | 173,061,632 | pixels and source |
| RW2 | Panasonic GH6 high resolution | 11,560 x 8,680 = 100,340,800 | 156,252,672 | pixels and source |
| RW2 | Panasonic G9 II high resolution | 11,560 x 8,680 = 100,340,800 | 146,310,656 | pixels and source |
| RW2 | Panasonic S1R II high resolution | 16,296 x 10,856 = 176,909,376 | 200,118,272 | pixels and source |
| RW2 | Panasonic S5 II X high resolution | 12,008 x 8,008 = 96,160,064 | 144,002,048 | source |
| ORF | Olympus E-M5 Mark II high resolution | 9,280 x 6,932 = 64,328,960 | 104,427,520 | source |
| ORF | Olympus PEN-F high resolution | 10,400 x 7,796 = 81,078,400 | 131,226,624 | pixels and source |
| ORF | Olympus E-M5 Mark III high resolution | 10,400 x 7,792 = 81,036,800 | 67,149,293 | source |
| ORF | OM-5 high resolution | 10,400 x 7,792 = 81,036,800 | 66,809,677 | source |
| ORF | OM-1 Mark II high resolution | at most 10,400 x 7,792 = 81,036,800 | 87,294,476 | source |
| ORF | OM-3 high resolution | at most 10,400 x 7,792 = 81,036,800 | 84,844,611 | source |

The remaining list is based on the current public index and its per-file Exif records. A file from any body can still be refused when its source byte count exceeds the hard cap, even when its geometry fits. Linux, Windows, other rawler versions and unmeasured compression modes remain outside this macOS arm64 evidence.

[codex 2026-11-04]
