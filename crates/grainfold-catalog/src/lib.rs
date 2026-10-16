//! `grainfold-catalog`: the library foundation for grainfold.
//!
//! Three deliverables from the ratified design
//! (`Areas/Work/Projects/Grainfold/Design/2026-10-15-Ratified-Design-and-Build-Plan.md`):
//!
//! 1. [`scan`]: an in-place folder scanner with an exclusion list. It never
//!    moves or copies photos; it records where they already live.
//! 2. [`index`]: a SQLite index. Per the design the index is a *rebuildable*
//!    cache, never library truth. Sidecars remain authoritative.
//! 3. [`ini`]: a lossless `.picasa.ini` reader and writer. This is the hard
//!    requirement: it must round-trip a real Picasa sidecar without losing
//!    unknown keys, comments, blank lines or ordering, because generic INI
//!    crates discard exactly that information.
//!
//! Core crates carry no UI dependency (design section 2); this crate holds none.

pub mod error;
pub mod index;
pub mod ini;
pub mod scan;

pub use error::{CatalogError, Result};
pub use index::CatalogIndex;
pub use ini::{PicasaIni, Section};
pub use scan::{ScanOptions, ScannedPhoto, Scanner};

/// File extensions grainfold treats as photos during an in-place scan.
///
/// Read from Picasa's own supported-media list in the RE dossier
/// (`Areas/Work/Projects/PicasaRE/2026-10-15-Picasa-RE-and-Rust-Scope.md`,
/// section 6): JPEG, BMP, GIF, PNG, TGA, TIF/TIFF, WEBP, PSD, plus camera RAW.
/// RAW decode lives in `grainfold-image`; here we only recognise the files.
pub const PHOTO_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "bmp", "gif", "png", "tga", "tif", "tiff", "webp", "psd",
    // common RAW containers; the full list is owned by grainfold-image later
    "cr2", "cr3", "nef", "arw", "raf", "rw2", "orf", "dng", "pef", "srw",
];
