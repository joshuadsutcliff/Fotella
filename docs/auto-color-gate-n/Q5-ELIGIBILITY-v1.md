# Auto Color Q5 on real neutral photos: eligibility rule v1 (frozen 2026-11-17)

Written and committed before any Fotella or Picasa output on the photos it selects exists.
Source: advisor ruling (Fable, proxy route, 2026-11-17). Thresholds are proposed from the
specification wording. They change only on input statistics, never after outputs are seen.

## Purpose
No grey-card photo exists in the library (two searches, about 48,000 and 39,000 images).
This rule selects real photos whose subject can serve as a neutral reference. Results are
labelled "Q5 on eligible real photos (rule v1)", not "grey-card pass".

## Rule (input only)
1. Buffer: the decoded, oriented 8-bit sRGB buffer that the kernel sees
   (`fotella_image::decode_working_file(...).image.to_srgb8()`).
2. Neutrality label: before any output exists, a reviewer looks at the input only and labels
   the subject class. Allowed classes: paper, snow, white or grey paint, grey concrete or
   stone. Excluded: sky, skin, water, foliage, any coloured or cream surface. The label and
   reviewer (human or model) are recorded per photo.
3. ROI: divide the frame into a 32 x 32 tile grid. Compute each tile's mean R/G and B/G.
   The ROI is the largest 4-connected set of tiles whose R/G and B/G means are both within
   +/-1% of the median tile's values.
4. Dominance: the ROI covers at least 50% of the tiles.
5. Clipping: fewer than 0.1% of ROI pixels have any channel <= 1 or >= 254.
6. Feasibility: after scaling each channel so that the ROI channel means are equal,
   spread(p05) <= 2 and spread(p95) <= 2 (spread = max - min over R, G, B; nearest-rank
   lower percentiles, byte units).
7. Non-trivial: input ROI spread(mean) >= 4, so the identity cannot pass.
8. The rule never uses Fotella output, Picasa output, or the estimated white.

## Set
- At least 10 new photos (not in the earlier 16 tune/hold-out or the 12 fresh hold-out).
- Qualifying photos from those earlier sets are reported as a separate "previously seen" stratum.
- If fewer than 10 new photos qualify, report "insufficient set". Do not loosen the rule.

## Gate (literal Q5)
On every eligible photo, Fotella's output ROI has spread(mean) <= 2, spread(p05) <= 2 and
spread(p95) <= 2, for render versions 4 and 5. Version 3 is reported as advisory. Every row is
published. The same statistics are recorded for Picasa's export of the same photo.

## Decision per photo
- Picasa passes, Fotella fails: fidelity defect. Fix the kernel.
- Both fail: Picasa's own behaviour. Report it with evidence. A neutral-subject branch is a
  product decision and needs a new render version, with v3 and v4 byte-stable.
- Fotella passes, Picasa fails: recheck N1 parity on that photo.

## Gate N3
Gate N as frozen (dba50eb) stays FAIL and is not relabelled. N3' (Fotella cast <= Picasa cast
+ 1.0) is reported beside it as a dated amendment. Gate N is not one of the three owner checks.
