# grainfold to-do

The running list. Newest instructions from Josh are at the top of each section, marked with the date they came in.

## Interface, Picasa parity

- [ ] **Scale, alignment and sizing across the whole program** (Josh, 2026-10-17). Every element measured
      against the real Picasa captures and expressed as a scalable metric, not a magic number. Must be
      user-friendly and respond dynamically to display resolution and window size.
- [ ] **Palette matches Picasa** (Josh, 2026-10-17). The captures are pale grey with a blue selection, a muted
      blue strip and green primary actions. grainfold is currently dark, which is the largest remaining visual
      difference.
- [ ] **Icon buttons by default, text togglable** (Josh, 2026-10-17). Picasa uses icons. A toolbar settings menu
      toggles the labels on.
- [ ] **Filename captions off by default** (Josh, 2026-10-17), togglable in the same toolbar settings menu.
- [ ] **Toolbar settings menu.** The home for the two toggles above, and for performance settings.
- [ ] Icons to replace text buttons throughout, matching the captures.
- [ ] Folder rows carry their per-folder icon, per the capture.
- [ ] Effect tiles preview the current photo for all twelve, not three.
- [ ] Grid should not show file-name captions by default, per the capture.
- [ ] Selecting a folder should scroll the grid to it, as Picasa does, rather than filter to it.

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

- [ ] Printing, including the 17 layouts Picasa carried.
- [ ] Tuning beyond exposure: fill light, highlights, shadows, colour temperature, neutral colour picker.
- [ ] The twelve effects. Three have real ops today (B&W, Warmify, Saturation); nine do not.
- [ ] Basic Fixes tools: crop, straighten, red eye, auto contrast, auto colour, retouch, text.
- [ ] RAW decode with colour management.
- [ ] Video playback.
- [ ] Face recognition, local, with named faces feeding the People collection.
- [ ] Albums as virtual groupings, feeding the Albums collection.
- [ ] Places, feeding the Places collection.
- [ ] Cloud drives.

## Picasa import

- [ ] Import Picasa's library: albums, stars, captions, faces and the old `.pmp` database. Designed, not built.
- [ ] Prove the face-name mapping.
- [ ] Confirm the YuNet and AuraFace-v1 model licences.

## Known defects

- [ ] **Film grain is not stable and round 11's claim that it was is wrong.** `grainfold-image/src/ops.rs:229`
      seeds the grain from an FNV-1a hash of the OPERATION'S INPUT BUFFER rather than the source photo. Two
      consequences, both confirmed by reading the code: changing an earlier operation reshuffles the grain, and
      a downscaled preview hashes differently from a full-size export, so preview and export never agree.
      Round 11 reported the opposite. Fix: seed from the source photo's identity, not the op's input.
- [ ] Grid thumbnails do not show edits; only the preview and the export do.
- [ ] The label on a stripped export does not mention the colour profile was kept.
- [ ] Opening `grainfold-exports` itself as a library root nests another export directory inside it.
- [ ] A metadata-read failure under Keep leaves an empty export directory behind.
- [ ] Untested: whether Picasa itself tolerates a Unix-ended sidecar. All three voters agreed this can wait.

## Closed

- [x] `.picasa.ini` line endings: unanimous council decision, CRLF for new content.
- [x] Redo, persisting across restarts.
- [x] Export metadata carry or strip, per photo.
- [x] Select-to-strip album export, mixed per photo.
- [x] Exports routed to a scanner-excluded subfolder.
- [x] ICC colour profiles preserved under both export policies; IPTC carry.
- [x] Strip marks persisted to the sidecar.
- [x] Picasa library shell: menu bar, toolbar, left rail, grid headers, bottom bar.
- [x] Edit screen with the three left-hand tabs.
