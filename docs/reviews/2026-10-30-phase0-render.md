# Phase 0 render cluster report

Date: 2026-10-30  
Signature: [codex 2026-10-30]

## Wave four: 0.7a handoff, encoder contracts differ

The Phase 0 case remains red. The original work order says: “Reopen a migrated crop-and-straighten edit and confirm the versioned operation order and final frame remain stable” (`Areas/Work/Projects/Fotella/Decisions/2026-10-30-Phase-0-Work-Order.md:23` in the vault). Row 0.7a in the render case file states: “Both paths use rotate, straighten, then final crop; dimensions and bytes match, and all four final-crop corner pixels are opaque.” (`docs/reviews/2026-10-30-phase0-render-cases.md:11`). This pass hands the cross-encoder byte-equality assertion back to its app-test owner. Row 0.4 already compares preview and export with edited RGB mean absolute error <= 4.0 and an unedited positive control >= 12.0 (`crates/fotella-app/tests/phase0_integrity_e2e.rs:558-612`).

The two encoders have distinct documented contracts. `LinearImage::to_srgb8` clamps linear channels, applies the direct sRGB transfer and rounds at `crates/fotella-image/src/linear.rs:133-150,336-350`. Export uses the ICC transform from working space at `crates/fotella-export/src/lib.rs:715-720,831-844`, then clamps encoded channels and rounds at `crates/fotella-export/src/lib.rs:1145-1156`. The working profile and output profile use sRGB primaries (`crates/fotella-image/src/colour.rs:165-170,254-261`); the transform uses relative colorimetric intent and extended-range curves (`colour.rs:177-187`). Export is authoritative for exported file bytes, while `to_srgb8` describes the app preview and thumbnail bytes (`linear.rs:336`; `crates/fotella-ui/src/gallery.rs:6346`; `crates/fotella-app/src/raw.rs:273`).

A temporary probe at the preview encoder measured the failing pixel. `FOTELLA_WAVE4_PROBE=1 cargo test -p fotella-app --test phase0_integrity_e2e crop_straighten_reopens -- --nocapture` reported linear RGBA `[0.25616527, 0.040743954, 0.10224173, 1.0]`, direct encoded RGB `[0.5431396, 0.22304308, 0.35294116]`, and ICC encoded RGB `[0.5431349, 0.22303519, 0.3529346]`. The red results straddle 138.5/255. That run reported 0 passed, 1 failed, 15 filtered, with preview 139 and export 138 at byte 564, pixel (21, 4), channel 0. The probe was removed.

An experimental preview replacement using the frozen ICC transform passed `cargo test -p fotella-app --test phase0_integrity_e2e crop_straighten_reopens`: 1 passed, 0 failed, 15 filtered. It failed the existing direct-transfer reference contract: `cargo test -p fotella-image --test linear` reported 6 passed, 1 failed, with 32 mismatches of 12,288 channels at -2 stops against its unchanged 0.1% limit (`crates/fotella-image/tests/linear.rs:64-120`). The experiment was removed, preserving the preview contract and frozen V1/V2 export pixels. A repository search for the probe name, the experimental regression name, and the experimental transform error string returned no matches. No public API changed.

**Exact handoff to the app-test owner:** in `crop_straighten_reopens_with_final_crop`, render the migrated record through the same planned preview before saving/reopening and capture dimensions plus the entire preview RGBA vector. Save it, export once and retain the decoded export dimensions and full RGBA vector. Reopen using the fresh store, render the preview again and export again to a distinct output path. Assert pre-reopen preview dimensions and bytes equal reopened preview dimensions and bytes, and pre-reopen export dimensions and bytes equal reopened export dimensions and bytes. Retain the record equality, versioned rotate/straighten/final-crop order checks, final-frame dimensions, shrink check, and four opaque-corner checks for both preview and export. Remove only the invalid comparison between independently encoded preview and export vectors; use no tolerance. The existing row 0.4 test remains the cross-path color comparison. This handoff has not been applied or verified in the app-owned test.

After restoring the production encoder, `cargo test -p fotella-app --test phase0_integrity_e2e crop_straighten_reopens` reported 0 passed, 1 failed, 15 filtered, with the same byte 564 mismatch. Independent verification: `cargo test -p fotella-image --test linear` reported 6 passed, 0 failed, 0 ignored, 0 filtered; `cargo test -p fotella-edit --test render_version` reported 9 passed, 0 failed, 0 ignored, 0 filtered; and the unchanged app case reported 0 passed, 1 failed, 15 filtered. The first post-edit `cargo build --workspace` succeeded with `Finished dev profile [unoptimized + debuginfo] target(s) in 0.17s`; it emitted two app dead-code warnings and a `block v0.1.6` future-incompatibility notice. The final build ran after this report update.

[codex 2026-10-30]

Quota readings at 2026-10-30 15:39:40 MDT and 15:46:35 MDT were five-hour 27% and seven-day 35%. Two code workers ran concurrently before this sequential verifier. The wave used 3 total spawns, at most 2 concurrent, no top-tier worker, and no nested spawns. No git command ran.

## Wave three verdicts

### 0.7a: PLANNED RENDER PASS

`planned_float_ops` accepts V3, rejects V1 from the float path, and keeps V2's existing operation sequence. V3 rejects Retouch with a typed `NotInRenderVersion`; supported geometry is ordered rotate, straighten, final crop. Evidence: `crates/fotella-edit/src/render.rs:1561-1577,1579-1603`. The planned path uses the selected operations to produce the memory plan at `render.rs:1611-1636`, then executes geometry in that order at `render.rs:1771-1788`.

