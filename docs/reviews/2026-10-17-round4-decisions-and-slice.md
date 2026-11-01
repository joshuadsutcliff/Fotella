# Round 4: the three decisions and the slice

Built 2026-10-17 against commit `809b2b2`. All three of Josh's decisions are implemented and the council's
recommended slice is proven end to end. Coordinator verification follows each claim.

## Decision 1: undo persists across restarts. VERIFIED

`EditStack` now owns a journal of the `Applied` records, every `set` pushes one, and a new `undo()` reverses
the last through the same lossless `restore` the edit model already used. The journal persists to a
`[fotella.undo:<file>]` section beside `[fotella.edit:<file>]`, so persistence stays in the sidecar and
there is no second file to keep in sync.

Reproduced by the coordinator in three separate process launches on a scratch corpus, not taken from the
worker's report:

- Launch 1, `show,exposure=1.5,show`: preview mean moves 124.02 to 214.64, journal reported as 1, and the
  sidecar gains `[fotella.edit:p0.jpeg] exposure=1.5` and `[fotella.undo:p0.jpeg] 0=exposure:1.5:~`.
- Launch 2, a fresh process, `show,export,undo,show`: it reads back `exposure=+1.50` with `journal=1` before
  anything is touched, so both the edit AND the undo history survived the restart. Export writes
  `p0-fotella.jpeg`, then undo returns the photo to `exposure=+0.00`, `journal=0`.
- The source photo's sha256 is identical before and after.

The named test `undo_survives_a_persist_drop_reload_cycle` also passes, and it does the honest version of the
check: apply, persist, drop the in-memory objects, reparse from the sidecar text alone, and undo.

## Decision 2: the duplicate orientation decode is deleted. VERIFIED

`crates/fotella-app/src/decode.rs` is gone. The app now calls `fotella_image::decode_file`, which has
applied EXIF orientation since round 3, and downscales only when a side exceeds the requested edge.

Performance moved both ways and both directions are recorded: about 10 percent faster cold (1784 to 1901 ms
becomes 1600 to 1667 ms) but roughly 110 to 140 MB more peak memory (about 490 MB becomes about 600 MB). The
cause is inferred, not measured: the new path materialises full-resolution RGBA before downscaling.

## Decision 3: the Rust floor is raised. DONE, and it had a consequence

The workspace now declares 1.88 and `fotella-agent` inherits it rather than declaring its own 1.88, so there
is one source of truth.

**Raised by the coordinator, and it broke lint.** `chunks_exact_to_as_chunks` is MSRV-gated: clippy suppressed
it while the floor was 1.80 because the suggested `as_chunks` API did not exist yet. Raising the floor to 1.88
turned it on, producing five errors in `fotella-legacy`, a crate untouched since iteration 1. Fixed by
switching the five fixed-width decode loops to `as_chunks::<N>()`, which is also stricter because it yields
`&[u8; N]` rather than a slice whose length the compiler cannot know. Clippy is clean workspace-wide again.

## The slice. VERIFIED end to end

Pick a photo, change exposure, see the correction, quit, reopen with the edit and undo intact, export. All
three launches above are that path, run through the real window and the real update messages.

- The export refuses to overwrite. Independently checked: with a 19-byte decoy already at the target name,
  the export went to `-2` and the decoy still read "decoy, must survive".
- `fotella-export` uses `create_new(true)`, which is atomic, so the refusal cannot be raced.
- Applying the edit to a 2560x1707 image costs 3.3 to 5.1 ms, so preview is not the bottleneck.
- Workspace: builds clean, 124 tests pass, clippy clean with `-D warnings`.

## Defects found while verifying. None block the goal, all are real

1. **The sidecar fotella writes uses LF line endings; every real the legacy photo manager sidecar uses CRLF.** Confirmed by
   hexdump on both. This matters because the whole point of criterion 1 was compatibility with the legacy photo manager's own
   format, and it is untested whether the legacy photo manager tolerates LF. If it does not, fotella would produce a sidecar
   the legacy photo manager rewrites or discards.
2. **A sidecar fotella creates from scratch begins with a blank line** before the first section header. The legacy photo manager
   does not do that.
3. **After undoing back to empty, empty section headers are left behind** in the sidecar.
4. **Redo does not exist.** `undo` pops the journal entry, so there is no way forward again. Nobody specified
   redo; it is raised here so it is a decision rather than an accident.
5. **Export drops all metadata.** `export_rgba` takes pixels only, so an exported file loses EXIF and XMP:
   date, camera, GPS, and the caption the legacy photo manager embeds. A future signature needs a metadata pass-through.
6. Grid thumbnails do not show edits; only the lightbox preview and the export do.
7. Exports land in the library folder and are picked up as new photos on the next launch.
