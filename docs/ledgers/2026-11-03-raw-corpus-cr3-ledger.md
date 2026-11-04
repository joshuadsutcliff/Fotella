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


## P3-I6 measured reservations, 2026-11-03

The release archive was downloaded to `target/raw-measurement-corpus/fotella-raw-corpus-2026-11-03.tar` using `gh release download raw-corpus-2026-11-03 --pattern fotella-raw-corpus-2026-11-03.tar --dir target/raw-measurement-corpus`. Its `shasum -a 256` was `da6f912aa83281c8785e3fdc027e8ccac8827267acbaca1cad6245a8aa6dd76c`, matching `gh release view raw-corpus-2026-11-03 --json assets`. All 26 measured files were extracted to `target/raw-measurement-corpus/cc0` and matched their byte counts and SHA-256 values in `ci/raw-corpus/manifest.json`. The files are CC0; the manifest records each source. The local target directory is build storage and may be removed by a clean.

Measurements ran on macOS 27.0.1 (26A434), arm64. The release worker built with `cargo build --offline --locked --release -p fotella-image --features rawler --bin fotella-raw-worker` had SHA-256 `d4061268fcc8764d5cdefb38bc959c72d8f6df4e5be12dcd3e464853738434b7`, size 8,623,168 bytes, modification time 2026-11-03 18:39:11 -0700. It was built before adding the new identity mappings and reservations; those mappings do not change rawler decoding. The release harness invokes Git, so the measurements used the worker's built-in `getrusage` peak RSS and macOS peak physical footprint reporting.

Each file ran five times, sequentially, with `FOTELLA_RAW_WORKER_REPORT_RSS=1 target/release/fotella-raw-worker decode-managed FILE target/raw-measurement-corpus/frame.ftrw 400000000` and `AUTHORIZE` supplied on stdin. Each run included dummy probe and full decode in the same process. Each exit was zero, and the high water is the larger of `FOTELLA_PEAK_RSS_BYTES` and `FOTELLA_PEAK_FOOTPRINT_BYTES`. The exact driver and machine-readable per-run results remain at `target/raw-measurement-corpus/measure.py` and `target/raw-measurement-corpus/measurements.jsonl`; run `python3 target/raw-measurement-corpus/measure.py` to repeat, after rebuilding the worker. The driver overwrites those results. The output frame is removed after each successful run.

The round-3 variance rule is applied per file: `guarded = max + (max - min)` and `required = ceil(1.20 * guarded)`. The fixed reservation for an identity is the largest required value of its own samples. A maximum measured pixel count and source byte count cap the new keys, and only CFA, one-channel, U16 frames are admitted. Different bodies and compression modes inside the caps remain provisional; neither the caps nor five runs establish a universal upper bound.

