# Editing

Double-click a photo, or press Enter on it, to open the Edit screen. Edits are stored as data in the folder's
`.fotella.ini` sidecar and drawn on top of the original, so any edit can be undone or reset and the original file is
not rewritten. Evidence:
[docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#editing).

## Tools

The Edit screen has three tool groups: Basic Fixes, Tuning and Effects.

| Group | Controls |
|---|---|
| Basic Fixes | Crop with aspect presets, Straighten with auto-zoom, manual and automatic Red Eye, I'm Feeling Lucky, Auto Contrast, Auto Color, Retouch, Text, Rotate, and Flip Horizontal and Flip Vertical (`Cmd+Shift+H` and `Cmd+Shift+V`) |
| Tuning | Fill Light, Highlights, Shadows, Color Temperature and a Neutral Color Picker |
| Effects | 36 effects in three tabs, listed below |

![The Tuning tab on the Edit screen with Fill Light 0.35, Shadows +0.25 and Color Temperature +0.20](../../assets/screenshots/edit.png)

The Effects group has three tabs with 12 effects each.

| Tab | Effects |
|---|---|
| Tabs 1-3 | Sharpen, Sepia, B&W, Warmify, Film Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint |
| Tab 4 | Invert, Posterize, Infrared Film, Heat Map, Duo-Tone, Lomo-ish, Holga-ish, HDR-ish, Orton-ish, 1960's, Cross Process, Cinemascope |
| Tab 5 | Vignette, Pixelate, Border, Polaroid, Drop Shadow, Museum Matte, Pencil Sketch, Neon, Comic Book, Boost, Soften, Focal Zoom |

![The Sepia effect applied on the Edit screen, with the Tabs 1-3 effect tiles and the RGB histogram](../../assets/screenshots/edit-sepia.png)

The animation below applies Sepia, then Glow, then Film Grain to one photo.

![Applying Sepia, then Glow, then Film Grain to one photo on the Edit screen](../../assets/screenshots/effect-apply.gif)

Other controls on the Edit screen: Reset All, Undo and Redo, copy and paste of effects (Edit > Copy All Effects and
Paste All Effects), a histogram, and a filmstrip of the folder. I'm Feeling Lucky runs Auto Contrast and Auto Color as
one undo step.

## Batch Edit

Picture > Batch Edit applies the same change to many selected photos at once. It offers Rotate, Auto Contrast, Auto
Color, I'm Feeling Lucky, Auto Red Eye, and the Sepia, Sharpen, Warmify, Film Grain and B&W effects.

## Compare

Compare (`AB`) shows Before on the left and After on the right, and Hold Before shows the Before view while you hold
the button. Before keeps Rotate, Flip, Crop and Straighten and drops every other edit. The controls are disabled while a tool is open or the photo is still rendering. See [Compare](Compare.md).

## Captions and keywords

The Edit screen has a caption field and a keyword field. Both save to the sidecar.

## History

Undo and redo survive a restart (`crates/fotella-edit/tests/edit.rs`, `undo_survives_a_persist_drop_reload_cycle` and
`redo_survives_a_persist_drop_reload_cycle`).

## RAW

RAW files decode in a separate worker process, and edits apply to the decoded result. See
[RAW Support](RAW-Support.md).

## Limits

- **Preview runs on the CPU.** The GPU option in Settings is disabled in this build, and display output uses an sRGB
  fallback.
- **Auto Color can leave a cast.** On some near-neutral subjects, for example shaded snow or paper under mixed light,
  Auto Color can leave a visible colour cast. It was not checked against a calibrated grey card.

See [Known Limits](Known-Limits.md).
