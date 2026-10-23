# Increment 6 float dispatch, 2026-10-21

## Result

Render version 2 dispatches all 25 `Op` variants to float kernels in canonical order. The acceptance test now compares three complete render-v2 stacks against direct calls to the same float operation kernels. Geometry, retouch mapping, grain seeding and text rasterization are included.

Render version 1 still uses the frozen byte path. Its 30-case SHA-256 corpus passed without changes to the test or golden files.

## Acceptance measurements

The fixture declares absolute tolerance `1e-6` and relative tolerance `1e-5`. Each result below is the maximum over every RGBA channel in the rendered image.

| Case | Maximum absolute delta | Maximum relative delta |
| --- | ---: | ---: |
| `full_stack_canonical` | `0.0` | `0.0` |
| `full_stack_cw180_wide_crop` | `0.0` | `0.0` |
| `full_stack_cw270_tall_crop` | `0.0` | `0.0` |

Rotate and crop permutations compare exactly. Every render prefix compares alpha bit for bit with its direct-kernel reference. Non-geometry, non-text kernels also keep their input alpha bits unchanged. Text is checked separately and may only raise alpha.

## Rejection and version isolation

Contrast and rotate now render through their float kernels on v2 records. The obsolete rejection assertions were replaced with direct-kernel equality checks.

Every current `Op` is ported. A synthetic version-scoped entry named `synthetic_unported` exercises the shared v2 preflight and asserts `EditError::NotInRenderVersion { version: 2 }`. The preflight runs before source decoding or mutation. V1 records still return `Rendered::Byte`, v2 records return `Rendered::Float`, and the v1 SHA-256 corpus proves the byte path stayed isolated.

## Retouch rejection fix

`float::composite::retouch_patch` now returns `Result<(), LinearImageError>`. It validates target, source, radius, feather and opacity before touching pixels. Any non-finite value returns `LinearImageError::NonFiniteParameter`; unit cases verify that the image remains bit-identical. Finite zero radius, zero opacity and a wholly off-image target remain successful no-ops.

The other float modules already reject non-finite parameters before mutation. `composite_text` is the documented exception because its public signature returns `()` and its input is a rasterized `TextLayer`, not a user numeric operation. Empty, malformed or off-canvas layers mean an empty draw under that compositor contract, so there is no rejection result to propagate.

## Verification

| Check | Result |
| --- | --- |
| `cargo test -p fotella-image float:: -- --nocapture` | 53 passed, 0 failed |
| `cargo test -p fotella-edit --test render_version -- --nocapture` | 9 passed, 0 failed |
| `cargo test -p fotella-edit --test increment6_safety -- --nocapture` | 6 passed, 0 failed, 0 ignored |
| `cargo test -p fotella-edit` | Passed, including the synthetic rejection fixture |
| `cargo test --workspace --no-fail-fast` | 53 targets, 486 passed, 0 failed, 2 ignored |
| `cargo clippy --workspace --all-targets` | Passed with the existing `block v0.1.6` future-compatibility warning |
| `rustfmt --check` and `git diff --check` | Passed |

The first workspace run saw a transient `ENOENT` in `garbage_raw_is_a_decode_error_at_worker_boundary`. That target passed when rerun alone, then the complete workspace rerun passed with the tally above.

## Verifier follow-up

The crop rejection path could overflow while building `DimensionMismatch.actual` for extreme `u32` coordinates. Saturating `usize` addition and multiplication now keep the error constructible for every input while preserving the existing bounds check and error type. The float module documentation now names `straighten` as an alpha-bit-identity exception because it resamples and interpolates alpha with colour; behavior is unchanged.

| Command | Result |
| --- | --- |
| `cargo test -p fotella-edit --test increment6_float_reference` | 23 passed, 0 failed, 1 ignored, 0 measured, 0 filtered out |
| `cargo test --workspace` | 509 passed, 0 failed, 3 ignored; all targets and doc tests passed |
| `cargo clippy --workspace --all-targets` | Passed; 2 `chunks_exact_to_as_chunks` warnings in the verifier test and the existing `block v0.1.6` future-compatibility warning |

The ignored verifier case remains ignored because `NotInRenderVersion` is unreachable through the public API while every `Op` variant has a float kernel.
