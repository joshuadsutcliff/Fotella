//! `fotella-catalog`: the library foundation for fotella.
//!
//! Three deliverables from the ratified design
//! (`Areas/Work/Projects/Fotella/Design/2026-10-15-Ratified-Design-and-Build-Plan.md`):
//!
//! 1. [`scan`]: an in-place folder scanner with an exclusion list. It never
//!    moves or copies photos; it records where they already live.
//! 2. [`index`]: a SQLite index. Per the design the index is a *rebuildable*
//!    cache, never library truth. Sidecars remain authoritative.
//! 3. [`ini`]: a lossless legacy sidecar reader and writer. This is the hard
//!    requirement: it must round-trip a real the legacy app sidecar without losing
//!    unknown keys, comments, blank lines or ordering, because generic INI
//!    crates discard exactly that information.
//!
//! Core crates carry no UI dependency (design section 2); this crate holds none.

pub mod error;
pub mod index;
pub mod ini;
pub mod scan;

pub use error::{CatalogError, Result};
pub use index::{CatalogIndex, MediaFacts};
pub use ini::{LosslessIni, Section};
pub use scan::{is_export_directory, ScanOptions, ScannedPhoto, Scanner};

/// File extensions fotella treats as photos during an in-place scan.
///
/// Iteration 2 moved the authoritative list to `fotella-image`, which owns
/// decode and therefore owns the question of what fotella can open. This is a
/// re-export so existing callers of `fotella_catalog::PHOTO_EXTENSIONS` keep
/// working while there is a single source of truth.
pub use fotella_image::PHOTO_EXTENSIONS;
