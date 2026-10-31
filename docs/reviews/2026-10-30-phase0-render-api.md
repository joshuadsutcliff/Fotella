# Phase 0.5 V1 export lease API

## Phase 0.6 record-keyed grain identity

The app and gallery should call
`fotella_edit::source_identity(record: &fotella_edit::StackRecord, path: &std::path::Path) -> Option<u64>`
where they currently call `source_fingerprint(path)`. It selects the legacy
path-derived fingerprint for V1, and the content-derived intrinsic fingerprint
for V2 and V3. File access or metadata failures return `None`, matching the
existing fingerprint helpers. Definition: `crates/fotella-edit/src/render.rs`;
crate export: `crates/fotella-edit/src/lib.rs`.

## Phase 0.7a planned V3 rendering

`plan_float_work(&FloatWork, &MemoryGovernor)` and
`execute_plan_with(&StackRecord, &PressureDecision, &mut dyn TileSource, source_id,
&MemoryGovernor, export, &Backends)` now accept V3 records. The planned path
orders V3 geometry as rotate, straighten, then final crop, followed by the
existing canonical non-geometry operations. V1 remains refused by the float
planner; V2 retains its previous operation order. V3 Retouch remains a typed
`NotInRenderVersion` refusal. Focused coverage is in
`crates/fotella-edit/tests/phase0_render_cluster.rs`.

Claude Code can wire `SidecarEdits::export` with these public items:

- Decode through `fotella_image::decode_file_governed(photo, &self.governor) -> Result<(fotella_image::DecodedImage, fotella_core::MemoryLease), fotella_image::ImageError>`.
- Add `fotella_edit::render::LeasedV1Render { pub width: u32, pub height: u32, pub rgba: Vec<u8>, _lease: fotella_core::MemoryLease }`.
- Add `fotella_edit::render::apply_v1_export_governed(stack: &fotella_edit::EditStack, width: u32, height: u32, rgba: &[u8], source_id: u64, governor: &fotella_core::MemoryGovernor) -> Result<LeasedV1Render, fotella_core::MemoryError>`.
- `apply_v1_export_governed` must reserve the V1 renderer's conservative peak before calling frozen `fotella_edit::render::apply`; retain its lease in `LeasedV1Render` until encoding ends. It preserves V1 pixel semantics and refuses when the peak cannot be leased. This selects typed refusal instead of spill.

## Caller behavior

1. Decode before `write_export`. `ImageError::Memory { source }` is a typed refusal: return its message without creating an export path. Return other `ImageError` values as ordinary export errors.
2. Render before `write_export`. `MemoryError::BudgetExceeded { requested_bytes, active_bytes, budget_bytes }` or `ArithmeticOverflow { context }` is a typed refusal: return its message without creating an export path. Return other errors as ordinary export errors.
3. On success, keep the decode lease and `LeasedV1Render` alive through `export_rgba_with_metadata(render.width, render.height, &render.rgba, ...)`; then release them. Existing `write_export` handles destination collisions and removes a newly created empty export directory on failure.

## Evidence

- Current V1 export decodes without a governor, then calls the allocating V1 renderer: `crates/fotella-app/src/edits.rs:437-441`.
- The governed decoder acquires before decode and returns the lease with RGBA pixels: `crates/fotella-image/src/decode.rs:98-109,137-150`.
- The public `render` module exposes `apply`, which clones the full input buffer: `crates/fotella-edit/src/lib.rs:41-49,63-67`; `crates/fotella-edit/src/render.rs:98-120`.
- Existing refusal types are `ImageError::Memory` and `MemoryError::{BudgetExceeded, ArithmeticOverflow}`: `crates/fotella-image/src/error.rs:70-78`; `crates/fotella-core/src/memory.rs:39-49`.
- `write_export` creates the directory before invoking its writer: `crates/fotella-app/src/edits.rs:546-564`; do both governed steps first.
