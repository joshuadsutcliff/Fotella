# Integration row, clause 2 close-out: COMPLETE

Date 2026-10-25. Base HEAD dfca3b4. Builder: Claude Code (an Opus worker), finished by Codex. Answers `docs/reviews/2026-10-25-integration-row-clause2-verification.md`.

## Build and packaging

- New `scripts/build-app.sh [--release]`: builds `fotella-app` (the `fotella` executable), then `cargo build -p fotella-image --features rawler --bin fotella-raw-worker`, and exits 1 unless both `$CARGO_TARGET_DIR/<profile>/fotella` and `fotella-raw-worker` exist. Cargo puts both in one profile directory, which is where `raw::worker_path` (`crates/fotella-app/src/raw.rs:62`) already looks, so nothing is copied. RAW decoding stays in the worker.
- App-only builds say so at startup: `main.rs` now prints `warning: RAW support unavailable: fotella-raw-worker not found at <path>; build with scripts/build-app.sh` when it cannot find the worker. The README names the script as the supported build entry point.
- The executable script passed from a clean scratch target. Both binaries were present under `/tmp/fotella-clause2-build.ngzIiA/debug/`: `fotella` at 103,987,576 bytes and `fotella-raw-worker` at 37,240,576 bytes.
- No justfile, Makefile, xtask, or CI workflow existed. `.gitignore` and `.gitattributes` exclude no `*.cr2` path.

## Committed fixture and tests

- `crates/fotella-app/tests/fixtures/raw/eos20d-raw.cr2` is a Canon EOS 20D file from raw.pixls.us under CC0 1.0. Its SHA-256 is `db78660d48589130d99e0bc621424851eb0f84df052634fb5bc89c7a02fe7033`.
- The fixture hash was verified on 2026-10-25 against both `/Users/josh/Fotella-Corpus/raw/cc0/eos20d-raw.cr2` and the corpus manifest line `db78660d48589130d99e0bc621424851eb0f84df052634fb5bc89c7a02fe7033  ./eos20d-raw.cr2`. `tests/fixtures/raw/PROVENANCE.md` records the source, license, hash, and reason for committing the file.
- `a_real_imported_raw_is_decoded_once_for_thumbnail_preview_and_export` runs by default from the committed fixture. Its decode-count assertions are unchanged. Decoding tests share a lock because the decode-run counter is process-wide.
- `corpus_raw_families_map_to_the_isolated_worker` holds the 16-file family inventory. It remains ignored by default with a guard that panics when run without `FOTELLA_RAW_CORPUS`.

## Metadata kept on RAW export

Decided in code, not measured on a real RAW. Keep goes through `MetadataPolicy::CarryFrom`, which reads EXIF through `image`'s JPEG, PNG, and TIFF decoders. Nothing reads a camera RAW container's metadata, and the develop already applied orientation. A RAW export with Keep is refused before any decode with `RawExportRefusal::KeepMetadata` (`crates/fotella-app/src/edits.rs`), whose text ends "not exported, so no metadata is lost. Mark it to strip to export it without". Keep is the UI default, so a RAW exports only once the user picks Strip. `a_raw_export_keeping_metadata_is_refused_with_its_reason` uses a stand-in `.cr2` because the refusal precedes any read; it asserts the reason, no decode, and no export directory.

## Gates

- `env -u FOTELLA_RAW_CORPUS cargo test --workspace --no-fail-fast`: exit 0, 612 passed, 0 failed, 5 ignored. The five ignored tests are the prior baseline of four plus the corpus inventory test. The committed-fixture acceptance test passed by default.
- `FOTELLA_RAW_CORPUS=/Users/josh/Fotella-Corpus/raw cargo test -p fotella-app -- --include-ignored corpus_raw_families_map_to_the_isolated_worker`: exit 0, 1 passed, 0 failed, 0 ignored, 37 filtered out in the app unit binary. The display end-to-end test binary had 0 run and 1 filtered out.
- `cargo clippy --workspace --all-targets`: exit 0 with no Fotella warnings. Cargo printed only the third-party `block v0.1.6` future-incompatibility note.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`: exit 0.
- `CARGO_TARGET_DIR=/tmp/fotella-clause2-build.ngzIiA bash scripts/build-app.sh`: exit 0. The script reported both required binaries, and a direct `ls -l` confirmed them.

## Still open

- Carry metadata from RAW for real needs a RAW container metadata reader.
- Version 1 RAW stacks are refused; the develop recipe is never written to a sidecar; a packed thumbnail cache hit has no decode record.
- No live window was exercised. DNG and RAF have mapping coverage, not full thumbnail, preview, and export route coverage.
- Export pixels are not compared with a develop of the kept frame. Concurrent thumbnail, preview, and export requests do not exercise slot coalescing.
- A plain `cargo build -p fotella-app` remains an app-only developer build without RAW support. The supported script builds both artifacts, while CI has no matching two-artifact assertion because the repository has no CI workflow.

CLAUSE 2 MET: YES for the supported build path. The one-decode acceptance runs from a committed real RAW, and the supported build produces the app and isolated worker together.
