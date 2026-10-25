CLAUSE 3 MET: PARTIAL
Buffer padding is measured and charged at admission on the fixture set, while the zero-byte object claim does not establish a bound on pipeline memory and device-selection regressions escape the exercised tests.

Date: 2026-10-25. Independent verifier: Codex. HEAD: b9ccf3cd42055f21e38bcf1450b976adf59dde70. Commands below run from the repo root; evidence reads take under 30 seconds.
The claim tested: GPU padding and wgpu object memory are measured and charged inside the governor estimate before application GPU preview is enabled.
Sandbox measurement failed with no Metal adapter; the authorized host run reached Apple M4 and passed. Full workspace and release timing suites were not rerun.

Measured allocation table: `cargo test -p fotella-gpu --test gpu_memory -- --nocapture` passed, with 16 pixel runs, 3 LUT runs, 30 buffers, 12 textures and one object case, over three repetitions each.
Evidence: `cat target/clause3-verification/baseline-memory.log` and `cat target/clause3-verification/restored-memory.log` reproduce the recorded tables and passing assertions.
All quoted builder figures matched. Requested / measured / charged bytes:
| Fixture | Requested | Measured | Charged |
| --- | ---: | ---: | ---: |
| Pixel 96 x 96, 1 kernel | 442624 | 573440 | 704512 |
| Pixel 2560 x 1707, 1 kernel | 209756416 | 209911808 | 210042880 |
| Pixel 4000 x 3000, 1 kernel | 576000256 | 576143360 | 576274432 |
| LUT 96 x 96 | 418048 | 622592 | 753664 |
| Upload buffer | 16388 | 32768 | 32768 |
| Upload buffer | 1048580 | 1064960 | 1064960 |
| Upload buffer | 69918720 | 69926912 | 69926912 |
| Staged uniform | 1048580 | 2129920 | 2129920 |
| Texture 1000 x 1000 RGBA8 | 4000000 | 4227072 | 4358144 |
| Texture 6000 x 4000 RGBA8 | 96000000 | 98074624 | 100106240 |
| Pipeline and 16 dispatched bind groups | 0 | 0 | 0 |
Per-term judgment: 16 KiB granule and 128 KiB chunk have direct measured support; small uploads measured 131072, small storage buffers 0. Staged doubling is observed on the large uniforms. Evidence: baseline table above.
The 64-texel tile and divisor 32 form a conservative fit, without separately measuring each physical term; RGBA32Float 96 x 96 owns 163840 while the padded model starts at 262144. Granule rounding also contributes to texture deltas.
The 32 KiB texture-object allowance has no isolated measured justification: every texture case still passes after subtracting it. It is extra headroom; intent to tune a test cannot be inferred. Verify: `python3 target/clause3-verification/texture-terms.py`.

Admission trace: `pixel_buffers` -> `GpuContext::charge` -> `GpuOverheadModel::charge` -> `GpuMemory::leased_bytes` (requested + padding) -> `run`'s `try_acquire(Gpu, leased)` before buffer creation. `evaluate_lut` uses the same charge and leases it before creating its six buffers.
`MemoryGovernor::try_acquire_with_share` calls `admit`, which compares the full bytes against active/budget totals and increments GPU accounting. Verify: `sed -n '245,255p;353,380p' crates/fotella-gpu/src/lib.rs; sed -n '150,177p' crates/fotella-gpu/src/display_lut.rs; sed -n '273,287p;394,438p' crates/fotella-core/src/memory.rs`.
The padding-only parity test passed before and after probes. Its 442624-byte budget refuses the 704512-byte request; core's typed-error test also passed. Verify: `cat target/clause3-verification/baseline-padding.log; cargo test -p fotella-core backend::tests:: -- --nocapture` (5 passed).

