# Round 6: exports no longer pollute the library

Built 2026-10-17 after a three-voter council ballot. Fixes the defect the council ranked first.

## The defect

Exports were written beside their originals, so the next scan indexed them as photos. A second album export
then exported the FIRST export's outputs, producing `beach-grainfold-grainfold.jpg`, and each export shifted
the photo indices. Round 4's single export already did this; round 5's album export made it compound on every
run.

## The decision, and where the voters agreed

Unanimous that this was the first thing to fix. Unanimous on the mechanism: never write exports into the
scanned folder, and never filter the scanner by a filename pattern such as `-grainfold`, because a user
renaming a file would silently change what gets scanned. `beach-grainfold.jpg` is a legitimate name to choose.

Sol supplied the refinement that was adopted: identify the export directory by a MARKER FILE it contains
rather than by its name alone, so a user's own unrelated folder called `grainfold-exports` is still scanned
normally.

Voter rankings differed on what followed. Fable put strip-mark persistence second, arguing a lost mark can ship
GPS the user believed removed. Argon and Sol put the missing colour profile second. All three ranked the Picasa
line-ending question last and agreed it can wait indefinitely. Both frontier voters independently called the
missing colour profile blocking before the export feature can be called done, so it is round 7.

## The contract, fixed by the coordinator so three agents could work in parallel

- Export directory: `<album folder>/grainfold-exports/`
- Marker: `.grainfold-exports`, contents exactly `grainfold-exports v1\n`
- `grainfold_export::{EXPORT_DIR_NAME, EXPORT_MARKER_NAME, ensure_export_directory}`
- `grainfold_catalog::is_export_directory`

## What landed

**grainfold-export (Codex).** The directory helper. Marker creation uses `create_new(true)`, so repeat calls
are idempotent and an existing marker is never clobbered.

**grainfold-catalog (Kiro).** `is_export_directory` plus scanner wiring, pruning a marked directory at any
depth. Kiro deliberately did NOT depend on grainfold-export, since catalog is a foundation crate and the
dependency would invert the layering, so the two marker constants are duplicated privately and the contract is
what keeps them in step. Kiro also chose FAIL OPEN: a missing, unreadable, non-UTF-8 or mismatched marker
returns false, so the directory is scanned. The reasoning is that failing closed would hide a user's real
photos the moment a marker became unreadable, and the worst case of failing open is that one damaged export
directory is re-scanned. Hiding photos is the worse failure. Five tests cover this, including a
CRLF-terminated marker.

**grainfold-app and grainfold-ui (Claude Code).** Both the single-photo export and the album export route
through `ensure_export_directory`, so one code path covers both. Numbering on a taken name still works inside
the subfolder. A windowless `--album-check` flag was added along with an in-test acceptance check.

## Coordinator verification, independent of the agents' claims

Full suite 153 passed, 0 failed, clippy clean with -D warnings across the workspace.

The in-test acceptance check, run by the coordinator: two album passes over a two-photo tree, exports landing
in `<album>/grainfold-exports/` and `<album>/sub/grainfold-exports/`, numbered `-grainfold` then `-grainfold-2`,
with the scanned and indexed counts staying at 2 on every pass.

The headless route on REAL photos, run by the coordinator: three real JPEGs, two album passes.

    ALBUMCHECK pass=1 scanned=3 indexed=3 exported=3 failed=0
    ALBUMCHECK pass=2 scanned=3 indexed=3 exported=3 failed=0
    ALBUMCHECK pass=3 scanned=3 indexed=3 exported=0 failed=0
    ALBUMCHECK ok: 3 photos, unchanged across 3 scans

Zero files matching `*grainfold-grainfold*` existed afterwards, and every export sat in the marked subfolder
with the marker file present.

Claude Code also ran a red check: restoring the old beside-the-original write makes the test fail with
"pass 2 scanned 4 and indexed 4, pass 1 scanned 2 and indexed 2", which is the defect reproducing exactly.

## Open items

1. **ICC colour profiles and IPTC are still not carried.** Both frontier voters called ICC blocking: stripping
   it changes how the image renders, so a stripped export shifts colours. That is a defect, not a gap. Round 7.
2. **Strip marks remain session-only.** Round 7. The council agreed they should persist, in the per-photo
   sidecar section, with only the non-default stored. Proposed key: `grainfold.export_metadata=strip`
   (Fable) or `grainfold.metadataPolicy=strip` (Sol). Name not yet settled.
3. Grid thumbnails still do not show edits. Waits a round, per the vote.
4. Picasa's tolerance of an LF sidecar is untested. All three voters agreed this can wait indefinitely.
5. Opening `grainfold-exports` itself as the album root nests another export directory inside it. Noted, not
   fixed.
6. A metadata-read failure under Keep leaves an empty marked export directory behind.
