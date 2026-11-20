# Editing

Double-click a photo, or press Enter on it, to open the Edit screen. Edits are stored as data in the folder's
`.fotella.ini` sidecar (`V4` byte, `V5` float, and `V6` Auto Color parity pipelines, plus `V1`->`V3`
straighten-before-crop promotion) and rendered on top of the untouched original, so any edit can be undone or reset.
Evidence: [docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#editing).

## Tabs and tools

![The Edit screen on a sample landscape with B&W applied: Effects tab, histogram and folder filmstrip](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/edit.png?raw=true)

The Edit screen exposes Basic Fixes, Tuning, and **36 Effects** grouped under `Tabs 1-3` (12), `Tab 4` (12), and
`Tab 5` (12) (`EditTab::ALL.len()`).

| Tab / Group | Controls |
|---|---|
| Basic Fixes | Crop (with aspect presets), Straighten (with auto-zoom), manual and automatic Red Eye, I'm Feeling Lucky, Auto Contrast, Auto Color (`V6`), adapted Retouch, height-scaled Text, Flip Horizontal/Vertical (`Cmd+Shift+H` / `Cmd+Shift+V`), and Rotate |
| Tuning | Fill Light, Highlights, Shadows, Color Temperature, Neutral Color Picker (Exposure exists as an edit operation) |
| Effects (`Tabs 1-3`) | Sharpen, Sepia, B&W, Warmify, Film Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint |
| Effects (`Tab 4`) | Invert, Posterize, Infrared, Heatmap, Duotone, Lomo, Holga, HDR-ish, Orton-ish, 1960s, Cross Process, Cinemascope |
| Effects (`Tab 5`) | Vignette, Pixelate, Border, Polaroid, Drop Shadow, Museum Matte, Pencil Sketch, Neon, Comic Book, Boost, Soften, Focal Zoom |

![The Effects tab with Sepia at 1.00 on a sample landscape](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/edit-sepia.png?raw=true)

Other controls on the Edit screen: I'm Feeling Lucky (Auto Contrast and Auto Color as one undo step), Reset All,
copy and paste of adjustments, **Batch Edit** across multiple selected photos, a histogram, and a filmstrip of the
folder.

## Compare

Compare (AB), Compare (AA), and Hold Before show the photo before and after your edits. Before is the live edit
record with every non-geometry operation removed, so Rotate, Crop, and Straighten stay in both panes
(`crates/fotella-ui/src/gallery/compare.rs`). The controls are disabled while a tool is open or the photo is still
rendering.

![Compare (AB): the Before pane in colour and the After pane in black and white, side by side](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/compare.png?raw=true)

## Captions and keywords

The Edit screen carries a caption field and keyword chips; both save to the sidecar.

## History

Undo and redo survive a restart (`crates/fotella-edit/tests/edit.rs:419` and `:616`). The photo keeps its size on
screen while a slider is held (`crates/fotella-ui/src/gallery.rs:124`).

## RAW

RAW files decode in the isolated `fotella-raw-worker` process with a startup version handshake, 30-second timeout,
and memory ceiling. Levels, white balance, the camera matrix, demosaic, and orientation run in floating-point linear
light, and thumbnails and edits use the result.

Known limitation in v1.0.0: RAW decode reserves a flat per-format memory figure (RW2 561 MiB / ~4.4 GiB RAM floor,
CR3 531 MiB / ~4.15 GiB, ARW 407 MiB / ~3.2 GiB), conservatively refusing small-body files on low memory budgets.
Pixel-scaled RAW memory reservations and full colour-managed RAW decode are planned for [1.0.1](Roadmap.md).

## Compute and known limitations

- **Compute:** Settings offers Automatic, CPU, and GPU choice, and reports which node ran where. In v1.0.0, every
  preview node runs on the CPU (`fotella-gpu` WGSL kernels stay off pending GPU memory accounting), and
  `COMPOSITOR_OBSERVATIONS` is unarmed so display output uses the sRGB fallback. Both GPU preview activation and
  per-monitor ICC display probing are planned for [1.0.1](Roadmap.md).
- **Auto Color:** Auto Color can leave a visible colour cast on some near-neutral subjects, for example shaded snow or
  paper under mixed light. It was not checked against a calibrated grey card for 1.0. On Picasa parity checks
  `band_chroma` (`b04`, `b06`, `b08`), Fotella v6 matches Picasa's own sub-0.5 chroma ratio ceiling.