`cargo test -p fotella-edit --test phase0_render_cluster`: 6 passed, 0 failed. `planned_v3_render_executes_straighten_before_final_crop` compares planned output with the V3 renderer. The migration/reopen case also checks that V2 retains crop-before-straighten, V3 migration is idempotent, serialized V3 reopens byte-identically, and final crop corners are opaque: `crates/fotella-edit/tests/phase0_render_cluster.rs:95-197`.

`cargo test -p fotella-edit --test render_version`: 9 passed, 0 failed. Frozen V1 golden output and V2 version behavior remain covered, including `render_v1_goldens_remain_byte_exact` and the V2 kernel cases.

The app-level `crop_straighten_reopens_with_final_crop` preview/export case remains pending in `crates/fotella-app/tests/phase0_integrity_e2e.rs`; this pass did not edit app or UI files.

### 0.6: SELECTOR PASS, CALL-SITE INTEGRATION PENDING

The public signature is `source_identity(record: &StackRecord, path: &Path) -> Option<u64>`. It selects the unchanged path-derived fingerprint for V1 and content-derived intrinsic fingerprint for V2/V3: `crates/fotella-edit/src/render.rs:118-129`. The crate exports it at `crates/fotella-edit/src/lib.rs:63-67`. The fingerprint reads file contents in 64 KiB chunks at `render.rs:89-115`.

`cargo test -p fotella-edit --test phase0_render_cluster`: 6 passed, 0 failed. `record_keyed_source_identity_preserves_v1_and_moves_v2_v3` confirms the selector changes after moving a V1 path and stays stable for V2/V3 with the same bytes: `crates/fotella-edit/tests/phase0_render_cluster.rs:65-92`.

The app export and gallery preview call sites still need to use this selector. The corresponding app-level move and frozen V1 grain tests remain pending. The exact API is documented in `docs/reviews/2026-10-30-phase0-render-api.md` and the changed case shape is recorded in `docs/reviews/2026-10-30-phase0-render-cases.md`.

### 0.4 RAF: DEVELOP PASS, VISUAL QUALITY UNVERIFIED

RAW develop now accepts supported 6x6 CFA layouts and applies a 5x5 same-colour mean for the missing channels. It retains the sensor's native sample for its own channel and clips neighborhood reads to the frame: `crates/fotella-image/src/raw/develop.rs:666-706,805-845`. The persisted recipe names this method `xtrans_mean_5x5` at `raw/develop.rs:1106-1120`. The test exercises recipe round-trip and tiled equivalence across all eight orientations at `raw/develop.rs:1611-1645`.

`cargo test -p fotella-image --lib raw::develop::tests`: 11 passed, 0 failed, 107 filtered out, including `xtrans_develop_round_trips_and_matches_tiled_at_all_orientations`.

Real fixture evidence provided for this pass:

- RAF reopen/export command: `cargo test -p fotella-app --test phase0_integrity_e2e row_0_4_raf_edit_restart_reopen_v2_editable_and_export -- --nocapture`. Result: 1 passed, 0 failed, 11 filtered, 109.36s; export dimensions 6384 x 4182.
- Pixel check command: `cargo test -p fotella-app --test phase0_integrity_e2e row_0_4_preview_to_export -- --nocapture`. Result: 1 passed, 0 failed, 11 filtered, 253.16s. CR2 preview/export MAE 1.328, control 30.084; DNG 1.147, control 27.821; RAF 0.981, control 36.272. The unchanged bars are edited MAE <=4 and control MAE >=12.

X-Trans visual quality against a reference demosaic is unverified. These fixture checks establish reopen/export behavior and the existing pixel thresholds.

## Other current checks

`cargo test -p fotella-ui restore_ --lib`: 3 passed, 0 failed, 0 ignored, 156 filtered out. This is current UI-owned local coverage, not new work in this pass.

`cargo fmt --all -- --check` failed because rustfmt reports extensive differences in unrelated app, workspace, and other pre-existing edit/image crate files. The package checks `cargo fmt --manifest-path crates/fotella-edit/Cargo.toml -- --check` and `cargo fmt --manifest-path crates/fotella-image/Cargo.toml -- --check` also fail on those unrelated files. No broad formatting was applied. Scoped check `rustfmt --check crates/fotella-edit/src/render.rs crates/fotella-edit/src/lib.rs crates/fotella-edit/src/version.rs crates/fotella-edit/tests/phase0_render_cluster.rs crates/fotella-edit/tests/render_version.rs crates/fotella-image/src/raw/develop.rs` passed. No current wave file needed formatting.

`cargo build --workspace` completed successfully after the case-file edit and before this report edit. Cargo reported `Finished dev profile [unoptimized + debuginfo] target(s) in 28.17s`. It emitted warnings in app-owned code for an unused import and unused/dead functions, plus a future-incompatibility notice for `block v0.1.6`. The required post-report build is run after this report write.

## Current phase limits

The three render-side wave items are covered locally, and RAF passes the supplied integration fixtures. The app and gallery still need to wire `source_identity`. The planned V3 path still needs its app reopen/preview/export case. X-Trans output has no comparison against a reference demosaic. Phase 0 remains incomplete; the persistence report tracks the remaining integration cases and 0.8 restore assertions.