| File | Runs | Min high water B | Max high water B | Spread B | Guarded B | Geometry | Source B |
|---|---:|---:|---:|---:|---:|---|---:|
| `canon-eos-250d-3387.cr3` | 5 | 246,366,208 | 246,595,584 | 229,376 | 246,824,960 | 6288 x 4056 | 26,886,282 |
| `canon-eos-90d-4650.cr3` | 5 | 276,578,304 | 277,053,440 | 475,136 | 277,528,576 | 7128 x 4732 | 19,512,658 |
| `canon-eos-m50-4656.cr3` | 5 | 235,749,376 | 236,077,056 | 327,680 | 236,404,736 | 6288 x 4056 | 14,851,567 |
| `canon-eos-m6-mark-ii-3714.cr3` | 5 | 286,998,528 | 289,112,064 | 2,113,536 | 291,225,600 | 7128 x 4732 | 31,581,690 |
| `canon-eos-r-4543.cr3` | 5 | 263,569,408 | 263,831,552 | 262,144 | 264,093,696 | 6888 x 4546 | 16,351,073 |
| `canon-eos-r10-5907.cr3` | 5 | 248,397,824 | 249,069,568 | 671,744 | 249,741,312 | 6192 x 4060 | 30,161,242 |
| `canon-eos-r100-7897.cr3` | 5 | 235,618,304 | 238,125,056 | 2,506,752 | 240,631,808 | 6288 x 4056 | 15,714,631 |
| `canon-eos-r5-4692.cr3` | 5 | 196,034,560 | 197,509,120 | 1,474,560 | 198,983,680 | 5248 x 3510 | 17,391,702 |
| `canon-eos-r5-mark-ii-7884.cr3` | 5 | 191,823,872 | 192,167,936 | 344,064 | 192,512,000 | 5376 x 3574 | 7,564,960 |
| `canon-eos-r50-6646.cr3` | 5 | 240,517,120 | 242,483,200 | 1,966,080 | 244,449,280 | 6192 x 4060 | 19,117,932 |
| `canon-eos-r6-4660.cr3` | 5 | 200,802,304 | 202,719,232 | 1,916,928 | 204,636,160 | 5568 x 3708 | 11,205,206 |
| `canon-eos-r6-mark-ii-6403.cr3` | 5 | 126,402,560 | 127,074,304 | 671,744 | 127,746,048 | 3936 x 2612 | 13,503,634 |
| `canon-eos-r7-5635.cr3` | 5 | 284,622,848 | 285,016,064 | 393,216 | 285,409,280 | 7128 x 4732 | 23,704,640 |
| `canon-eos-r8-6587.cr3` | 5 | 238,632,960 | 238,944,256 | 311,296 | 239,255,552 | 6188 x 4120 | 14,606,994 |
| `canon-eos-rebel-sl3-3738.cr3` | 5 | 236,322,816 | 236,732,416 | 409,600 | 237,142,016 | 6288 x 4056 | 15,640,012 |
| `canon-eos-rp-4672.cr3` | 5 | 244,170,752 | 244,367,360 | 196,608 | 244,563,968 | 6384 x 4224 | 15,417,811 |
| `nikon-d850-1835.nef` | 5 | 135,380,992 | 135,593,984 | 212,992 | 135,806,976 | 6216 x 4136 | 23,073,359 |
| `nikon-z-6-3587.nef` | 5 | 92,553,216 | 94,322,688 | 1,769,472 | 96,092,160 | 4548 x 3030 | 13,507,425 |
| `olympus-e-m10-mark-iv-4132.orf` | 5 | 115,113,984 | 115,474,432 | 360,448 | 115,834,880 | 5200 x 3904 | 17,953,274 |
| `om-system-om-1-5283.orf` | 5 | 125,173,760 | 125,468,672 | 294,912 | 125,763,584 | 5220 x 3912 | 21,820,729 |
| `panasonic-dc-gh5-1516.rw2` | 5 | 129,908,736 | 130,252,800 | 344,064 | 130,596,864 | 5264 x 3904 | 24,204,288 |
| `panasonic-dc-gx9-2447.rw2` | 5 | 129,859,584 | 130,138,112 | 278,528 | 130,416,640 | 5264 x 3904 | 23,973,888 |
| `pentax-k-1-mark-ii-7133.pef` | 5 | 95,322,112 | 95,698,944 | 376,832 | 96,075,776 | 4832 x 3238 | 23,970,443 |
| `pentax-k-70-1141.pef` | 5 | 118,292,480 | 119,635,968 | 1,343,488 | 120,979,456 | 6080 x 4064 | 28,663,115 |
| `sony-ilce-7m3-2415.arw` | 5 | 140,410,880 | 142,278,656 | 1,867,776 | 144,146,432 | 6048 x 4024 | 25,631,488 |
| `sony-ilce-7m4-6936.arw` | 5 | 109,576,192 | 111,050,752 | 1,474,560 | 112,525,312 | 4736 x 3132 | 19,636,224 |

