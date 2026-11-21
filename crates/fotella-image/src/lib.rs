//! `fotella-image`: raster decode and the canonical media extension list.
//!
//! Two deliverables for iteration 2, from the ratified design
//! (`docs/2026-10-15-Ratified-Design-and-Build-Plan.md`):
//!
//! 1. [`ext`]: the canonical media extension list, moved here from
//!    `fotella-catalog` as the iteration 1 catalog report requested. This
//!    crate owns decode, so it owns the question of what fotella can open.
//!    `fotella-catalog` imports [`ext::PHOTO_EXTENSIONS`] from here.
//! 2. [`decode`]: JPEG and PNG decode via the `image` crate, returning RGBA8.
//!    RAW and the other wide formats (design section 6) are deferred; their
//!    extensions are recognised now so the catalog does not drop them.
//!
//! 3. [`raw`]: the RAW decode seam. An engine-free [`RawFrame`], the
//!    [`RawDecoder`] trait, and [`IsolatedRawDecoder`], which runs the
//!    rawler-backed `fotella-raw-worker` executable under a timeout and memory
//!    ceiling. rawler itself is LGPL-2.1 and sits behind the off-by-default
//!    `rawler` feature, so only the worker links it.
//!
//! 4. [`linear`]: the float core. [`LinearImage`] is scene-referred linear-light
//!    Rec.709 as straight RGBA `f32`, entered through the sRGB transfer and
//!    clipped only on output, with `linear::exposure` as its first kernel. The
//!    type keeps byte kernels and float kernels from being mixed up.
//!
//! 5. [`raw::develop`]: the RAW develop. [`raw::plan`] decides levels, white
//!    balance, the dual-illuminant camera matrix, demosaic and orientation into
//!    a [`RawDevelopRecipe`]; [`raw::develop`] applies a recipe to a
//!    [`RawFrame`] and returns a [`LinearImage`], deciding nothing.
//!
//! 6. [`colour`]: ICC colour management. Embedded profiles convert raster
//!    input into linear Rec.709 through [`colour::decode_working_bytes`], an
//!    untagged file is assumed sRGB and says so, and [`colour::Transform`]
//!    gives export its working-space-to-output conversion.
//!
//! 7. [`float`]: the render version 2 float kernels over [`LinearImage`], split
//!    into tone, effects, geometry and composite modules.
//!
//! 8. [`source`]: the still decoder contract. [`DecodedSource`] is an encoded
//!    raster at native depth or the RAW worker's frame, with metadata, an
//!    optional embedded preview and diagnostics. JPEG, PNG and TIFF decode
//!    through it.
//!
//! Core crates carry no UI dependency (design section 2); this crate holds none.
//! Decode is a pure function of bytes so it can run on a worker thread or inside
//! the crash-isolated decoder process the design mandates.

pub mod accel;
pub mod colour;
pub mod decode;
pub mod display;
pub mod error;
pub mod ext;
pub mod float;
pub mod heif;
pub mod linear;
pub mod looks;
pub mod ops;
pub mod raw;

/// The line `fotella-raw-worker version` prints, and the line the app expects
/// at startup (WI-34). The worker and the app compile it from this one
/// constant, so a worker built from other source answers with another line,
/// and a worker older than the handshake answers with its usage error.
pub const RAW_WORKER_HANDSHAKE: &str = concat!(
    "fotella-raw-worker ",
    env!("CARGO_PKG_VERSION"),
    " protocol 1"
);
pub mod source;
pub mod tiled;

pub use colour::{
    decode_working_bytes, decode_working_file, BuiltinProfile, ColourError, MatrixShaper, Profile,
    ProfileCharacter, ProfileInfo, ProfileSpace, RawCurve, SourceColour, TransferCurve, Transform,
    WorkingDecode,
};
pub use decode::{decode_bytes, decode_file, decode_file_governed, DecodedImage};
pub use error::{ImageError, Result};
pub use ext::{
    detect_kind, extension_allowed, file_kind_for_extension, is_decodable_extension,
    is_photo_extension, DetectedKind, DECODABLE_EXTENSIONS, PHOTO_EXTENSIONS, RASTER_EXTENSIONS,
    RAW_EXTENSIONS,
};
pub use linear::{LinearImage, LinearImageError};
pub use looks::{
    blur_look, focal_zoom, local_look, lomo, zoom_reach, BlurLook, LocalLook, ZOOM_MAX,
};
pub use ops::{
    analysis_sample, analysis_scale, auto_color, auto_color_refined, auto_color_sampled,
    auto_color_v6, auto_color_with, auto_levels, box_blur, color_temperature, comic_book,
    composite_text, detect_red_eyes, duo_tone, fill_light, film_grain, filtered_bw, focal_bw,
    frame, glow, graduated_tint, heat_map, highlights, infrared, invert, levels, neon,
    neutral_balance, neutral_balance_from_linear, neutral_balance_from_sample,
    neutral_balance_with, outline_coverage, pencil_sketch, picasa_neutral_balance_from_sample,
    pixelate, pixelate_block, posterize, red_eye, refine_trace, retouch_adapt_offset,
    retouch_patch, retouch_patch_adapted, retouch_ring_width, sepia, shadows, sharpen,
    sketch_radius, soft_focus, tint, vignette, warmify, Band, FrameKind, FrameLayout, FrameParams,
    FrameSample, NeutralBalance, RefineParams, RefineTrace, TextLayer, CINEMASCOPE_ASPECT,
    COMIC_LEVELS, FRAME_MIN_SCALE, POLAROID_BOTTOM, RED_EYE_MAX_REGIONS, REFINE_V6,
    RETOUCH_MIN_FEATHER, VIGNETTE_DEFAULT_SIZE,
};
pub use raw::{
    develop_as_shot_tiled, develop_tiled, CfaPattern, ColorMatrix, Demosaic, DevelopError,
    IsolatedRawDecoder, LeasedRawFrame, MatrixRule, RawDecodeError, RawDecoder, RawDevelopRecipe,
    RawFrame, RawPixels, RawTileSource, SampleLayout, WhiteBalanceSource, WorkerLimits,
    WorkerReport, RAW_RECIPE_VERSION,
};
pub use source::{
    decode_capability_for_extension, decode_source_bytes, decode_source_file_governed,
    media_kind_for_extension, probe_source_file, DeclaredColour, DecodeCapability, DecodedSource,
    Diagnostic, DiagnosticKind, EmbeddedPreview, EncodedRaster, InputColour, MediaKind,
    NativeSamples, RasterTileSource, SourceFacts, SourceFamily, SourceMetadata, SourcePixels,
    CONTRACT_EXTENSIONS, VIDEO_EXTENSIONS,
};
pub use tiled::{
    blur_look_tiled, box_blur_one_pass_tiled, box_blur_three_pass_tiled, comic_book_tiled,
    composite_text_tiled, crop_tiled, film_grain_tiled, flip_tiled, focal_bw_tiled,
    focal_zoom_tiled, frame_overlay_tiled, frame_resample_tiled, glow_tiled, graduated_tint_tiled,
    lomo_tiled, neon_tiled, pencil_sketch_tiled, pixelate_tiled, red_eye_tiled,
    retouch_patch_adapted_tiled, retouch_patch_tiled, rotate_tiled, sharpen_tiled_diagnostic,
    sharpen_to_tiled, soft_focus_tiled, straighten_tiled, straighten_tiled_with, tile_bytes,
    vignette_tiled, FnTileSource, TileSource, TileView, TiledImage, TiledImageError,
    DEFAULT_TILE_EDGE, DEFAULT_TILE_HALO,
};
