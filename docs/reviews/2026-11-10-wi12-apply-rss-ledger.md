---
type: ledger
date: 2026-11-10
status: active
project: Fotella
tags: [testing, memory]
---

# WI-12 day-1 measurement: peak resident memory of `apply`

Step 23, WI-12. Measured on 2026-11-10 before any code change. Head `e9f6223`.

## Method

Machine: Apple M4, 16 GiB, macOS 27.0.1, rustc 1.99.1. Release build.

The harness is `crates/fotella-edit/examples/apply_rss.rs`. It reads a raw RGBA file of the decoded photo, runs `apply` once, and exits. The caller reads peak resident memory from kernel accounting, `/usr/bin/time -l`, line "maximum resident set size" (bytes, from `wait4`). No polling sampler.

Fixtures come from `python3 scripts/make-sample-photos.py --megapixels 12 --megapixels 24 --megapixels 48 <dir>`. Digests match `ci/fixtures/large-jpeg.sha256` (`shasum -a 256 -c` printed OK for all three). The brief wrote the flag as `--megapixels 12 24 48`. The script rejects that form, so the flag repeats.

Commands, per row:

```
export CARGO_TARGET_DIR=/Volumes/Scratch/fotella-wt/target-mem-2026-11-10
cargo build --release -p fotella-edit --example apply_rss
B=$CARGO_TARGET_DIR/release/examples/apply_rss
$B prep <dir>/large-<N>mp.jpg <dir>/large-<N>mp.rgba      # prints "W H"
/usr/bin/time -l $B run <dir>/large-<N>mp.rgba W H <STACK>
```

`<STACK>` is the value in the second column. The baseline row (`none`) reads the file and does not call `apply`. Its peak is the input buffer, which the caller holds in production under the decode lease. The increment column subtracts it, so it is the memory `apply` adds above its input. The last column divides the increment by S, the source RGBA size (4 * w * h).

## Table

| Photo | Stack key | Stack | Peak RSS (bytes) | Increment over input (bytes) | Increment / S |
|---|---|---|---|---|---|
| 12 MP (4240x2832) | `none` | read only (baseline) | 54444032 | 0 | 0.00 |
| 12 MP (4240x2832) | `tone` | tone only | 102596608 | 48152576 | 1.00 |
| 12 MP (4240x2832) | `crop` | tone + crop 0.8x0.8 | 133365760 | 78921728 | 1.64 |
| 12 MP (4240x2832) | `straighten` | tone + crop + straighten 3 deg | 133382144 | 78938112 | 1.64 |
| 12 MP (4240x2832) | `str3` | tone + straighten 3 deg (no crop) | 156106752 | 101662720 | 2.12 |
| 12 MP (4240x2832) | `str45` | tone + straighten 45 deg (no crop) | 202653696 | 148209664 | 3.09 |
| 12 MP (4240x2832) | `soft` | tone + Soft Focus | 534986752 | 480542720 | 10.00 |
| 12 MP (4240x2832) | `glow` | tone + Glow | 534986752 | 480542720 | 10.00 |
| 12 MP (4240x2832) | `text` | tone + Text | 113246208 | 58802176 | 1.22 |
| 12 MP (4240x2832) | `heavy` | tone + crop + straighten + Soft Focus + Glow + Text | 450478080 | 396034048 | 8.25 |
| 24 MP (6000x4000) | `none` | read only (baseline) | 102416384 | 0 | 0.00 |
| 24 MP (6000x4000) | `tone` | tone only | 198541312 | 96124928 | 1.00 |
| 24 MP (6000x4000) | `crop` | tone + crop 0.8x0.8 | 259997696 | 157581312 | 1.64 |
| 24 MP (6000x4000) | `straighten` | tone + crop + straighten 3 deg | 260014080 | 157597696 | 1.64 |
| 24 MP (6000x4000) | `str3` | tone + straighten 3 deg (no crop) | 305463296 | 203046912 | 2.12 |
| 24 MP (6000x4000) | `str45` | tone + straighten 45 deg (no crop) | 398622720 | 296206336 | 3.09 |
| 24 MP (6000x4000) | `soft` | tone + Soft Focus | 1062682624 | 960266240 | 10.00 |
| 24 MP (6000x4000) | `glow` | tone + Glow | 1062682624 | 960266240 | 10.00 |
| 24 MP (6000x4000) | `text` | tone + Text | 214614016 | 112197632 | 1.17 |
| 24 MP (6000x4000) | `heavy` | tone + crop + straighten + Soft Focus + Glow + Text | 888324096 | 785907712 | 8.19 |
| 48 MP (8000x6000) | `none` | read only (baseline) | 198410240 | 0 | 0.00 |
| 48 MP (8000x6000) | `tone` | tone only | 390529024 | 192118784 | 1.00 |
| 48 MP (8000x6000) | `crop` | tone + crop 0.8x0.8 | 513425408 | 315015168 | 1.64 |
| 48 MP (8000x6000) | `straighten` | tone + crop + straighten 3 deg | 513441792 | 315031552 | 1.64 |
| 48 MP (8000x6000) | `str3` | tone + straighten 3 deg (no crop) | 603504640 | 405094400 | 2.11 |
| 48 MP (8000x6000) | `str45` | tone + straighten 45 deg (no crop) | 782598144 | 584187904 | 3.04 |
| 48 MP (8000x6000) | `soft` | tone + Soft Focus | 2118664192 | 1920253952 | 10.00 |
| 48 MP (8000x6000) | `glow` | tone + Glow | 2118664192 | 1920253952 | 10.00 |
| 48 MP (8000x6000) | `text` | tone + Text | 414957568 | 216547328 | 1.13 |
| 48 MP (8000x6000) | `heavy` | tone + crop + straighten + Soft Focus + Glow + Text | 1758593024 | 1560182784 | 8.13 |

