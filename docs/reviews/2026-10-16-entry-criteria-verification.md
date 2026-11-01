# Entry criteria: coordinator verification

Verified 2026-10-16 against `73205e6`. Kiro did the work; this is the coordinator's independent check,
because a worker's report is a self-report and two of the claims were the kind that pass while being wrong.

## Criterion C, prune safety: CONFIRMED

`prune_missing` now takes the catalog roots and returns `RootUnavailable` without deleting when a root is
missing or is not a directory. `prune_to_paths` returns `EmptyKeepSet` on an empty keep set. Both error
rather than no-op, so a caller cannot miss them.

Read in the source, not taken from the report. Two new tests assert the index survives a renamed root, a
non-directory root, and an empty keep set. The old test that asserted an empty set clears the index was the
bug and was removed.

## Criterion 2, EXIF orientation in the library layer: CONFIRMED, and the test is a real oracle

`fotella-image::decode_bytes` now decodes through an explicit decoder, reads the orientation, applies it,
and returns display-order pixels. `DecodedImage` gains a public `orientation` field. `fotella-thumb`
inherits the fix through `generate`. No new dependency, since the pinned `image 0.25.10` already exposes
`ImageDecoder::orientation` and `DynamicImage::apply_orientation`.

The claim worth checking was that the new matrix tests would fail without the fix, meaning the fixtures are
an independent oracle rather than a tautology that restates the implementation. Checked by actually doing it:

- Commented out `dynimg.apply_orientation(orientation)` in `fotella-image/src/decode.rs`.
- `fotella-image`: `all_eight_orientations_decode_to_the_same_display_image` FAILED,
  `orientation 2: pixels not in display order`, 12 passed 1 failed.
- `fotella-thumb`: `thumbnails_are_correctly_oriented_for_all_eight_values` FAILED,
  `orientation 2: thumbnail pixels not in display order`, 2 passed 1 failed.
- Restored the line. `sha256` identical to before. All suites pass again.

Both tests fail for the right reason at the right orientation, so the fixtures genuinely encode the EXIF
definition rather than the crate's own transform.

## Criterion 3, performance reproduction: see its own record

`docs/reviews/2026-10-16-entry-criterion-3-perf-reproduction.md`. Warm median 95.6 ms against a claimed
83 to 100 ms, staleness probe passed, cold `first_screen` did not reproduce and is recorded unexplained.

## Criterion 1, a real legacy-app-written sidecar: NOT MET, blocked outside the repo

No legacy sidecar written by the legacy photo manager exists to test against, and the legacy photo manager is discontinued. This needs a
Windows host or VM carrying a working the legacy photo manager 3.9. Until one is available, criterion 1 cannot pass and the
round 4 gate on it cannot lift.

## Workspace state at this commit

- `cargo build --workspace`: clean.
- `cargo test --workspace`: 101 passed, 0 failed, 41 suites green.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean, after one pre-existing fix below.

## A defect the coordinator introduced and then corrected

Commit `3337c47`, whose message says it verifies entry criterion 3, does not compile. It swept Kiro's
mid-flight edits into an unrelated docs commit, because the coordinator ran `git add -A` while a worker was
middle of a file. Its `fotella-catalog/src/index.rs` references `CatalogError` while importing only
`Result`. Proved by checking that commit's own `index.rs` out and running `cargo check`: `use of undeclared
type CatalogError`, 2 errors.

Corrected in `73205e6`, which carries the same work completed and compiling. The lesson is the one this
repo already had written down and the coordinator ignored: stage the paths you mean, never `git add -A`,
while another writer is active.

## Pre-existing workspace lint failure, cleared

`fotella-legacy/src/lib.rs:1219` tripped `clippy::needless_borrows_for_generic_args` on a stray `&`.
Untouched since iteration 1, and invisible until now because every round's brief scoped clippy to the
agent's own crates. One character, fixed, so the workspace-wide gate is green.
