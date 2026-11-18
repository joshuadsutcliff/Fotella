# Auto Color check 3 (Q5): owner waiver for 1.0

Date: 2026-11-18.
Authority: Josh's written waiver, 2026-11-18, relayed by Hermes. Route: waiver, per Fable's ruling. Q5-ELIGIBILITY-v1-AMENDMENT-1.md item 6 says that only the owner can waive this gate.

## Status

**Check 3: WAIVED.** This is not a PASS. The measured result stays FAIL.

- Head measured: 5637c9e (fix/fotella-1.0-rc-2026-11-14).
- Render version: v6. Constants frozen at 402ec38 (min support 0.50).

## Measured result

2 of 5 photos pass literal Q5. q01 and q03 pass. q02, q04 and q05 fail.

| id | Output spread mean / p05 / p95 | q5_literal |
|---|---|---|
| q01 | 0.54 / 0 / 1 | PASS |
| q02 | 11.30 / 11 / 12 | FAIL |
| q03 | 0.33 / 1 / 0 | PASS |
| q04 | 7.60 / 5 / 8 | FAIL |
| q05 | 3.62 / 4 / 2 | FAIL |

Source: ~/.hermes/cache/scratch/fotella-r4-check3/RESULT.md (harness `measure_fixtures` on 5637c9e, results.jsonl with 49 records). The values are the same as the recorded v6-c3 grid at min support 0.50 (logs-r4/v6-c3/grid_detail.tsv).

## Checks that pass on the same head and constants

Source: logs-r4/v6-c3/grid.tsv and logs-r4/ROUND4-SECTION-v3.md.

- test1 blue: |F-P| = 0.445 (limit 5.0). PASS.
- rgbgrey: R = G = B exact. PASS.
- N1b: 16 of 16 region photos. PASS.
- Hold gates: the merge gates on 5637c9e (build, fmt --check, clippy -D warnings, test --workspace, and the Auto Color harness tests auto_color_real_photos, version_pin, paths, render_v6). The 2026-11-18 gate run on a fresh target dir is the record for this merge.
- Constants: min support 0.50 was chosen after the pale-band negative b04 (402ec38). Min support 0.40 gives Q5 3 of 5 but breaks b04.
- Open, not waived here: the ignored `measure_fixtures` run also reports v6 `band_chroma` failures on b04, b06 and b08, and k037 n2 (RESULT.md, "Measure"). These are the same items as in the recorded run logs-r4/v6-c3/measure_fixtures.log.

## Reason for the waiver

No neutral reference exists. No physical grey card exists. A search of the NAS and the local library found no grey-card photo in 39,169 images (logs-r4/autocolor/). The 5 substitute photos (paper, snow, a grey studio backdrop) have no measured neutral reference in the frame. Snow can have a real blue cast that a grey card does not have. Thus the substitute set cannot show that Auto Color fails on a true neutral.

## Follow-up

Run Q5 again when a physical grey card exists or when new neutral photos are shot. Use the frozen rule (Q5-ELIGIBILITY-v1.md and AMENDMENT-1) and record the result next to this file.

## Known limitation (release notes line)

Auto Color can leave a visible colour cast on some near-neutral subjects, for example shaded snow or paper under mixed light. It was not checked against a calibrated grey card for 1.0.
