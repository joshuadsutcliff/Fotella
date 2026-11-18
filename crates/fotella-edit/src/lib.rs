//! `fotella-edit`: the non-destructive edit model.
//!
//! This is iteration 3's second deliverable from the ratified design
//! (`docs/2026-10-15-Ratified-Design-and-Build-Plan.md`, sections 6 and 10):
//! the non-destructive operation list that legacy sidecar edits round-trip into.
//!
//! The four pieces:
//!
//! 1. [`op`]: geometry, tone, colour, and effect operations modelled as *data*
//!    with local bounds. Nothing here touches a pixel; the stack is a
//!    description of an edit, so it can drive a full render, a thumbnail or a
//!    preview, and is undone by discarding a record rather than by inverse
//!    maths.
//! 2. [`record`]: the [`EditStack`](record::EditStack) holding at most one op
//!    per kind, the [`Applied`](record::Applied) record that captures what was
//!    applied and the original value it replaced, and a durable undo journal so
//!    undo survives an app restart (round-4 decision 1), so undo is lossless.
//! 3. [`sidecar`]: the durability path. It round-trips the stack *and its undo
//!    journal* through the lossless legacy sidecar writer in `fotella-catalog`,
//!    writing fotella's edits beside the legacy app's own keys without disturbing
//!    them, the edit state under `[fotella.edit:<file>]` and the journal under
//!    `[fotella.undo:<file>]`.
//! 4. [`render`]: [`apply`](render::apply), the one place the pure-data stack
//!    becomes pixels: it renders an [`EditStack`](record::EditStack) onto an
//!    RGBA8 buffer, geometry first then tone and colour, returning the new
//!    dimensions since crop and rotate change them.
//!
//! 5. [`text`]: shapes and rasterises the Text op with `cosmic-text`, the font
//!    stack iced already ships, and reports a missing font family so the UI
//!    can flag the fallback without rewriting the stored family.
//!
//! 6. [`version`]: the render version gate. [`StackRecord`](version::StackRecord)
//!    tags a stack with the render semantics it was made under, and
//!    [`render`](render::render) dispatches on that tag only. A v2 record can
//!    also carry the RAW develop recipe (`raw.<field>` keys in the edit section).
//!
//! Core crates carry no UI dependency (design section 2); this crate holds none.
//! It depends on `fotella-catalog` for the sidecar durability path and on
//! `cosmic-text` for font discovery and glyph rasterisation.

pub mod backend;
pub mod error;
pub mod execute;
pub mod legacy_filters;
pub mod op;
pub mod record;
pub mod render;
pub mod sidecar;
pub mod text;
pub mod version;

pub use backend::{decode_node, record_v1, source_decode_node, Backends};
pub use error::{EditError, Result};
pub use execute::{execute_plan, execute_plan_with, last_run_id, Execution, ExportTarget, Output};
pub use fotella_image::analysis_sample;
pub use fotella_image::{
    auto_color_refined, auto_color_v6, refine_trace, RefineParams, RefineTrace, REFINE_V6,
};
pub use legacy_filters::{
    read_filters, seed_edits_from_legacy, FiltersRead, ImportedFilter, SeedEdits,
};
pub use op::{
    analysis_scale, auto_color, auto_color_balance, auto_color_sampled, auto_color_with,
    auto_levels, auto_redeye_for, neutral_balance_from_sample, picasa_neutral_balance_from_sample,
    Band, Bounds, CropRect, FilmGrain, FilteredBw, Flip, FocalBw, Frame, Glow, GraduatedTint,
    Levels, NeutralBalance, Op, OpKind, Patch, RedEye, RetouchStack, Rotate, SoftFocus, TextAlign,
    TextBox, Tint, Vignette, FRAME_MAX_WIDTH, MAX_FONT_FAMILY_BYTES, MAX_RED_EYE_REGIONS,
    MAX_RETOUCH_PATCHES, MAX_TEXT_BYTES, MIN_LEVELS_SPAN, POSTERIZE_MAX, POSTERIZE_MIN,
    RETOUCH_MIN_RENDER_VERSION, RETOUCH_RENDER_VERSION,
};
pub use record::{Applied, EditStack, ExportMetadata, JournalEntry};
pub use render::{
    apply, apply_band, apply_retouch, apply_v1_export_governed, float_kernel_for,
    intrinsic_source_fingerprint, op_capable, plan_float_work, render, render_linear_diagnostic,
    render_tiled, retouch_status, source_fingerprint, source_identity, tiled_cost, Coverage,
    ExportShape, FloatWork, FrameMap, LeasedV1Render, PatchStatus, Rendered, TileGeometry,
};
pub use sidecar::{
    clear_metadata, copy_records, edit_section, move_records, move_records_within, read_metadata,
    read_record, read_stack, redo_section, seed_metadata_from_legacy, undo_section, write_metadata,
    write_record, write_stack, MetadataRead, EDIT_SECTION_PREFIX, EXPORT_METADATA_KEY,
    GROUP_ENTRY_WORD, JOURNAL_VERSION, JOURNAL_VERSION_KEY, RAW_RECIPE_KEY_PREFIX,
    REDO_SECTION_PREFIX, UNDO_SECTION_PREFIX,
};
pub use text::{font_families, resolve_family, FontResolution};
pub use version::{
    combines_straighten_and_crop, migrate_final_crop, promote_v1_to_final_crop, FinalCropStack,
    FloatStack, RenderVersion, StackRecord, RENDER_VERSION_KEY, SCHEMA_VERSION_KEY,
};
