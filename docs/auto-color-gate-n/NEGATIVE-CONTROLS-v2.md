# Auto Color negative controls, rule v2 (2026-11-17)

Written by the conductor after rule v1 (NEGATIVE-CONTROLS-v1.md, 56cd814) selected 6 photos in
2 classes, below the 10-photo floor of Q5-ELIGIBILITY-v1-AMENDMENT-1.md item 5. No render
version 6 output exists on any candidate photo when this rule is committed. The rule uses the
input image only.

## Why v1 fell short
Textured coloured surfaces (foliage, skin, sunsets with gradients) vary by more than +/-3% from
tile to tile, so the 4-connected tile region breaks up. v1 found 0 foliage, 0 skin, 0 sunset.

## Rule v2
1. Keep the 6 photos v1 selected (n01..n06) and their Picasa exports.
2. Tile grid 32 x 32 on the decoded, oriented 8-bit buffer. Region = largest 4-connected set of
   tiles whose R/G and B/G means are within +/-8% of the median tile's values.
3. Region covers >= 30% of the tiles.
4. Region chroma (max - min of the region channel means) >= 15.
5. Clipping: < 0.5% of region pixels with any channel <= 1 or >= 254.
6. Class label from the input only: foliage, blue sky, sunset/sunrise, skin (close portrait),
   warm interior (tungsten). Reviewer recorded.
7. Sources: NAS JPEG (images.txt) plus HEIC and camera RAW (Fotella decode_working_file for
   final statistics). Same exclusions as v1, plus n01..n06 and every Q5 candidate.
8. Order: candidates sorted by sha256 of the source path. Take the first passing photos per
   class until each class has 3 (v1 photos count toward their class). Target: >= 12 total,
   >= 4 classes. If a class has none, record that.
9. Picasa 3.9 exports (Auto Color and no edit) for each new photo, captured before any v6
   measurement on it.
