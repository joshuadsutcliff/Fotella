# Integration row, clause 2: a real imported RAW through thumbnail, preview and export

Date 2026-10-25. Base HEAD 43ce94f. Builder: Claude Code (an Opus worker built it; the conductor re-verified the gates and committed).

## Imported-to-export path now
- Import: the scanner admits RAW by extension and the index records `media_kind=raw`, `decode_capability=raw-worker` (fotella-image ext.rs:54, source.rs:1044). Every corpus family (CR2, DNG, RAF, 16 files) already mapped to the worker; no mapping change was needed, and the acceptance test checks it over the corpus.
- One decode: `RawSources::shared` (crates/fotella-app/src/raw.rs:193) calls `IsolatedRawDecoder::decode_source` once per path, mtime and length, keeps the `DecodedSource` (two kept, evictable as pressure relief) and plans the as-shot develop recipe once. Concurrent requests wait on one slot.
- Thumbnail and lightbox: `ThumbLoader::decode` sends a RAW to `RawSources::screen` (raw.rs:242), which develops the kept frame through `RawTileSource`, area-averages it to size with `proxy_from_source` under the governor, and encodes sRGB. The pixels carry the decode's note in the new `Decoded::source` (fotella-ui loader.rs).
- Preview record: `render_job` leads with that note's row (`RAW decode: CPU, worker decode run <n>: ...`) instead of the generic `Decode` row, for version 1 and version 2 alike; the Performance panel shows it.
- Export: `SidecarEdits::export_raw` (crates/fotella-app/src/edits.rs:121) takes the same kept decode and renders it at full resolution through `plan_float_work` and `execute_plan_with`, leading its record with the same note. An unedited RAW exports an empty version 2 record; a version 1 stack on a RAW is refused with its reason.
- No RAW is parsed in the UI process. The develop is the engine-free `fotella_image::raw` arithmetic on the returned frame.

## What the decoder result contains
The worker returns the sensor samples undeveloped: for the acceptance CR2, an RGGB CFA mosaic of 16-bit samples (white level 4095), 3596 x 2360, in sensor order, with levels, as-shot white balance and two colour matrices (`DecodedSource::from_raw` keeps it unchanged, fotella-image source.rs:276). Screen routes and export develop it here: levels, as-shot white balance, bilinear demosaic, interpolated camera matrix to linear Rec.709, orientation. Screen images are an area-averaged proxy of that develop, sRGB-encoded, with no ICC profile read. Export records its source colour as the new `SourceColour::CameraMatrix` / `SourceSpace::CameraMatrix`, not assumed sRGB.

## Governor
The decoder is built with `IsolatedRawDecoder::with_governor(worker, WorkerLimits::default(), governor)` (raw.rs:177), where `governor` is the application's one governor from `settings.memory_governor()` (main.rs:226, passed at main.rs:238). Probe and decode reservations, the kept frame's lease, the screen develop and the export all lease from it. `RawSources` is registered as pressure relief (main.rs:249).

## Acceptance test
`raw::tests::a_real_imported_raw_is_decoded_once_for_thumbnail_preview_and_export` (fotella-app). It imports the smallest corpus RAW (cc0/eos20d-raw.cr2), runs the grid `Pipeline`, the Edit screen's own render job through the new `gallery::preview_headless`, and `export_saved`, brackets them with the new `fotella_image::raw::last_decode_run()` counter (must move by exactly one), requires the same run, decoder identity, frame description and diagnostics in all three records, and checks the screen pixels equal a develop of the kept frame. Unset `FOTELLA_RAW_CORPUS` fails with a message naming the variable and `/Users/josh/Fotella-Corpus/raw`.
Command: `cargo build -p fotella-image --features rawler --bin fotella-raw-worker && cargo test -p fotella-app --config "env.FOTELLA_RAW_CORPUS='/Users/josh/Fotella-Corpus/raw'" a_real_imported_raw -- --nocapture` (or set the variable in the shell). Passed here in about 19 s.
Falsifiability: making export decode through a fresh `RawSources` failed at raw.rs:496 (export row named `worker decode run 2`); making the loader decode fresh per request failed with `the preview used the thumbnail's decode, left: 2, right: 1`. Both reverted.

## Gates
- `cargo test --workspace --no-fail-fast -q` with `FOTELLA_RAW_CORPUS` set (through `--config env.`): exit 0; 611 passed, 0 failed, 4 ignored over 69 `test result:` lines (baseline 610 plus the acceptance test). The pre-existing `hundred_megapixel_image_stays_within_budget` takes about 6 minutes in debug.
- `cargo clippy --workspace --all-targets`: exit 0, no Fotella warning; only the existing `block v0.1.6` notice.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`: exit 0.

## Open
- Keep-metadata export of a RAW is untested and likely fails (the carry reader guesses a raster container); the test uses Strip. Never silently downgraded.
- Version 1 edits on a RAW preview and thumbnail, but their export is refused. The develop recipe is not persisted to the sidecar.
- A non-test `cargo build` does not build `fotella-raw-worker`; without it RAW photos fail with the spawn error naming the path. Status bar size for a RAW still comes from `image_dimensions`.
- `cargo test --workspace` without the corpus variable now fails by design.
- A RAW thumbnail served from the thumbnail pack on a later launch carries no decode note: nothing was decoded, so `source` is `None`.
- The live app window was not exercised; the preview ran headless through the gallery's own render job.

## Judgment calls
- Variable `FOTELLA_RAW_CORPUS` (a directory) in the `FOTELLA_RAW_*` family; the test picks the smallest RAW for debug-build speed.
- The process-wide decode counter mirrors clause 1's run counter; only this test decodes RAW in the fotella-app binary.
- Screen routes develop through the export's `RawTileSource` (real demosaic) rather than a demosaic-free proxy, so all three show one develop.
- The test gate is read as "run on this host with the corpus present": item 5 requires a loud failure when the variable is unset, so a variable-free `cargo test --workspace` cannot also exit 0. Both gate runs set it.
- The worker made no git writes; the conductor committed after re-running the acceptance test, the full workspace suite and clippy itself.
