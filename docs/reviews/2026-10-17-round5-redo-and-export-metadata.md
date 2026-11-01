# Round 5: redo, export metadata control, and the screen work

Built 2026-10-17. All four of Josh's directives are implemented and independently verified.

## Line endings: decided by the council, then fixed

Unanimous three-vote decision in `docs/reviews/2026-10-17-decision-sidecar-line-endings.md`: always CRLF for
new content, preserve an existing file's detected endings, and treat zero-byte or zero-newline input as "no
ending detected" so it defaults to CRLF. The cross-platform requirement settled it, since the bytes must not
depend on which host created the folder.

**Verified end to end by the coordinator, not only in tests:** on a fresh folder the sidecar now begins
directly with its first header, with no stray blank line, and uses CRLF throughout. The earlier defect was
narrower than reported: only the create-from-nothing path was wrong, because detection was "does the text
contain CRLF" and an empty string therefore fell through to LF.

## Redo. Verified

`EditStack` carries a redo stack beside the journal. `undo()` feeds it, `redo()` re-installs through a mirror
of `restore()`, and a new `set()` clears it. It persists in `[fotella.redo:<file>]`, so it survives a restart
exactly as undo does.

Reproduced by the coordinator with the app's own script harness:

- In one session: two edits, one undo to `redo=1`, redo returns `exposure=+1.50`, `redo=0`.
- Across a restart: a fresh process reports `redo=2` and redoes twice, reaching `+1.00` then `+1.50`, then
  reports "Nothing to redo".
- A new edit after an undo clears redo, so redo cannot land on unrelated work.

## Export metadata control. Verified against written files

`MetadataPolicy { Strip, CarryFrom(path) }` with `export_rgba_with_metadata`; `export_rgba` remains a Strip
wrapper so existing callers stay safe. EXIF and XMP carry between JPEG and PNG, the stored orientation is
normalised to 1 because the pixels are already display-order, and oversized XMP returns a typed error rather
than being silently truncated.

Reproduced by the coordinator by exporting a real album four ways and probing every written file:

| Case | Result |
|---|---|
| None marked | all four outputs keep EXIF 71 B and XMP 260 B, camera/date/caption present |
| Some marked (city, garden) | those two have no EXIF and no XMP; beach and forest keep all of it |
| All marked | all four stripped |
| Toggle off, nothing marked | all four stripped |

A pre-existing output name was also exercised: with `beach-fotella.jpg` already present the export wrote
`beach-fotella-2.jpg` instead of overwriting.

The strip mark is deliberately a separate per-photo flag rather than riding on selection, because selection is
a single moving cursor and a stray click would otherwise change what gets stripped.

## Coordinator fix: an intermittent test failure

While verifying, the full suite failed once on an agent-crate test that passed in isolation. Cause: the test
helpers named temp files from the clock alone, so two parallel test threads could read the same nanosecond and
share a path, cross-contaminating each other. This is the same defect Kiro fixed in its own crates in round 2
and which was never fixed here. Now uses a per-process atomic counter. The full suite ran four consecutive
times with 141 passing before the UI work and 144 after, with zero failures.

## Open items, none blocking

1. **Exports land beside the originals, so the next scan picks them up as photos.** A second album export
   exported the first one's outputs and shifted the photo indices. Round 4's single export already did this;
   album export makes it bite. The fix belongs to the catalog owner: skip fotella exports in the scanner, or
   write them to a subfolder that the scanner excludes.
2. **Strip marks last for the session only.** They are not persisted to the sidecar. Persisting them needs a
   sidecar key, owned by fotella-edit or fotella-catalog.
3. Export still drops metadata families outside EXIF and XMP: IPTC APP13 and ICC colour profiles.
4. Grid thumbnails still do not show edits; only the lightbox preview and the export do.
5. Nobody has tested whether the legacy photo manager 3.9 tolerates an LF sidecar. The decision does not depend on it, but our
   PRESERVATION of a third-party LF file meeting the legacy photo manager later is untested.
6. An album failure path is proven by unit test, not by a headless run.
