# Editing

Double-click a photo, or press Enter on it, to open the Edit screen. Edits are stored as data in the folder's
`.fotella.ini` sidecar and rendered on top of the untouched original, so any edit can be undone or reset. Evidence:
[docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#editing).

## Tabs

![The Edit screen on a sample landscape with B&W applied: Effects tab, histogram and folder filmstrip](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/edit.png?raw=true)

The Edit screen has three tabs (`EditTab` in `crates/fotella-ui/src/edit.rs:435`). The control lists below come from
the tables in `crates/fotella-ui/src/gallery/edit_screen.rs`.

| Tab | Controls | Test |
|---|---|---|
| Basic Fixes | Crop, Straighten, Redeye, I'm Feeling Lucky, Auto Contrast, Auto Color, Retouch, Text, Fill Light | `crates/fotella-edit/tests/basicfixes.rs:111` (auto contrast), `:276` (auto colour), `:403` (red eye); `retouch.rs:186` |
| Tuning | Fill Light, Highlights, Shadows, Color Temperature, Neutral Color Picker | `crates/fotella-edit/tests/round11.rs:90`, `:103` (generic neutral operations) |
| Effects | Sharpen, Sepia, B&W, Warmify, Film Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint | `crates/fotella-edit/tests/round11.rs` (several) |

![The Effects tab with Sepia at 1.00 on a sample landscape](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/edit-sepia.png?raw=true)

Disabled with a reason on hover: Auto Tuning ("No automatic tuning analysis yet") and Edit in Picnik.

Exposure exists as an edit operation and a scripted step (`exposure=<stops>`), tested at
`crates/fotella-edit/tests/render_version.rs:395`. The Edit screen has no Exposure slider: the Tuning tab lists
Highlights, Shadows and Color Temperature under Fill Light (`edit_screen.rs:61-66`).

Other controls on the Edit screen: I'm Feeling Lucky (Auto Contrast and Auto Color as one undo step), Reset All,
copy and paste of adjustments and of text, crop presets, a straighten grid, a histogram, and a filmstrip of the
folder (`crates/fotella-ui/src/gallery/batch.rs`).

## Compare

Compare (AB), Compare (AA) and Hold Before show the photo before and after your edits. Before is the live edit
record with every non-geometry operation removed, so Rotate, Crop and Straighten stay in both panes
(`crates/fotella-ui/src/gallery/compare.rs`). The controls are disabled while a tool is open or the photo is still
rendering.

![Compare (AB): the Before pane in colour and the After pane in black and white, side by side](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/compare.png?raw=true)

## Captions and keywords

The Edit screen carries a caption field and keyword chips; both save to the sidecar
(`crates/fotella-ui/src/gallery/meta.rs:268`, `edit_screen.rs:1617`).

## History

Undo and redo survive a restart (`crates/fotella-edit/tests/edit.rs:419` and `:616`). The photo keeps its size on
screen while a slider is held (`crates/fotella-ui/src/gallery.rs:124`).

## RAW

RAW files decode in the isolated `fotella-raw-worker` process. Levels, white balance, the camera matrix, demosaic and
orientation run in floating-point linear light, and thumbnails and edits use the result. Colour-managed RAW decode
is open for 1.0 (`docs/TODO.md:130`). The worker needs a build from `scripts/build-app.sh`.

## Not built

A visible edit-history list with jump and crop guides beyond presets are open items in `docs/TODO.md`.

## Compute

Settings offers Automatic, CPU and "GPU where a node has a kernel", and reports which node ran where. At this head
every preview node runs on the CPU: the version 2 preview keeps GPU kernels off until their GPU memory is accounted
for (`crates/fotella-ui/src/gallery.rs:6770-6786`). The display lookup table is not armed either, because the shipped
compositor-observation table is empty (`crates/fotella-image/src/display.rs:347-351`), so the display path takes its
sRGB fallback.
