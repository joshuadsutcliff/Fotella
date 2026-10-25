CLAUSE 2 MET: PARTIAL. The shared one-decode route is proven when the worker exists, while the default app artifact omits that worker and cannot decode RAW.

# Independent verification of integration row clause 2

## Plant-and-revert evidence

All failure and restored-pass checks used this acceptance command with the corpus set:

`FOTELLA_RAW_CORPUS=/Users/josh/Fotella-Corpus/raw cargo test -p fotella-app a_real_imported_raw -- --nocapture`

Each mutation compiled and reached the test. The selected file was `cc0/eos20d-raw.cr2`.

1. Thumbnail second decode. In `RawSources::screen`, I inserted a direct second `decode_source` before `shared`. The test failed at `raw.rs:451` with `the thumbnail decoded once`, left `2`, right `1`. After restoration it passed, 1 passed and 0 failed. Before/after blob: `6f2cee0b0df96c918df807d9f8b29dd6c2bbbbc6` / same. Before/mutated/after SHA-256: `527f040b3c1e9f088415f3fef8641d041f3c50d436aaa64af0561b25eaf904be` / `8ec82be0ffa9d58067f658c037b88a2d51aaf79cfdf2a916522eb5b5a29d025c` / original.

2. Export cache bypass. In `SidecarEdits::export_raw`, I cleared `RawSources` before `shared`, forcing export to decode again. The export row named worker run 2, then the test failed at `raw.rs:496`. After restoration it passed, 1 passed and 0 failed. Before/after blob: `8ebf74e7504a85ed423f0deaef519cb92aa76064` / same. Before/mutated/after SHA-256: `88baa655b6ec7d7f8cfdc435dc0ab9fff3f307571f1d6add9e191833f94bec88` / `b231981fec126e7c3db1d6d5331978b9ae39f2f38a7b44ec1fc3764fcb0d91b0` / original.

3. Decode-run identity corruption. In `IsolatedRawDecoder::decode_leased_with_report`, I stamped `report.decode_run` as `run + 17`. The test failed at the direct `thumb_note.run == run` assertion at `raw.rs:451`, left `18`, right `1`. After restoration it passed, 1 passed and 0 failed. Before/mutated/after blob: `0cab7049cc37b44e55c41cc18932b81a38c6689b` / `3ef7648067ac1842786c1b4600f114342c53e214` / original. Before/mutated/after SHA-256: `75c060e2992aace204e87520b11e80506adc4107249eaaf942be3273a984e8ba` / `a8328b51a8b1330734c15c9eb3864f00c273935e3606134ef8646fecd3edbadb` / original.

A targeted marker search returned no hits. Before this required review was added, `git status --short` contained only `AGENTS.md`, `CLAUDE.md`, and `co-load-check.sh`; `git diff --stat` was empty and `git diff --check` was clean.

## Honest labelling

The worker adapter returns a `RawFrame` with sensor samples, CFA layout, levels, white balance coefficients, matrices, and orientation. The accepted CR2 was an undeveloped 16-bit RGGB mosaic. `RawTileSource` then applies levels, as-shot white balance, bilinear demosaic, the interpolated camera matrix to linear Rec.709, and orientation. Screen output is area-averaged and encoded to sRGB. Export uses the same frame at full resolution and records `SourceColour::CameraMatrix`.

The records state that the worker returned an undemosaiced mosaic and describe the in-process develop. They also state that no ICC profile was read. The RAW adapter carries no ICC field, so an embedded RAW profile would be ignored with disclosure. I found no route that silently presents sensor data as a developed image or silently assumes sRGB for RAW input.

## Rulings on the two holes

- Worker packaging: the clause is not fully met for the ordinary app artifact. `fotella-image` has no default feature and the worker binary requires `rawler`. A clean-target `cargo build -p fotella-app` succeeded without producing `fotella-raw-worker`, leaving users with the documented spawn failure. Cheapest honest fix: make the supported build and package entry point build the worker explicitly, copy it beside the app, and have CI assert both artifacts. Label app-only developer builds as lacking RAW support.

- Corpus-dependent gate: a red default workspace suite is the wrong trade for this gate. Commit a small CC0 real RAW fixture and run the one-decode acceptance against it on every machine. Keep the 16-file family inventory as a separate corpus-gated test that skips when the corpus is absent. Ignoring the acceptance test would weaken the gate, and a synthetic file would stop proving a real imported RAW.

## Corpus check

The corpus contains 16 RAW files: CC0 has 1 CR2, 6 DNG, and 3 RAF; `josh/` has 5 CR2 and 1 DNG. All map to `DecodeCapability::RawWorker`, so the mapping claim is correct. The acceptance test checks those extensions and families, then decodes only the smallest CR2. DNG and RAF have mapping coverage rather than full route coverage.

## Still open

- RAW export with `MetadataChoice::Keep` is untested and likely fails in raster metadata carry. The tested export uses Strip.
- A non-empty version 1 RAW stack is refused. An empty one is converted to an empty version 2 record.
- The application never writes the chosen RAW develop recipe into a sidecar, although the reader supports one.
- A packed thumbnail cache hit on a later launch returns `source: None`, so it has no decode record.
- No live window was exercised.
- No DNG or RAF was decoded through thumbnail, preview, and export.
- Export pixels are not compared with a develop of the kept frame. The test checks its dimensions, record, and decode count.
- Concurrent thumbnail, preview, and export requests are not exercised, so slot coalescing remains untested.