Three production plants touched only `crates/fotella-gpu/src/lib.rs`; each compiled, executed its test, then restored the original bytes in `finally`. Recorded commands, replacements and hashes: `cat target/clause3-verification/probes.py target/clause3-verification/hashes.json`.
Baseline B = Git blob `1b7334fb1b9545ce8bf5fdc9fbfe8a26faca6538`; S = SHA-256 `e86a62d4a4d6433c00fb40f6065332c62b79b5a9aac41ba3ad6289d80a2854ff`.
| Plant | Observed outcome | Before / after Git blob; SHA-256 |
| --- | --- | --- |
| Lease requested bytes while retaining the full report/lease prediction | gpu_memory passes; padding-only parity fails at parity.rs:175, `unwrap_err()` receives `Ok(AcceleratorRun { requested_bytes: 442624, padding_estimate_bytes: 261888, dispatches: 1 })` | B / B; S / S |
| Lower measured granule to 8 KiB | gpu_memory fails at gpu_memory.rs:371 on 14 allocation undercharges; e.g. upload 16388 measures 32768, charged 24576 | B / B; S / S |
| Remove the Apple M4 name restriction, selecting measured values for every Metal adapter | gpu_memory and all 7 parity tests pass; another Metal device would receive the measured label. No real second device was tested | B / B; S / S |
Planted Git blobs / SHA-256 respectively: admission `fb792fec036a7a852d564521ad07447c92e65049` / `03200835ffe3687d8cde829d50554381a55294432096bd93404e8ecf2ed03bdc`; granule `e1a71d602f9761dd584f926ad598ad2822747e91` / `2ebdd8f8d0804cbf411e0629907ba5d9429ea968e5a6445a3fc28b852fbac5f5`; device `0c094f1318a652fb8d158671c0ab6802207581b8` / `e98b1c62e605f2719e42bb793a4eb4083c11540182cbef8e26f49418fca539be`.
Verify failures and green scope probe: `rg -n 'test result:|unwrap_err|exceeds the charged' target/clause3-verification/admission-*.log target/clause3-verification/granule-memory.log target/clause3-verification/device-gpu-tests.log`.
Restored gpu_memory: 1 passed; parity: 7 passed. Verify `rg 'test result:' target/clause3-verification/restored-*.log`. `git hash-object crates/fotella-gpu/src/lib.rs; shasum -a 256 crates/fotella-gpu/src/lib.rs` match B/S; `git diff --quiet HEAD -- crates` exits 0; `rg CLAUSE3_VERIFY_PLANT crates` exits 1.

