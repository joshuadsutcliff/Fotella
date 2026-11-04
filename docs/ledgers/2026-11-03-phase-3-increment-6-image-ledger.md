# Phase 3 increment 6, image crate ledger

Code commit `9cbcc7a` on `p3i6-image`, based on `98dd1b0`. Finishes a Codex lane that stopped on its usage limit, against the ruling at `Prep/2026-11-03-Measured-Reservations-Ruling-Kiro.md` in the vault.

## What landed

Decoder identities CR3, NEF, ARW, RW2, ORF and PEF with `MeasuredAdmissionCap`, the content-signature table with its `ftyp` parser, the extension re-tiering and WebP decode (from the Codex lane). Three clippy fixes in this pass: two in `ext.rs`, plus a test module before other items in `rawler_adapter.rs` that the two lib errors had hidden from clippy.

## The cap defect: option 2 for CR3, with one deviation

Measurement was possible, so I measured instead of extrapolating. Six CC0 full-frame samples from raw.pixls.us were fetched, each digest matched the site's index, and each ran five times on the same worker binary as the original 130 runs (hash re-checked before the run).

The measurement corrected the brief's geometry. 8192 x 5464 is the published active area. The worker reports 8352 x 5586 for the R5 and 8480 x 5650 for the R5 Mark II, and admission uses the worker's figure. A cap raised to 44,761,088 would still have refused both.

CR3 key before: 349,470,720 B, 33,729,696 pixels, 31,581,690 source bytes. After: 556,754,535 B, 47,912,000 pixels, 73,484,232 source bytes. Set by `canon-eos-r5-4693.cr3` (peak 461,815,808 B) and `canon-eos-r5-mark-ii-7881.cr3` (geometry).

| Body | Pixels | Source B | Verdict |
|---|---:|---:|---|
| EOS R5 Mark II full frame, RAW, sample 7881 | 47,912,000 | 54,439,072 | admitted, decoded end to end |
| EOS R5 full frame, RAW dual pixel, sample 4693 | 46,654,272 | 73,484,232 | admitted, decoded end to end |
| EOS R7, M6 Mark II | 33,729,696 | 31,581,690 | admitted |
| Fixture, R5 Mark II crop | 19,213,824 | 7,564,960 | admitted, decoded end to end |
| EOS R6 Mark II, crop sample | 10,280,832 | 13,503,634 | admitted |

Deviation from "leave the hard cap": the CR3 pixel cap is hard, the CR3 source-byte cap is not. File size on one body follows ISO and detail, so a hard cap at the largest sample would refuse the next, busier frame from the same R5. Above the source cap each extra byte reserves 1.20 B and the grade becomes `ProvisionalExtrapolation`. Evidence: at each CR3 geometry the peak rose at most about 1.0 B per source byte from smallest to largest file, and a test asserts it stays within 1.20. If the rate is wrong, the sampler kills the worker and the user gets a refusal, not an out of memory.

Option 1 was not chosen for the other five: both RW2 samples share one geometry and the others have two each, so a slope would be invented. They keep hard caps.

Cost: every CR3, however small, now reserves 556,754,535 B, up 59%. This fixes the requirement and lowers CR3 concurrency under the governor.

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
