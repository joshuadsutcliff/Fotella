# Retouch as a non-destructive stack op

Date: 2026-10-20. Applies the 2026-10-20 doctrine, which settles Retouch as patch vectors in Fotella's own sidecar,
rendered on demand and flattened only at export. Built from the corrected design
(`Design/2026-10-20-Retouch-Patch-Model.md` in the vault) and the two advisor reviews of it. The legacy photo manager's destructive
bake is not reproduced.

## The op

- `Op::Retouch(RetouchStack)` with `OpKind::Retouch`, sidecar key `retouch`. It is the fifth entry of
  `OpKind::ALL`, after `RedEye` and before `Levels`, which makes 25 kinds. A patch heals the photo after geometry
  and red eye. Every tone, colour and effect op then sees one healed photo, so a patch never clones grain or
  copies colour into a Focal B&W or Graduated Tint zone.
- `color_model()` and `bounds()` are `None`. The render contract is carried by a version number inside the
  record, not by a `;color_model=` marker.
- One `OpKind::Retouch` slot holds the whole ordered list of patches, the way `RedEye` holds its regions. Adding
  or removing a patch is one `EditStack::set` of the next whole list, so each is one undo step and survives a
  restart through the existing journal. `EditStack` is unchanged.
- An empty list is the identity and is never stored.
- The list is capped at `MAX_RETOUCH_PATCHES` = 64, enforced by `push`, `with_patch`, `from_patches` and the
  parser. The parser counts patches before it allocates anything for them.

## Patch fields

| Field | Bounds | Meaning |
|---|---|---|
| target x, y | -0.5 to 1.5 | centre of the healed disc, fractions of the ORIGINAL frame |
| source x, y | -0.5 to 1.5 | centre of the copied disc, fractions of the ORIGINAL frame |
| radius | 0.002 to 0.5 | a fraction of half the original frame's longer side |
| feather | 0.02 to 1 | soft edge, a fraction of the radius. Zero is refused, never clamped |
| opacity | 0 to 1 | how fully the source replaces the target |

The original frame is the decoded, EXIF-oriented photo before any rotate, crop or straighten. A patch stored there
stays on its blemish when an earlier geometry edit changes later. No geometry op scales, so the radius in pixels
is the same before and after a crop.

## Sidecar record

```
retouch=retouch(1;0.421,0.33,0.655,0.34,0.04,0.5,1;0.512,0.28,0.69,0.3,0.03,0.6,0.8)
```

- The first field is the render version, `RETOUCH_RENDER_VERSION` = 1. A reader refuses any other version
  instead of rendering it with the wrong maths. A change to the blend that would alter an existing photo's render
  must write a new version.
- After the version comes one `;`-separated group per patch, in application order, each made of seven numbers:
  `tx,ty,sx,sy,radius,feather,opacity`.
- Floats use the shortest round-tripping form every op uses. A record Fotella wrote parses and writes back byte
  for byte. A hand-written `0.500` comes back as `0.5`, the same as for every other op.
- No colon ever appears, so the `<kind>:<new>:<prev>` undo journal parse stays unambiguous.
- A parse is strict. It rejects an unknown version, a group without exactly seven numbers, a value out of bounds,
  a colour-model marker, and more than 64 patches.

## Render

- `FrameMap` carries a point between the original frame and the rendered frame using exactly the integer crop
  bounds and straighten canvas the renderer uses. It works in both directions: the UI turns a click into an
  original-frame point with it.
- Each patch, in order, samples the photo as it stands at that point, so a later patch can clone over an
  earlier one. Removing a patch resamples every patch after it.
- The source disc is frozen into a small copy before the target is written, so overlapping discs heal from the
  pixels as they stood.
- The offset between target and source is fractional and the source is read bilinearly.
- The weight is `opacity * (1 - smoothstep(r * (1 - feather), r, d))`. The kernel also floors the feather at
  0.02, so even a raw call never divides by zero.
- Interpolation and blend run in linear light. Each source tap is weighted by its own alpha, and a tap off the
  buffer has no coverage. A transparent straighten corner or an off-frame source therefore contributes nothing,
  not black. The destination keeps its own alpha.
- `retouch_status` reports for each patch whether its target and source discs are wholly, partly or not at all
  on the rendered photo. It probes a lattice inside each disc and counts straighten corners as off the photo.
- A patch whose target or source is wholly gone is skipped and flagged, and is never healed from the nearest
  pixels. A target pixel off the buffer is never written, and no out-of-range index is formed.
- Retouch is whole-buffer. `apply_band` never runs it, and debug builds assert. The UI's staged renderer runs it
  with `apply_retouch(full_stack, original size, ...)` between a banded red-eye stage and the banded tone stage.
  The result is byte-identical to `apply`, and a test covers this with crop and straighten.

## Export

Export decodes the original at full resolution, runs `apply` and encodes, as for every op. The patches are baked
into the exported pixels then and only then. The stored photo is read, never written. ICC survives under both Keep
and Strip. `retouch_export_flatten_equals_reference` checks the exported PNG pixels against the same stack
rendered over the full decode, byte for byte, under both policies.

## Edit screen

- Arm Retouch, click the blemish, then move the pointer: the heal is previewed live with the pointer as the
  source. The preview never touches the stack or the journal. A second click commits one patch.
- Escape cancels a pending blemish.
- Radius, Feather and Opacity sliders set the next patch. Each placed patch keeps its own values.
- The panel lists the patches in application order, each with a Remove button. It flags a source that was cropped
  away or is partly off the photo, and shows how many of the 64 patches are used. Remove all is one undo step.
- The panel states what can be undone. Each add or remove is one step, and undo survives closing Fotella. A placed
  patch cannot be adjusted in place: remove it and place it again. Other programs show the photo without
  retouching.
- Placements are stored to 4 decimal places and feather and opacity to 2. This keeps a full 64-patch history at
  about 199 KiB of sidecar (measured 203,819 bytes). Full f32 precision, which the model also accepts, measured
  297,559 bytes. The design's 170 KB estimate assumed shorter numbers.
