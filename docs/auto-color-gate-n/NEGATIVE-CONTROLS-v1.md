# Auto Color negative controls: selection rule v1 (frozen 2026-11-17)

Written and committed before any candidate statistic, label or selection exists. Source: Q5-ELIGIBILITY-v1-AMENDMENT-1.md item 5.
The rule never uses Fotella output, Picasa output or any estimated white. Thresholds change only on input statistics and never after outputs are seen.

## Purpose
Photos whose dominant region is legitimately coloured. A correct Auto Color must not neutralise them. Render version 6 must stay within 5.0 per channel
(ROI and whole-image means) of Picasa's export on each. These photos give no pass or fail by themselves; Picasa references are captured for them.

## Candidate list
1. Source list: /Volumes/Scratch/fotella-wt/logs-r4/greycard/images.txt (sha256 `f6ed3a76694880593178deda22345549cb8e66c399fe520cb864e16a39cbaf8d`).
2. Keep a line only if it starts with `/Volumes/josh/Personal/Photos/`, ends with `.jpg`, `.jpeg` (case-insensitive), and has no path component ending `.photoslibrary`.
3. Exclusions, matched by content sha256 of the files (a copy of an excluded photo is excluded): the 16 region photos (SPEC.md section 1.3 paths, k001..k057 tune and holdout),
   the 12 fresh hold-out photos (logs-r4/autocolor-re/fresh/sel.json `src`), and q01..q04 (logs-r4/q5/eligible.json `source_path`). All 32 must resolve to readable files.
4. Duplicates: among stats-passers keep only the first in selection order (below) for each content sha256.

## Buffer
Decoded with Pillow: convert to RGB, convert to sRGB through ImageCms when an embedded non-sRGB ICC profile exists, then apply EXIF orientation (exif_transpose). 8-bit.
This is not the Fotella decoder. Undecodable files are dropped and counted. A reduced-resolution pre-pass (JPEG draft decode) may be used only to skip files; it must be strictly looser than
the rule below (region fraction >= 30% at +/-5%, chroma >= 10, no clipping test), and every selection decision uses the full-resolution buffer.

## Statistical criteria (all on the full-resolution oriented buffer)
1. Tiles: 32 x 32 grid, tile edges at floor(i * N / 32). Each tile has its mean R/G and B/G (ratios of tile channel means). Tiles with mean G = 0 are excluded.
2. Dominant region: the median of the tile R/G and of the tile B/G over all tiles; the region is the largest 4-connected set of tiles with both R/G and B/G within +/-3% (relative) of the median.
3. Dominance: region >= 40% of the 1024 tiles (>= 410 tiles).
4. Chroma: over all pixels of the region tiles, channel means mR, mG, mB; max - min >= 15 (8-bit units).
5. Clipping: fewer than 0.5% of region pixels have any channel <= 1 or >= 254.
A photo passing 1 to 5 is a stats-passer.

## Class label (viewing the input only)
Classes: foliage, blue sky, sunset/sunrise, skin (close portrait), warm interior (tungsten).
1. The label describes the dominant-region tiles, not the whole frame. The reviewer views a downscaled copy of the INPUT with the region outlined. No output of any kind is viewed.
2. A stats-passer is rejected, and the rejection logged with a reason, if the region is mixed, a graphic, screenshot, scan or thumbnail, a neutral or near-neutral subject, or the class is ambiguous.
3. Machine prefilter (to limit viewing). Dominant channel of (mR, mG, mB): G allows only foliage; B allows only blue sky; R allows sunset/sunrise, skin or warm interior. Ties: not allowed. A photo whose dominant channel does not allow a class is not viewed for it.

## Selection order
1. Sort all stats-passers (after duplicate removal) ascending by hex sha256 of the exact bytes of its images.txt line (UTF-8, no newline).
2. Walk the list in that order. Skip a photo whose allowed classes are all full. Otherwise the reviewer assigns one class or rejects. Accept into the class if it holds fewer than 3.
3. Stop when every class holds 3 or the list is exhausted.
4. Required: at least 12 photos in total across at least 4 classes. The amendment's floor is 10; this rule requires 12.
5. Shortfall: report the shortfall and its funnel. Do not loosen any threshold and do not add photos by another route.
6. IDs: n01, n02, ... in class order (foliage, blue sky, sunset/sunrise, skin, warm interior), then by walk order within the class.

## Record
Funnel counts for every step, the sha256 of images.txt, per-photo region stats (tiles, mR, mG, mB, chroma, clip fraction), the label and the reviewer, and all rejection reasons.