High: the zero assertion proves only a sampled, nonpositive net change in `currentAllocatedSize` for this warmed sequence. Shader-module and storage creation precede its baseline, and CPU allocations are outside the check. Total wgpu pipeline/bind-group/submission memory remains unverified.
Native Metal control on the same M4: a pipeline reports `allocatedSize=102`; device delta is 65536 on first creation and 0 on the next two while each pipeline still owns 102 bytes. The counter sees some cold allocation, while cached deltas can hide nonzero object memory. Verify on the host: `target/clause3-verification/pipeline-probe`; recorded source/output: `cat target/clause3-verification/pipeline-probe.m target/clause3-verification/pipeline-probe.log`.
Official [pipeline docs](https://developer.apple.com/documentation/metal/mtlcomputepipelinestate) inherit [MTLAllocation](https://developer.apple.com/documentation/metal/mtlallocation), whose `allocatedSize` is available. The installed SDK agrees: `rg -n 'MTLAllocation|allocatedSize' /Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/Metal.framework/Headers/MTLComputePipeline.h /Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/Metal.framework/Headers/MTLAllocation.h`.
Pinned upstream wgpu-hal 27.0.4 calls `new_compute_pipeline_state`; it increments an object count, without exposing a pipeline byte count here. Verify: `sed -n '1439,1464p' /Users/josh/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wgpu-hal-27.0.4/src/metal/device.rs`. Native control establishes the counter limitation; exact wgpu pipeline-owned bytes remain unverified.
Medium: adapter-scope regressions escape these tests, as plant 3 shows. LUT allocation fixtures duplicate production buffer plans without checking the actual LUT admission path, consistent with the builder's open item. Verify: `sed -n '90,107p;350,373p' crates/fotella-gpu/tests/gpu_memory.rs`.
`VideoFrame::wrap_texture` still leases only `texture.requested_bytes`. Its existing fixture passes and asserts 3110400 GPU bytes. Verify: `sed -n '349,365p' crates/fotella-video/src/frame.rs; cargo test -p fotella-video --test frame_contract textures_lease_their_bytes_and_unsupported_captures_say_why -- --nocapture` (1 passed).
Scope judgment: external video texture overhead needs separate measurement before a whole-application GPU budget claim; this path has only test callers today and does not enable application photo preview. Verify: `rg -n 'wrap_texture\(' crates`.

Preview check: HEAD changes only gallery memory-row wording; backend selection and display verdict code are unchanged. The application still constructs `Backends { gpu: Err(&no_gpu), cost: NO_COST_MODEL }`. Verify: `git diff HEAD^ HEAD -- crates/fotella-ui/src/gallery.rs crates/fotella-app crates/fotella-ui/src/display.rs; sed -n '2347,2390p' crates/fotella-ui/src/gallery.rs`.
`cargo test -p fotella-ui --test backend_report -- --nocapture` passed both tests on Metal: Automatic dispatched nothing, predicted CPU 0.05 ms/GPU 9.20 ms for the three-kernel fixture; display stayed CPU to sRGB with the compositor-unmeasured reason. These are executor acceptance fixtures; no live application preview was enabled.
Cost-model arithmetic predicts CPU wins at square edges 16,96,256,512,768,2048,2560 for 1 and 8 kernels, including 2560 x 2560: 43.353/44.428 ms at 8 kernels. This is a prediction, with no new timing measurement. Verify constants/formula: `sed -n '129,142p' crates/fotella-gpu/src/lib.rs; sed -n '488,503p' crates/fotella-core/src/backend.rs`.
Wording judgment: module docs, GpuMemory, AcceleratorRun and gallery correctly restrict measured provenance to one Apple M4 and label other devices estimates. Their blanket object-memory/upper-bound language exceeds the fixture counter's demonstrated scope; the 32 KiB object term is unisolated headroom. Verify: `sed -n '1,73p' crates/fotella-gpu/src/lib.rs; sed -n '154,168p' crates/fotella-core/src/backend.rs; sed -n '78,93p' crates/fotella-image/src/accel.rs; sed -n '1249,1258p' crates/fotella-ui/src/gallery.rs`.
Pressure-Test lenses: correctness has the object-counter gap; maintainability has missing scope/LUT admission assertions; performance conservatively charges a full chunk per small buffer; missing-adapter failure is explicit. No new security issue was found in this bounded review. Broad driver/CPU-memory safety remains unverified.
Final tree: tracked diff empty, the three original untracked bootstraps preserved, and this report is the sole added review. Ignored verification artifacts remain under `target/clause3-verification/`. No commit, push, branch or rebase. Verify: `git status --short; git diff --stat; git diff --quiet HEAD; wc -l docs/reviews/2026-10-25-integration-row-clause3-verification.md`.

## Re-verification after 0f33f0e
CLAUSE 3 MET: PARTIAL
All four original findings are closed, but the earlier clause 3 build report still carries superseded upper-bound and measured-texture claims.

Native Apple M4 readings: pixel pipeline `allocatedSize` 724 bytes with a 65,536-byte cold device delta; LUT pipeline 1,022 bytes with zero later delta. The 65,536-byte pipeline allowance covers both own sizes and the observed pool opening.
Pinned wgpu-hal 27.0.4 stores a bind group layout as an `Arc` of entries and Fotella's non-array bind groups as CPU vectors of existing resource references. Only `layout.count.is_some()` creates a Metal argument buffer. Zero device-memory charge is justified for these layouts and groups; CPU allocation stays outside the stated model.
Object-admission plant: report the object allowance while leasing the buffer-only charge. Git blob `b5bac7decb955de02bbd3f7d95e28553125bc281`, SHA-256 `8bec8f0bec651ebc228fc20d29b9147e3f7714105967aa70bfd0044e807f25b9`; `parity::the_display_lut_leases_its_charge_on_the_real_path` failed on peak 790,528 versus 856,064.
LUT requested-only plant: Git blob `bd35ffaa9277a4a34c2b0063644dbfa6b9561d19`, SHA-256 `4910954cdc13bfb1997afa8d82dd8368494f59e0b296e0b29520d5f1a38c3369`; the same parity test failed on peak 454,912 versus 856,064.
Finding 1, object memory: CLOSED. Native readings cover the production shaders, and the pinned backend supports zero Metal allocation for Fotella's layouts and bind groups.
Finding 2, admission: CLOSED. `objects_charge` enters `padding_estimate_bytes`, `leased_bytes`, and `try_acquire`; the object-admission plant was detected.
Finding 3, adapter scope: CLOSED. Removing the Apple M4 name gate makes `overhead_scope::only_the_measured_adapter_is_charged_and_labelled_measured` fail on Apple M4 Pro.
Finding 4, LUT fixtures: CLOSED. `gpu_memory` drives `evaluate_lut`; the real-path parity test asserts its lease and detects requested-only leasing.
The measured texture object term is zero. The tightest cases remain covered exactly: 96 x 96 RGBA8 is 81,920 measured and charged; 256 x 256 RGBA8 is 278,528 measured and charged.
`metal = 0.32.0` is a macOS-only dev-dependency. `Cargo.lock` adds only the existing package's dependency edge, and the two public WGSL constants are the exact test inputs; no wider production surface changed.
Remaining hole: `docs/build-reports/2026-10-25-integration-row-clause3-gpu-memory.md:34,36` still calls the old figures an upper bound and the removed 32 KiB texture term measured. Current code, comments, UI wording and the close-out report scope measured labels to Apple M4.
Host gates: `gpu_memory` passed with the readings above; restored `overhead_scope` passed 2/2 and the targeted LUT parity test passed; `cargo test --workspace --no-fail-fast` passed 619, failed 0, ignored 5 across 624 tests.
Both planted files restored to Git blobs `492c96df7802fbb2207b7ade0a21e86e7c56e841` and `c3de52e5da902a88a547907667ea81f56548f75f`.

## Final verdict after 39ac329
CLAUSE 3 MET: YES
The superseded banner names the close-out report, the measured texture object term is zero with the estimate model retained elsewhere, and no object-memory upper-bound claim remains.
Hermes verified the wording correction in `39ac329`.
