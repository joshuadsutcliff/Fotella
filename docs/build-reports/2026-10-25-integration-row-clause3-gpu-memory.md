# Integration row, clause 3: GPU padding and wgpu object memory measured and charged

Date 2026-10-25. Base HEAD 65fdc3f. Builder: Claude Code (an Opus worker). Device: Apple M4, Metal, wgpu 27.0.1 (wgpu-hal 27.0.4, metal-rs 0.32). No application GPU preview was enabled: `Auto` still chooses the CPU, and the gallery's "runs no GPU kernels until their GPU memory is accounted for" reason is unchanged, though it now describes a closed gap.

> **Superseded by `docs/build-reports/2026-10-25-integration-row-clause3-closeout.md`:** Object memory is now measured and charged at 64 KiB per pipeline; the unmeasured 32 KiB texture object term was removed.

## What was measured

`crates/fotella-gpu/tests/gpu_memory.rs` reads the Metal device's `currentAllocatedSize` through `Device::as_hal::<Metal>()` before and at the peak of each case (staged buffers still mapped), keeps the largest delta over 3 repetitions, and waits on the device between cases. Textures are also held by their own `allocatedSize`; wgpu-hal 27 exposes no raw handle for a buffer, so buffers have only the device-wide delta.

- Buffers of 16 KiB or more: rounded up to 16 KiB, no further term (16,388 B measured 32,768; 1,048,580 measured 1,064,960; 69,918,720 measured 69,926,912).
- Buffers under 16 KiB: suballocated from 128 KiB chunks. A lone one measured 0 or 131,072.
- Mapped at creation without host-write usage (the kernel parameters, LUT curves and LUT parameters): wgpu stages them, doubling the peak (1,048,580 B measured 2,129,920).
- Textures tile to 64 texels with a metadata term up to 1/62 of the padded bytes (1000 x 1000 RGBA8: 4,000,000 B requested, 4,227,072 allocated; 6000 x 4000 RGBA8: 96,000,000 requested, 98,074,624 allocated).
- Whole pixel runs: 96 x 96, 1 kernel: 442,624 requested, 573,440 measured, 704,512 charged. 2560 x 1707: 209,756,416 requested, 209,911,808 measured, 210,042,880 charged. 4000 x 3000: 576,000,256 requested, 576,143,360 measured, 576,274,432 charged.
- A compute pipeline, 16 bind groups with passes, and their submission measured 0 device bytes; they are charged nothing and held to 0 by the test.

## How it enters admission

`fotella_core::backend::GpuOverheadModel` charges each buffer `max(chunk, bytes)` under a granule, else its size rounded to the granule, doubled when staged; `charge` returns `GpuMemory { requested, padding }` and `leased_bytes()` is their sum. `GpuContext::run` and `evaluate_lut` now lease that sum, and `lease_bytes` returns it, so a refusal is the governor's typed `MemoryError::BudgetExceeded`/`ShareExceeded` (requested, active and budget bytes: the lease shape every governor lease uses, not the temporary-disk `required`/`available` shape). `PixelAccelerator::run` still turns it into a string at the trait boundary, as before. `MEASURED_GPU_OVERHEAD` (granule 16 KiB, chunk 128 KiB, tile 64, divisor 32, texture object 32 KiB; each rounded up from what was seen) applies only when the adapter is Metal named "Apple M4". Every other device gets `ESTIMATED_GPU_OVERHEAD` (64 KiB, 256 KiB, 128, 16, 64 KiB), labelled an estimate. Module docs, `GpuMemory`, `AcceleratorRun` and the gallery's GPU memory row now say padding is leased, measured on Apple M4 only.

## Tests

- `measured_gpu_allocation_stays_within_the_charged_estimate_on_metal`: 16 pixel-run, 3 LUT-run, 30 single-buffer, 12 texture cases and one pipeline-and-bind-group case, each measured at or under its charge, and the context's `lease_bytes` equals the held charge. On macOS with no adapter it fails; off macOS it is ignored, with the reason attached. Plant: granule set to 8 KiB, the test failed on 14 single-buffer cases; reverted, green.
- `padding_alone_is_refused_with_a_typed_error` (core, no adapter) and `padding_alone_refuses_a_gpu_run_whose_requested_bytes_fit` (parity): budget = requested bytes exactly; the lease is refused with `BudgetExceeded { requested_bytes: 704512, active_bytes: 0, budget_bytes: 442624 }` and the frame is untouched.

## Gates

- `cargo test --workspace --no-fail-fast`: exit 0 (no variable was set by the builder; the sandbox blocked reading the environment, so check with `printenv | grep FOTELLA`), 616 passed, 0 failed, 5 ignored (baseline 612/0/5; the four new tests above). The Metal tests ran in the builder's shell on the M4.
- `cargo clippy --workspace --all-targets`: exit 0, no Fotella warnings; only the third-party `block v0.1.6` note.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`: exit 0.
- Table: `cargo test -p fotella-gpu --test gpu_memory -- --nocapture`.

## Scope and what remains open

- One device, one driver, one wgpu version. The current object charge is measured on Apple M4 only; no cross-vendor accuracy is claimed. Another Apple GPU is charged the estimate.
- `currentAllocatedSize` counts the process's Metal resources only. Driver-private CPU memory, and pipeline memory outside that counter, are not seen.
- Fotella leases no wgpu texture today. The texture object term is zero in the measured model; other devices use the estimate model. `VideoFrame::wrap_texture` still leases a platform texture's requested bytes only: it is not a wgpu object, and this model was not measured on it.
- The test pins `lease_bytes` to its pixel-run plan; `evaluate_lut` has no public lease figure, so its plan in the test could drift from production unnoticed.
- The 128 KiB small-buffer chunk is charged per buffer, which over-charges many small buffers made together.
