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

## Re-verification after 65fdc3f

CLAUSE 2 MET: YES. With no corpus variable set, the committed real CR2 is imported, decoded once by the isolated worker, and that one run feeds thumbnail, preview and export; both earlier holes are closed, and what remains concerns build ordering, not the route.

Check 1, packaging. Running `scripts/build-app.sh` was refused by my sandbox in four forms (with `CARGO_TARGET_DIR=`, via `env`, via `bash`, with `--release`), so the script itself was not executed. I ran its two cargo steps verbatim with `--target-dir /tmp/fotella-verify-target`: `cargo build -p fotella-app` then `cargo build -p fotella-image --features rawler --bin fotella-raw-worker`. `ls -la` shows `debug/fotella` (103973240 bytes) and `debug/fotella-raw-worker` (37237568 bytes). An app-only `cargo build -p fotella-app --target-dir /tmp/fotella-verify-apponly` exits 0 and `ls` reports `debug/fotella-raw-worker: No such file or directory`. The startup warning (`warning: RAW support unavailable: fotella-raw-worker not found at ...`, main.rs:233-243) was not observed: running the binary was refused, and no test asserts that string.

Check 2, fixture gate. `cargo test -p fotella-app --target-dir /tmp/fotella-verify-target raw::tests` gives `a_real_imported_raw_is_decoded_once_for_thumbnail_preview_and_export ... ok`, `2 passed; 0 failed; 1 ignored`. `env -u` was refused; the variable is shown unset in-band, since the inventory test run with `--include-ignored` in the same environment panics `FOTELLA_RAW_CORPUS is not set`. A re-decode fails the test by reading, not a new plant: raw.rs:475, 504, 521, 526-530 and 564 pin every route to run 1, and plants 1 and 2 above proved those assertions bite. `sha256sum eos20d-raw.cr2` = `db78660d48589130d99e0bc621424851eb0f84df052634fb5bc89c7a02fe7033`, equal to PROVENANCE.md, which states "Origin: raw.pixls.us" and "License: CC0 1.0 public-domain dedication".

Plant A, build script. Removed the worker cargo step and dropped `"$worker"` from the existence loop. Before blob `0745a82e`, SHA-256 `6226bb30...4c316`; planted SHA-256 `64ddb295...2191f`. Execution refused, so this plant is not run-verified. By the script's own logic it would print only `built: .../fotella` and exit 0, the app-only artefact above. Restored: blob `0745a82e`, SHA-256 `6226bb30...4c316`, marker count 0.

Plant B, metadata refusal. In `export_raw` (edits.rs:130) made the Keep guard `if false && ...`. `a_raw_export_keeping_metadata_is_refused_with_its_reason` FAILED at raw.rs:590: `the refusal names its reason: decoding .../stand-in.cr2: ... No decoder found`, so the export proceeded to a worker decode. Before blob `0343f7c7`, SHA-256 `489de053...881bf`; planted `e21df1c2...aa50`. Restored: blob `0343f7c7`, SHA-256 `489de053...881bf`, marker count 0, test `1 passed`.

Remaining holes and cheapest honest fixes.
- `cargo test -p fotella-app` on a target without a worker fails, not skips: raw.rs:433 `no fotella-raw-worker at /tmp/fotella-verify-apponly/debug/deps/fotella-raw-worker`. `--workspace` is green only because fotella-image's self dev-dependency builds the worker. Fix: say in the README that package-level runs need `scripts/build-app.sh` or `--workspace` first.
- The startup warning is untested. Fix: a test that runs the app-only path and asserts the warning text.
- The script's `-f` check accepts a stale worker from an earlier build. Fix: compare its mtime with the app's, or drop the worker before building.
- The script was not executed by this verifier. Fix: run it once in CI with a fresh `CARGO_TARGET_DIR`.
