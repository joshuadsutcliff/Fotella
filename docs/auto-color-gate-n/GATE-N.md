# Gate N: replacement for literal Q5 (written 2026-11-17, before any hold-out Picasa output exists)
Literal Q5 (R,G,B means, p5 and p95 each within 2 levels) stays FAIL (0/16 at strength 0.5). It is reported as unreachable/conflicting, not relabelled. Evidence: the best Bradford-family oracle (free diagonal LMS gains fitted on the ROI itself) passes 8/16 (strict 10: 5/10); a Picasa-parity strength-0.5 build passes 0/16. Gate N is a separate, borrowed-threshold gate.

ROI: as TASKB-RULES.md (fixed from the input; clipped and black pixels dropped). Picasa applies EXIF orientation on export (orientation 3 and 6 seen), so the ROI mask and the Fotella render are transformed with the orientation Picasa applied (chosen by minimum MAD of the Picasa no-edit export against the input) before measuring. Statistics: per-channel ROI mean, p5, p95 (numpy 'lower', 8-bit).
Picasa reference: hand-written `filters=autocolor=1;` record on a copy of the photo, Export to Folder (original size, Automatic quality), Picasa 3.9 under Wine. Fotella: measure34 ac, V5 render, same code path as the app.

- N1 parity: for each photo and channel, |Fotella - Picasa| <= 5.0 for the ROI mean, p5 and p95.
- N2 floor-relative Q5: spread (max-min over R,G,B) of each of mean, p5, p95 of Fotella's output must be <= max(2.0, Picasa's same spread on the same ROI + margin). margin = 0.5, or noise + 0.5 when the Picasa re-encode noise on the tune 9 for that statistic exceeds 0.5. Noise = max over the tune 9 and channels of |Picasa no-edit export - original| on the ROI. Measured on the tune 9: mean 0.04, p5 1.0, p95 1.0 (percentile quantisation of 1 level). So margin: mean 0.5, p5 1.5, p95 1.5.
- N3 no harm: ROI cast (spread of the channel means) of Fotella's output <= the input ROI cast, on every photo.
A photo passes when N1, N2 and N3 all hold. A set passes when every photo in it passes. Reported on all photos and on the strict 10 (excluding #8, #41 cream/beige walls and #14, #20, #50, #57 skies).
Thresholds (5.0, 2.0, 0.5, noise rule) are borrowed from the task and the Picasa re-encode measurement; none is fitted to Fotella or Picasa results.
Falsification: the gate must FAIL on a strength-0 build (AUTO_COLOR_STRENGTH = 0.0) and on a strength-1.0 build, run on the tune 9. If it cannot fail either, that is reported as a gate defect.
Splits: tune = #8,14,16,20,29,37,50,55,57. Hold-out = #1,4,5,10,30,41,43 (Picasa exports for these are made once, after this file is committed).
Script: gate_n.py (committed next to this file).
