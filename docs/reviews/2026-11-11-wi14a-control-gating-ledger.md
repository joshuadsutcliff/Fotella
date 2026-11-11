# WI-14a day 1: why each control is gated on RAW and version 3 records

Date: 2026-11-11. Lane F, step 25. Base: `3cb2977` plus step 24 (`b61f59f`).

This table is the WI-14 point 1 investigation. It lists, per control that `v1_editable()` gated, why the control is off on a RAW photo or a version 3 record. The classes come from the item text:

- (a) UI gate only. The engine holds and renders the op on version 3, and the control's handler already routes through the record-neutral save path (`edit_now`, `op_for`, `commit`). Removing the version test is enough.
- (b) The engine refuses. `FinalCropStack` refuses a non-identity value of the op.
- (c) No control exists for version 3. The engine holds the op, but the control reads version 1 state only, so a control path must be built.

Facts read at the base:

- `float_kernel_available` (`crates/fotella-edit/src/render.rs`) returns true for every `Op` variant.
- `refuse_retouch_in_v3` (`crates/fotella-edit/src/version.rs:100-110`) is the only version 3 refusal. It refuses a non-identity `Retouch`.
- An unedited RAW opens as a version 3 record (`load_record`, `crates/fotella-app/src/edits.rs`). So a RAW and a version 3 record take the same gates.
- `v1_editable()` was defined at `crates/fotella-ui/src/gallery.rs:2619` as `history_refusal().is_none() && stack.is_ok()`. That is a version 1 test.

## The table

| Control | Op | Gate sites at the base | Class | Why |
|---|---|---|---|---|
| Rotate Left, Rotate Right (lightbox) | `Rotate` | `gallery.rs` `rotate`, `rotate_offered` | (c) | `turn()` edits `lb.stack`, the version 1 stack. Version 3 has no turn path. Build: set the Rotate op on the version 3 stack through `edit_any_record`. |
| Rotate (library view) | `Rotate` | `library_refusal`, `gallery.rs:7702,7886` [I] | (c) | The library turns a version 1 stack read by `edits.load`. Not built in this step. Named remainder. |
| I'm Feeling Lucky | `Levels`, `NeutralBalance` | `batch.rs` `lucky`, `edit_screen.rs` tiles | (c) | `kept_pixels()` reads `lb.stack` only. Build: read the version 3 ops and straighten before crop. |
| Auto Contrast | `Levels` | `edit_screen.rs` tiles, `kept_pixels` | (c) | Same as Lucky. |
| Auto Color | `NeutralBalance` | `edit_screen.rs` tiles, `kept_pixels` | (c) | Same as Lucky. |
| Neutral Color Picker | `NeutralBalance` | `gallery.rs` `NeutralPick`, `pick_neutral`, `edit_screen.rs` picker and tuning | (c) | `pick_neutral()` samples through `lb.stack` only. Build: sample through the version 3 ops as a control stack. |
| Retouch | `Retouch` | `open_retouch`, `edit_screen.rs` tile and panel | (b) | `refuse_retouch_in_v3`. The lift is WI-14b (step 27). WI-14a keeps it off by asking the engine. |
| Tint colour swatches | `Tint` | `TintColour`, `edit_screen.rs` swatches | (a) | The handler sets `lb.tint` and calls `edit_now`. |
| Filtered B&W filter swatches | `FilteredBw` | `FilterColour`, swatches | (a) | Same route. |
| Graduated Tint colour swatches | `GraduatedTint` | `GradColour`, swatches | (a) | Same route. |
| Focal B&W shape sliders (4) | `FocalBw` | `FocalShape`, `shape_slider` | (a) | The handler sets `lb.focal` and drags through `op_for`. |
| Soft Focus shape sliders (4) | `SoftFocus` | `SoftShape`, `shape_slider` | (a) | Same route. |
| Glow radius | `Glow` | `GlowRadius`, `shape_slider` | (a) | Same route. |
| Graduated Tint shape sliders (3) | `GraduatedTint` | `GradShape`, `shape_slider` | (a) | Same route. |
| Film Grain seed | `FilmGrain` | none (text only) | (c) | No control sets the seed on any record. Paste stays off on version 2 and 3 for this kind. Not built. |
| Levels, Neutral Balance, Exposure, Contrast, White Balance sliders | as named | `pastable` comment in `batch.rs` | (c) | No `op_slider` exists for these on any record. Auto Contrast and the picker now write Levels and Neutral Balance on version 3. Sliders not built in this step. |

Count: eight controls are class (a), one is class (b), and the rest are class (c). Of the class (c) controls, this step builds Rotate in the lightbox, the three auto fixes and the neutral picker. The library-view rotate, a Film Grain seed control and the five missing sliders stay as named remainders.

## The capability query

`fotella_edit::op_capable(version, kind)` (`render.rs`) answers per op: version 1 holds every op, version 2 holds an op whose float kernel exists (`float_kernel_for`), version 3 holds the same less `Retouch`. `Lightbox::op_editable(kind)` is `final_frame_editable() && op_capable(record version, kind)`. Version 2 keeps its sliders only, as contract section 8 rules, so no tool control turns on for version 2.