Sharpen rows, added after the first table was committed (same commands with the stack key `sharpen`):

| Photo | Stack key | Stack | Peak RSS (bytes) | Increment over input (bytes) | Increment / S |
|---|---|---|---|---|---|
| 12 MP (4240x2832) | `sharpen` | tone + Sharpen | 390840320 | 336396288 | 7.00 |
| 24 MP (6000x4000) | `sharpen` | tone + Sharpen | 736428032 | 634011648 | 6.60 |
| 48 MP (8000x6000) | `sharpen` | tone + Sharpen | 1436024832 | 1237614592 | 6.45 |

Repeat runs (three each for soft, glow and heavy at 24 and 48 MP) agreed within 0.01 percent.

## Reading

- Tone only adds 1.00 S: the clone `apply` makes of its input.
- Crop adds 1 + the cropped area (1.64 S for a 0.8 by 0.8 crop). Straighten adds 1 + the rotated canvas (2.12 S at 3 degrees, 3.09 S at 45 degrees). These match the buffer sizes in `rotate`, `crop` and `straighten` exactly.
- Soft Focus and Glow add 10.00 S each. That is the working buffer (1 S) plus 9 S of whole-frame scratch.
- Sharpen adds 6.45 to 7.00 S (two linear planes of twelve bytes a pixel, 6 S, plus the frame).
- Text adds 1.13 to 1.22 S.
- The mixed stack adds 8.13 to 8.25 S on a frame of about 0.72 S, which is 11.5 S per frame S. Single effects measure 10.0 per frame S, so the mixed stack shows about 15 percent more than the single-effect model.
- The flat 16x multiplier plus the 4x decode lease charges 20 S for every stack. The measurement shows 1 S to 3.1 S for geometry and tone stacks and 10 S to 11.5 S for blur stacks. The plan's note of 2 to 3 times for tone is high by 1 S. The straighten figure of 3 times matches only at 45 degrees.

## Multipliers chosen

Each is a multiple of the frame bytes P (4 * w * h of the frame at that point in the stack).

