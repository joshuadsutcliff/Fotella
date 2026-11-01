# Round 7: colour profiles, IPTC, and durable strip marks

Built 2026-10-17 on the council's next two priorities. Both frontier voters had called the colour-profile gap
blocking, on the grounds that shipping an export control which shifts colour is a defect rather than a
documented limitation.

## The decision that shaped this round

ICC is not personal metadata. It is colour interpretation, and dropping it changes how the image renders. So it
must survive BOTH policies. That makes `Strip` mean "remove the metadata that describes or locates the photo,
and keep what determines how it is displayed", not "remove every segment".

Consequence for the API: `Strip` now carries the source path, because stripping still has to read the source's
ICC profile.

    pub enum MetadataPolicy<'a> {
        Strip(&'a Path),
        CarryFrom(&'a Path),
    }

IPTC follows EXIF, since it is descriptive metadata in the same sense: carried under CarryFrom, removed under
Strip.

## What landed

**fotella-export (Codex).** ICC preserved under both policies. JPEG APP2 sequences are validated, ordered by
their sequence byte, reassembled and rewritten in chunks of at most 65,519 profile bytes, supporting up to the
JPEG limit of 255 segments; anything larger returns a typed error and is never truncated. PNG `iCCP` is
decompressed, retained byte for byte and recompressed. APP13 IPTC is retained byte for byte under CarryFrom,
including multiple matching segments. APP13 cannot be mapped losslessly into PNG, so that cross-container case
returns an error rather than dropping data. 17 tests.

**fotella-edit (Kiro).** The strip mark persists as `export_metadata=strip` inside the existing
`[fotella.edit:<file>]` section, riding the same `read_stack`/`write_stack` path as the ops, undo journal and
redo stack. Only the non-default is stored, so opening a folder and doing nothing is a byte-exact no-op. A
value that is not exactly `strip` reads back as carry, which fails open to the non-destructive default, so a
hand-edited or corrupted value can never silently strip metadata. 34 tests.

**fotella-app (Claude Code).** The unblock: the strip call site now passes the source path. The four new
error variants are surfaced rather than retried through a lossy fallback. One genuine UX catch: an ICC failure
must NOT offer the round 5 hint "mark it to strip to export it without", because stripping also keeps the
colour profile, so that advice would send the user to a fix that fails identically. The ICC case says instead
that the profile is kept even when stripping.

## A build break, caught twice

Codex's change to `Strip` broke `fotella-app/src/edits.rs`, and Codex reported its own status as `partial`
rather than claiming success. Kiro independently hit the same failure and correctly attributed it to a file it
did not own, and neither agent touched another writer's crate. Codex also corrected its own round 5 report,
which had described ICC and IPTC as outside the surface; that statement was stale and is now superseded.

## Coordinator verification, on a real photo

Full suite 165 passed, 0 failed, clippy clean with -D warnings, workspace builds.

Using a real JPEG carrying a Display P3 profile, exported through the app's script harness:

- `metadata=strip` output: `ICC_PROFILE` present, `sips` reports `profile: Display P3`, and no EXIF.
- `metadata=keep` output: `Display P3` present and EXIF present.
- The source for comparison: `Display P3`, EXIF present.

So stripping removes the personal metadata and preserves the colour profile, which is the point of the round.

## Open items

1. Grid thumbnails still do not show edits. The vote put this behind the above.
2. The UI label on a stripped export says "metadata stripped". Accurate for personal metadata, but the user is
   not told the colour profile was kept. Noted by Claude Code.
3. Opening `fotella-exports` itself as an album root nests another export directory inside it.
4. A metadata-read failure under Keep leaves an empty marked export directory behind.
5. The legacy photo manager's tolerance of an LF sidecar remains untested, which all three voters agreed can wait indefinitely.
