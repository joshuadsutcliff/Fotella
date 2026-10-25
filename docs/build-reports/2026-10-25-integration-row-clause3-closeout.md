# Integration row clause 3 close-out: object memory measured and charged

Date: 2026-10-25. Builder: Claude Code (Opus 5.5). Base: b9ccf3c. Closes the four findings in `docs/reviews/2026-10-25-integration-row-clause3-verification.md`.

## Object memory: measured and charged (finding 1)

Path taken: measure it and charge it. wgpu 27.0.1 has no `as_hal` on pipelines, bind groups or layouts, and wgpu-hal 27.0.4 keeps the Metal pipeline state private (`metal/mod.rs:872-879`, no accessor). So `tests/gpu_memory.rs` now builds each production shader (`PIXEL_SHADER`, `display_lut::SHADER`, both made `pub` for this) on the same Metal device the way wgpu-hal does (`metal/device.rs:123-246, 1390-1466`: naga MSL with restricted bounds checks, a library, a compute pipeline state), before wgpu opens the device so the shader pool is cold. It reads each pipeline's own `allocatedSize` and the device delta around the build. Test-only dependency: `metal = "=0.32.0"` (macOS dev-dependency, the version wgpu-hal already resolves); `Cargo.lock` gains one dependency edge and no package.
Native readings on Apple M4, 3 builds each: pixel pipeline own 724 bytes, LUT pipeline own 1022 bytes; device delta 65536 on the first build in the process (a pool opening, matching the verifier's Objective-C control) and 0 after; `MTLLibrary` does not answer `allocatedSize`. A wgpu pipeline, its layout and 16 dispatched bind groups moved the device counter by 0.
Bind group layouts are CPU-side lists (`metal/mod.rs:588-591`, `metal/device.rs:641-650`). A bind group creates a Metal buffer only for binding arrays (`metal/device.rs:875-886`); Fotella's layouts have none, so its bind groups are CPU structs (`metal/device.rs:946-1011`). Shader modules hold naga IR only (`metal/mod.rs:805-808`); the library lives in the pipeline.
Allowances, measured model: pipeline 64 KiB (covers the pool opening and both own sizes), bind group layout 0, bind group 0. Estimate model: pipeline 128 KiB; layout, bind group and texture object 64 KiB each, because the measured zeros rest on Metal-specific facts.
Charging: new `GpuObjects` and `GpuOverheadModel::objects_charge`; `charge(buffers, objects)` adds the allowance to `padding_estimate_bytes`, so it goes through the existing lease. A pixel run is charged 1 pipeline, 1 layout and one bind group per kernel. A LUT run is charged 1 of each. Judgment call: pipelines are built once in `GpuContext::new`, which has no governor, so each run is charged the pipeline it dispatches on. That covers the pipeline while a run holds it, not while the context sits idle.
Wording in `fotella-gpu` docs, `GpuMemory`, `GpuOverheadModel`, `AcceleratorRun` and the gallery row now says the charge covers every reading taken on the fixture set, device memory only. It no longer claims an upper bound.

## Adapter scope, LUT path, texture term (findings 2 to 4)

New tests: `overhead_scope::only_the_measured_adapter_is_charged_and_labelled_measured` builds `wgpu::AdapterInfo` directly. "Apple M4" on Metal gets the measured model and label. "Apple M4 Pro", "Apple M3" and an AMD name on Metal, and "Apple M4" on Vulkan or GL, all get the estimate and an "an estimate:" label. `overhead_scope::the_estimate_charges_at_least_the_measured_figures` holds the at-least-doubled rule. `parity::the_display_lut_leases_its_charge_on_the_real_path` drives `evaluate_lut` and asserts the governor peak equals frame plus requested plus charge. With a budget that fits frame plus requested bytes it asserts the typed refusal of the full charge and no dispatch. `gpu_memory` also drives `evaluate_lut` at 96, 768 and 2560 x 1707 and asserts its requested bytes, charge and peak equal the measured fixture's.
Texture term: `texture_object_bytes` dropped from 32 KiB to 0 in the measured model. A texture's own `allocatedSize` equalled the device delta in 11 of 12 cases (17 x 3: own 512, delta 0), so no per-texture memory sits outside it, and the padded model alone covers all 12. Tightest cases are exact: 96 x 96 RGBA8 81920 measured, 81920 charged; 256 x 256 RGBA8 278528 and 278528.
Regression plants, each reverted after its run (log `target/clause3-close/plants.log`). Dropping the "Apple M4" name check fails `overhead_scope`. Leasing only requested bytes in `evaluate_lut` fails `parity` and `gpu_memory`. Dropping the LUT object charge fails `gpu_memory`. A 16 KiB pipeline allowance fails `gpu_memory` on the 65536-byte pool opening.

## Open items

- `VideoFrame::wrap_texture` leases only its requested bytes. It has test callers only, and it stays out of this row.
- The native pipeline is built with naga MSL at language 2.4 and without wgpu-hal's buffer-mutability hints, so its bytes approximate wgpu's pipeline rather than read it. The 64x margin over own size absorbs that.
- `MTLLibrary` bytes are visible only through the device delta. CPU memory the driver allocates is not modelled. Command buffers are not charged (measured delta 0).

## Gates (host run, sandbox off, no env vars; the Metal tests ran on Apple M4)

- `cargo test --workspace --no-fail-fast`: exit 0, 619 passed, 0 failed, 5 ignored over 71 binaries (baseline 616/0/5; the 3 new tests). `gpu_memory` and `parity` re-run after the clippy fix: 1 and 8 passed, printing `device: Apple M4 (Metal)`.
- `cargo clippy --workspace --all-targets`: exit 0, zero Fotella warnings (one `clone_on_copy` in the new test code fixed). The only notice is the third-party `block` future-incompat note.
- `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs`: exit 0.
- The sandbox has no Metal adapter, so the host command is `cargo test --workspace --no-fail-fast` from the repo root, outside the sandbox.