| Phase | Charge | Source |
|---|---|---|
| Input clone | 1.0 P | tone row |
| Rotate, crop, straighten | input + output, exact bytes from the op's own size rule | geometry rows |
| Soft Focus or Glow present | 12.0 P of the post-geometry frame | 10.0 single, 11.5 mixed, rounded up |
| Sharpen present | 8.0 P of the post-geometry frame | 7.0 by construction, 6.45 to 7.00 measured |
| Text present | 4.0 P of the post-geometry frame | 1.13 to 1.22 measured for a default box. A frame-sized window holds at most about 2.5 P of masks (`text::mask_bytes`), so 4.0 P covers it |
| Safety margin | 1.25 on the largest phase | allocator and platform variance, 25 percent |

The peak is the largest phase, not the sum, because `apply` drops each buffer before the next geometry step and runs the effects in order.

Example results under these rules, before the margin: a 24 MP tone-only stack charges 96 MB (the 1.00 S measured). A 24 MP stack with Glow charges 1,152 MB (12 P). The flat rule charged 1,632,000,000 bytes for every 24 MP stack, `echo $((24*1000000*68))`, against a 1,073,741,824 byte budget at 8 GB.

## WI-13 change 4: per-photo cost of a RAW in print (2026-11-10)

Step 24 adds RAW photos to print and collage. Each RAW develops in the isolated worker, one slot at a time, under the job's permit. The figures below are governor bytes, not process RSS. `decode_bytes` is the most the worker decode leased at once (its authorized bytes). `retained_bytes` is the frame the develop keeps leased while the print renders it. The render plan then adds its own working bytes over `retained_bytes`, as for any other source.

Source: `RAW_COST` lines from `cargo test -p fotella-app --test raw_output -- --nocapture` with `FOTELLA_RAW_CORPUS=/Users/josh/Fotella-Corpus/raw-2026-11-10`.

| Photo | Developed size | Decode peak (bytes) | Retained during render (bytes) |
|---|---|---|---|
| `eos20d-raw.cr2` (committed fixture) | 3596x2360 | 80609284 | 16973120 |
| `leica-q2-14bit.dng` (corpus `cc0/`) | 8424x5632 | 607688903 | 94887936 |

Reading: the decode peak sets the per-photo admission cost. It is 4.75 times the retained frame for the CR2 and 6.40 times for the DNG. Slots run one at a time, so a collage charges the largest single RAW decode, not the sum. The worker runs twice per RAW per job: once for the plan probe before admission, and once for the develop under the permit.

## WI-13 remainder 5: the other RAW families (2026-11-11)

Lane F added the row `raw_output_cost_rows_per_family` to `crates/fotella-app/tests/raw_output.rs`. It probes one corpus file per RAW family through `RawSources::output_probe`, the same call the print plan makes. The figures are governor bytes, as above.

Source: `RAW_COST` lines from `cargo test -p fotella-app --test raw_output raw_output_cost_rows -- --nocapture` with `FOTELLA_RAW_CORPUS=/Users/josh/Fotella-Corpus/raw-2026-11-10`, run on `macos-build-host` on 2026-11-11.

| Family | Photo (corpus `cc0/`) | Developed size | Decode peak (bytes) | Retained during render (bytes) |
|---|---|---|---|---|
| CR3 | `canon-eos-r5-4692.cr3` | 5248x3510 | 556754535 | 36840960 |
| NEF | `nikon-z-6-3587.nef` | 4548x3030 | 387022848 | 27560880 |
| ARW | `sony-ilce-7m4-6936.arw` | 4736x3132 | 426757325 | 29666304 |
| RAF | `fujifilm-x-t4-3918.raf` | 6384x4182 | 176121499 | 53395776 |
| ORF | `om-system-om-1-5283.orf` | 5220x3912 | 401217946 | 40841280 |
| RW2 | `panasonic-dc-gh5-1516.rw2` | 5264x3904 | 587661312 | 41101312 |
| PEF | `pentax-k-1-mark-ii-7133.pef` | 4832x3238 | 361874356 | 31292032 |
| DNG (phone) | `iphone12pro-8bit.dng` | 3024x4032 | 329476885 | 73156608 |

Reading: every family probes. The largest decode peak in this set is the RW2 at 587661312 bytes, under the Leica DNG at 607688903. The RAF decode peak is the lowest of the set relative to its frame. All eight fit one at a time under the 1,073,741,824 byte budget at 8 GB. One file per family was run. The other corpus files were not run.
