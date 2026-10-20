# fotella to-do

The running list. Newest instructions from Josh are at the top of each section, marked with the date they came in.

## Interface, Picasa parity

- [ ] **Scale, alignment and sizing across the whole program** (Josh, 2026-10-17). Every element measured
      against the real Picasa captures and expressed as a scalable metric, not a magic number. Must be
      user-friendly and respond dynamically to display resolution and window size.
  - [x] Layout sizes come from one `Metrics` set that is rebuilt on every window resize.
  - [ ] Fixed pixel values still in the UI moved into the metrics: scrollbar width, tooltip gap, the
        edit-screen paddings and spacings.
  - [ ] Every element checked against the captures.
- [ ] Icons to replace text buttons throughout, matching the captures.

## Performance

- [ ] **CPU or GPU execution, user selectable** (Josh, 2026-10-17), in the manner of Adobe's applications.
- [ ] **A memory budget the user can raise or lower** (Josh, 2026-10-17), likewise.
- [ ] Settings persist across restarts and are visible in one place.
- [ ] Report honestly which operations actually run on the GPU once a backend is chosen, rather than implying
      the whole program moves.

Earlier measurement, for context: a cold pass over 1,127 photos takes about 2.0 s of wall time and 15.6 s of
user time with 9 workers, at 498 MB resident. Warm screen is about 96 ms. Cold `first_screen` did not reproduce
the figure originally claimed (622 ms against 275 to 294 ms), and that discrepancy is still unexplained.

## Engine and features

- [ ] Printing. Open council decision, not a reproduction of Picasa's 17 layouts (doctrine, 2026-10-20).
      Kiro and Argon cost and compare reproducing the old layout set against designing the equivalent
      feature as Picasa would build it today, advisors review, Josh rules.
- [ ] Tuning beyond exposure: fill light, highlights, shadows, colour temperature, neutral colour picker.
- [ ] Basic Fixes tools:
  - [ ] Crop: the engine op exists; the crop rectangle tool is not built.
  - [ ] Straighten: the engine op exists; its slider panel is not built.
  - [x] Auto contrast: `levels(black,white)` in linear light, from 0.5% luma percentiles; a no-op on an image that already spans its range.
  - [x] Auto colour: grey-world in linear light, stored as an ordinary `neutralbalance`, gains clamped to [0.5, 2]; a no-op within 0.02 of neutral.
  - [x] Red eye, manual: dragged regions (up to 8) and strength stored as `redeye(...)`, feathered elliptical mask.
  - [ ] Red eye, automatic detector.
  - [x] Retouch: non-destructive patch vectors under one `retouch(1;...)` key, placed in the original frame,
        rendered after red eye and before levels, flattened only at export (`docs/2026-10-20-retouch-op.md`).
        Open: a stage marker for the pending blemish, and in-place adjustment of a placed patch.
  - [ ] Text.
- [ ] RAW decode with colour management.
- [ ] Video playback.
- [ ] Face recognition, local, with named faces feeding the People collection.
- [ ] Albums as virtual groupings, feeding the Albums collection.
- [ ] Places, feeding the Places collection.
- [ ] Cloud drives.

## Device and folder import

Import means bringing photos in from devices and folders, not from Picasa. Picasa is not a source (doctrine,
2026-10-20). Model the behaviour on how Picasa handled device import, which is the behaviour bar.

- [ ] Device detection and a guided import flow: show the source, the shoot grouping and the count before
      anything is copied.
- [ ] Per-photo selection, with star and caption during import rather than afterwards.
- [ ] A destination rule the user sets once and can override per import: a dated folder pattern plus a
      per-device subfolder.
- [ ] Content-based duplicate detection against the library, by content rather than by filename.
- [ ] Optional erase from the source only after a verified copy, never by default.
- [ ] Cancellable progress that never leaves a half-imported, half-erased card.
- [ ] Update the library index from the imported files, with no second copy of the pixels.
- [ ] Optional one-way `.picasa.ini` courtesy read for stars and captions on imported photos. Never a
      format Fotella writes.
- [ ] Confirm the YuNet and AuraFace-v1 model licences. (Carried over; not import-specific.)

## Known defects

- [ ] Untested: whether Picasa itself tolerates a Unix-ended sidecar. All three voters agreed this can wait.
- [ ] Parity note, not a bug: a neutral Filtered B&W does not match the plain B&W (saturation 0) result, because Filtered B&W is linear-light Rec.709 and the legacy saturation kernel is gamma-encoded Rec.601. This stays true until the legacy tile migrates behind sidecar versioning.

## Closed

- [x] Film grain seeded from the op's input buffer: fixed in `7c6ccf0`, which seeds it from
      `render.rs::source_fingerprint` (path and length) at every call site; pinned by
      `film_grain_follows_the_source_not_the_buffer`.
- [x] `.picasa.ini` line endings: unanimous council decision, CRLF for new content.
- [x] Redo, persisting across restarts.
- [x] Export metadata carry or strip, per photo.
- [x] Select-to-strip album export, mixed per photo.
- [x] Exports routed to a scanner-excluded subfolder.
- [x] ICC colour profiles preserved under both export policies; IPTC carry.
- [x] Strip marks persisted to the sidecar.
- [x] Picasa library shell: menu bar, toolbar, left rail, grid headers, bottom bar.
- [x] Edit screen with the three left-hand tabs.
- [x] The twelve effects. All twelve have real ops and none is missing: Sharpen, Sepia, B&W, Warmify, Film
      Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint.
- [x] Effect tiles preview the current photo for all twelve.
- [x] **Palette matches Picasa** (Josh, 2026-10-17). The captures are pale grey with a blue selection, a muted
      blue strip and green primary actions. fotella is currently dark, which is the largest remaining visual
      difference.
- [x] **Icon buttons by default, text togglable** (Josh, 2026-10-17). Picasa uses icons. A toolbar settings menu
      toggles the labels on.
- [x] **Filename captions off by default** (Josh, 2026-10-17), togglable in the same toolbar settings menu.
- [x] **Toolbar settings menu.** The home for the two toggles above, and for performance settings.
- [x] Folder rows carry their per-folder icon, per the capture.
- [x] Grid should not show file-name captions by default, per the capture.
- [x] Selecting a folder should scroll the grid to it, as Picasa does, rather than filter to it.
- [x] Grid thumbnails do not show edits; only the preview and the export do.
- [x] The label on a stripped export does not mention the colour profile was kept.
- [x] Opening `fotella-exports` itself as a library root nests another export directory inside it.
- [x] A metadata-read failure under Keep leaves an empty export directory behind.
- [ ] Crop is applied before straighten in render order, so the crop tool cannot trim the transparent corners
      straighten exposes. Fixing it needs an engine order change or an auto-fit, and either changes sidecar semantics.
