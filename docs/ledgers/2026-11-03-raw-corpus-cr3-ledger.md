# RAW corpus additions and CR3 ledger

This round ran on 2026-11-03. The governing brief was to add harvested RAW samples to the corpus, publish the asset, and make CR3 a tested case.

## What landed

- Release `raw-corpus-2026-11-03`, asset `fotella-raw-corpus-2026-11-03.tar`, was published before any commit. Remote confirmation via `gh release view`: state uploaded, size 1,261,240,320, and GitHub's digest equals the local pack digest. Release `raw-corpus-2026-10-31` stays published and unchanged.
- The merged manifest has 48 files: the 18 existing entries are identical and 30 additions are carried verbatim with per-file licence, source, source URL, bytes and SHA-256. Digests are owned by `ci/raw-corpus/manifest.json`. Local verify read `verified 48 files`.
- A baseline re-pack of the extracted 2026-10-31 set reproduced its published digest, so the pack is deterministic.
- `ci/raw-corpus/PROVENANCE.md` was updated with the sampling date, the source, the Canon vendor-terms refusal, the 146 CC BY-NC-SA 4.0 refusal, and the limits of the harvest decode check. The visibility item in `docs/public-launch-prep.md` names the new tag too.
- Fixture `crates/fotella-image/tests/fixtures/raw/canon-eos-r5-mark-ii-7884.cr3`, 7,564,960 bytes, with its own PROVENANCE.md. It is the smallest CR3 in the set, about the size of the already committed 7,489,116-byte `eos20d-raw.cr2`. It is a CC0 CRAW file in APS-C crop mode, decoding to 5376x3574, so it does not exercise the full-frame R5 Mark II path.
- `crates/fotella-image/tests/raw_worker.rs` gains `committed_cr3_fixture_decodes_at_the_worker_boundary` and `committed_cr3_fixture_is_refused_by_managed_admission`, both on the default suite.
- `crates/fotella-image/tests/raw_corpus_rows.rs` gains 16 ignored CR3 rows, one per Canon body, named by body. `crates/fotella-app/src/raw.rs` gains 9 ignored vendor inventory rows (Nikon, Sony, Fujifilm, Panasonic, Olympus, OM System, Pentax, Google, Sigma).
- `.github/workflows/ci.yml`: tag and asset updated, digest streamed, two new row steps, and the CR3 step with `--test-threads=1`. `scripts/platform-ci-acceptance.sh`: the same two groups through a new `run_n_tests` helper, because `run_one_test` only accepts exactly 1 passed. `scripts/raw-corpus.py`: tag, asset and created constants.

## Decisions taken this round

- Tag: the additions manifest's `proposed_corpus_tag` is null although the brief says to use the tag it proposes. The date convention was followed.
- CR3 is refused by the app today. `decode_reservation` in `crates/fotella-image/src/raw/memory.rs` has keys only for CR2, DNG and RAF, and `probe_source` in `rawler_adapter.rs` maps every other format to Unknown, so the managed path fails with `no measured RAW reservation for Unknown/Cfa/1/U16`. The harvest's "all 30 decoded" used the worker's plain `decode` subcommand, which skips admission. The brief bars decode changes, so the CR3 test and rows drive the plain subcommand, and a second test pins the refusal as a tripwire for whichever increment adds a measured reservation. These green tests do not show that the app opens CR3.
- Measured through the managed decoder with a throwaway test, since deleted: all 10 NEF, ARW, RW2, ORF and PEF additions are refused the same way, and 2 RAF and 2 DNG additions are admitted. So 26 of the 30 additions are refused by the app today. The vendor inventory rows only check that the file exists and maps to the worker, so they do not catch this.
- The format support plan's line "a known body gets a developed thumbnail, lightbox and export" does not match this behaviour for CR3. CR3 work is scheduled at P3-I6.
- e2e subjects: `raw_input` picked the smallest file per family, so the additions moved the DNG rows to the 2 MB 8-bit Sigma fp (1936x1090 export) and the RAF rows to the X-S10. To avoid weakening those rows they are pinned by exact file name to `iphone6s-16bit.dng` and `xt3-14bit-compressed.RAF`. Measured on the pins: MAE 1.147 (DNG) and 0.981 (RAF), equal to the figures in the 2026-10-30 persistence review. Before pinning, the unpinned picks also passed, at MAE 1.499 and 0.967.
- CI memory: the job held 706,166,784 bytes max RSS on the old archive and 1,281,916,928 on the new one (archive 1,261,240,320), tracking the `read_bytes` line. Download plus extraction uses about 2.4 GiB of disk. GitHub's runner page could not be read because WebFetch is not granted in this session, so "would it break" could not be settled from the spec. The digest was streamed anyway in the tag commit, and the re-measured max RSS is 23,740,416 bytes. Measured on macOS, not on a runner.

## Verification

Default suite with `FOTELLA_RAW_CORPUS` unset.

- `cargo test -p fotella-app --test catalog_metadata_roundtrip`: exit 0, 22 passed. `cargo test -p fotella-image`: exit 0, 171 passed, 0 failed, 17 ignored.
- `cargo test --workspace`: exit 0, 950 passed, 0 failed, 34 ignored, 1814 s. That is 948 plus the 2 fixture tests; ignored is 9 plus the 25 new rows.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0, only the existing `block v0.1.6` notice. `cargo fmt --all -- --check`: exit 0.
- Foreground deviation: the first workspace run hit the 600 s foreground limit, was moved to the background and was killed at its time limit with 0 failures so far and no result. It was rerun as a tracked task with an exit marker. The acceptance run below was also a tracked task. Both exit codes were read before moving on. No gate result was reported from an unfinished run.
- Corpus rows, counted separately, by `FOTELLA_RAW_CORPUS=<merged corpus> FOTELLA_ACCEPT_LOG_DIR=<dir> bash scripts/platform-ci-acceptance.sh --corpus`: `ACCEPTANCE: PASS`, exit 0, 1682 s. 30 rows passed, 0 failed: 4 restart and pixel rows, 1 family inventory, 16 CR3 bodies, 9 vendor inventory. `raw-corpus-manifest` passed. display-e2e and thumb-bench were skipped, not requested.

## Commits

Each commit was pushed and carries `[skip ci]`: `4ff170b` fixture and tests, `b8f6549` manifest, `8fe66ac` provenance, `d422cfc` CI tag and streaming.

## Left open

- Nothing here ran on a hosted runner: pushes carry `[skip ci]` and `ci.yml` is manual-run only. The streamed digest, the new steps and the default-suite CR3 tests are unproven on Linux and Windows. The GitHub runner RAM and disk figures are unverified.
- App admission for CR3, NEF, ARW, RW2, ORF and PEF needs measured reservations. It was not done here because decode changes were barred.
- Local and LAN corpora were not refreshed: `/Users/josh/Fotella-Corpus/raw` and the LAN legs' corpus directories hold the older set, so manifest verify and the new rows will fail there until refreshed from the new asset. The runs above used the merged corpus at a scratch path.
- `scripts/raw-corpus.py manifest --write` would flatten the additions' per-file provenance to the coarse set values. Do not use it to regenerate this manifest until that is changed.
- The repository's history grows by the 7,564,960-byte fixture permanently.
- The corpus's `cc0/SHA256SUMS.txt` is carried unchanged and lists only the 2026-10-31 files. The manifest is the authority.