| Identity | Highest guarded file | Guarded B | Fixed reservation B | Pixel cap | Source cap B |
|---|---|---:|---:|---:|---:|
| ARW | `sony-ilce-7m3-2415.arw` | 144,146,432 | 172,975,719 | 24,337,152 | 25,631,488 |
| CR3 | `canon-eos-m6-mark-ii-3714.cr3` | 291,225,600 | 349,470,720 | 33,729,696 | 31,581,690 |
| NEF | `nikon-d850-1835.nef` | 135,806,976 | 162,968,372 | 25,709,376 | 23,073,359 |
| ORF | `om-system-om-1-5283.orf` | 125,763,584 | 150,916,301 | 20,420,640 | 21,820,729 |
| PEF | `pentax-k-70-1141.pef` | 120,979,456 | 145,175,348 | 24,709,120 | 28,663,115 |
| RW2 | `panasonic-dc-gh5-1516.rw2` | 130,596,864 | 156,716,237 | 20,550,656 | 24,204,288 |

The existing unknown probe formula is used for the six identities. Across the 130 complete managed-worker runs it exceeded the full-process high water by at least 66,645,225 bytes (`canon-eos-90d-4650.cr3`). CR3 gets a header hint for `ftypcrx `; TIFF-family NEF, ARW, ORF and PEF and RW2 retain the conservative unknown header hint. The worker reports its actual decoder identity after dummy decode. A single dummy-probe run on each of the 26 samples reported the identity matching its extension; five full managed runs per file provided the reservation measurements above.

The committed R5 Mark II sample covers APS-C mode. The measured CR3 samples reach 33,729,696 decoded pixels and 31,581,690 source bytes, so larger files or frames remain refused. CRW and every other rawler identity without a dedicated measured reservation remain refused. Rawler lists 29 extensions, and body support is conditional on rawler's camera tables. Cross-OS peaks, unmeasured compression modes, larger geometries and future worker builds remain unverified.

[codex 2026-11-03]

### Verification and remaining identities

`cargo test --offline --locked -p fotella-image --lib raw:: -- --test-threads=1` exited 0: 25 passed, including six separately named tests that parse recorded probe facts and select the expected reservation, plus the CRW identity refusal and bounds checks. `cargo test --offline --locked -p fotella-image --test raw_worker -- --test-threads=1` exited 0: 12 passed and 6 ignored; the committed CR3 direct and managed paths both passed. The two tests requiring `FOTELLA_RAW_DNG` returned early because it was unset.

`FOTELLA_RAW_CORPUS="$PWD/target/raw-measurement-corpus" cargo test --offline --locked -p fotella-image --test raw_worker measured_reservation_admits_worker_decode -- --ignored --test-threads=1` exited 0: five passed. Each compares the complete pixel payload from direct worker decode with managed admission for one of NEF, ARW, RW2, ORF and PEF. The default recorded-probe tests do not run a worker for those five formats; the external corpus tests supply that evidence.

Rawler 0.8.0 has `FormatHint` values Unknown, CRW, ARI, DCR, DCS, ERF, IIQ, KDC, MEF, MOS, MRW, NRW, QTK, SRW, TFR and X3F without measured reservation mappings. They resolve to Unknown and admission refuses them. No lawful samples for these identities were found in the local prior corpus or the published 2026-11-03 manifest. Rawler's extension list additionally includes ARI, CRM, CRW, DCR, DCS, ERF, IIQ, KDC, MEF, MOS, MRW, NRW, ORI, RAW, RWL, SRW, 3FR, FFF, X3F and QTK without their own measured extension samples here. An extension alone does not determine the worker identity: aliases may resolve to a measured decoder, and their admission remains unverified until tested. Supported extensions can be checked with `rg -A 4 'SUPPORTED_FILES_EXT:' ~/.cargo/registry/src/*/rawler-0.8.0/src/decoders/mod.rs` and actual identity mapping in `crates/fotella-image/src/raw/rawler_adapter.rs`.

[codex 2026-11-03]

### Superseded for CR3, and the evidence's new home

The CR3 reservation and caps above are replaced after this section was written: six full-frame CR3 samples were measured and the CR3 key is now 556,754,535 B, 47,912,000 pixels, 73,484,232 source bytes. The driver and frozen per-run rows now live in `crates/fotella-image/measurements/raw-reservations/`, not under `target/`. See `docs/ledgers/2026-11-03-phase-3-increment-6-image-ledger.md`.

[claude-code 2026-11-03]
