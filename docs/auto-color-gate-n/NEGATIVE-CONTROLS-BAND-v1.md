# Auto Color negative controls, pale band, rule v1 (2026-11-17)

Source: advisor ruling (Fable, proxy route, 2026-11-17, third call). Committed before selection
and before any render version 6 output on candidate photos. The rule uses the input image only.

## Why
The 15 colour negative controls (NEGATIVE-CONTROLS-v1/v2) are strongly chromatic. v6 output is
byte-identical to v5 on all of them, so they do not test the v6 refinement. A wider refinement
radius changes behaviour only for regions near the start white. This set tests that band:
legitimately pale or pastel surfaces that must keep their colour.

## Rule
1. Buffer: decoded, oriented 8-bit sRGB (Fotella decode for HEIC/RAW, Pillow with EXIF
   orientation for the JPEG pre-screen, Fotella decode for final statistics where it supports
   the format).
2. Region: 32 x 32 tile grid. Largest 4-connected set of tiles whose R/G and B/G means are within
   +/-4% of the median tile's values. Region covers >= 30% of the tiles.
3. Band: region chroma, measured as max(|R/G - 1|, |B/G - 1|) of the region channel means, is
   between 0.03 and 0.10.
4. Clipping: < 0.5% of region pixels with any channel <= 1 or >= 254.
5. Class label from the input only, by a reviewer who records their name: pale or pastel painted
   wall (visibly coloured: cream, beige, pale blue, pale green, pink), wood, sand, pale fabric,
   pale sky with no neutral reference. Reject if the surface looks physically neutral (white,
   grey) under a cast: those belong to Q5, not to negatives. Prefer photos with a neutral
   reference object in frame (white paper, grey stone, white fixture) and record it.
6. Exclusions: the 16 region photos, the 12 fresh hold-out, q01..q05, n01..n15.
7. Order: candidates sorted by sha256 of the source path. Take the first 10 that pass, with at
   least 3 classes. If fewer exist, report the count and say the band is under-tested.
8. Picasa 3.9 exports (Auto Color and no edit) for each pick before any v6 measurement on it.

## Pass condition (applied to v6 constants v2, never used to select them)
Per photo: v6 region and whole-image channel means within 5.0 of Picasa's Auto Color export,
and v6 region chroma >= 50% of the input region chroma (the colour stays).
