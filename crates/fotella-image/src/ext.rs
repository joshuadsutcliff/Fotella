//! The canonical media extension list.
//!
//! Iteration 1's `fotella-catalog` report asked for the authoritative media
//! extension list to be moved here, since `fotella-image` owns decode and so
//! is the natural home for the question "what is a photo fotella can open".
//! `fotella-catalog` now imports [`PHOTO_EXTENSIONS`] from this crate rather
//! than carrying its own starter copy.
//!
//! The list is split into three tiers so callers can reason about capability
//! rather than guessing from a flat list:
//!
//! * [`DECODABLE_EXTENSIONS`]: formats this crate can actually decode today
//!   (JPEG, PNG and, since increment 10, TIFF).
//! * [`RASTER_EXTENSIONS`]: non-RAW raster formats the legacy app's own supported-media
//!   list recognises (RE dossier section 6). Decode for the ones beyond JPEG and
//!   PNG lands in later iterations via `image`, `zune-jpeg`, `libheif-rs` and so
//!   on, per design section 6.
//! * [`RAW_EXTENSIONS`]: camera RAW containers. RAW decode is the float pipeline
//!   (`rawler`/`libraw`) deferred to a later iteration; they are recognised as
//!   photos now so a scan does not drop them.
//!
//! [`PHOTO_EXTENSIONS`] is the flat union, which is what the scanner consumes.
//! All entries are lower-case and contain no leading dot.

/// Formats `fotella-image` can decode to pixels today.
///
/// Keep this in lock-step with the match in [`crate::decode`] and with
/// [`crate::source::CONTRACT_EXTENSIONS`]. The thumbnail pipeline uses this
/// list to decide which files it can rasterise now; a file that is a
/// recognised photo but not yet decodable gets a placeholder rather than an
/// error.
///
/// TIFF joined in increment 10. Through [`crate::decode`] it arrives as
/// RGBA8 like JPEG and PNG, which is right for thumbnails and the version 1
/// byte renderer; the float path reads it at native depth through
/// [`crate::source`].
pub const DECODABLE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "jpe", "png", "tif", "tiff"];

/// Non-RAW raster formats on the legacy app's supported-media list (RE dossier section
/// 6): JPEG, BMP, GIF, PNG, TGA, TIFF, WEBP, PSD. Decode for the formats beyond
/// JPEG and PNG is a later iteration; they are recognised now so the catalog
/// does not silently drop them.
pub const RASTER_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "bmp", "gif", "png", "tga", "tif", "tiff", "webp", "psd",
];

/// Camera RAW containers recognised as photos. RAW decode is the deferred float
/// pipeline (design section 6); recognition here only keeps them in the index.
///
/// This is the broad modern set rather than the iteration 1 starter: it covers
/// the common vendor containers plus the open `dng`. It is deliberately a
/// superset of what the legacy app itself handled, because fotella's RAW story is
/// explicitly "modern, not the legacy app's 8-bit path".
pub const RAW_EXTENSIONS: &[&str] = &[
    "cr2", "cr3", // Canon
    "nef", "nrw", // Nikon
    "arw", "srf", "sr2", // Sony
    "raf", // Fujifilm
    "rw2", // Panasonic
    "orf", // Olympus
    "pef", // Pentax
    "srw", // Samsung
    "dng", // Adobe open RAW
    "raw", "rwl", // Leica
    "dcr", "kdc", // Kodak
    "mrw", // Minolta
    "x3f", // Sigma
    "3fr", "fff", // Hasselblad
    "iiq", // Phase One
    "mef", // Mamiya
    "erf", // Epson
];

/// The flat union of every extension fotella treats as a photo during a scan.
///
/// This is what `fotella-catalog`'s scanner consumes. It is the concatenation
/// of [`RASTER_EXTENSIONS`] and [`RAW_EXTENSIONS`] with duplicates removed, held
/// as a single `const` so callers pay no runtime cost. Membership is checked
/// case-insensitively by callers after lower-casing the extension.
pub const PHOTO_EXTENSIONS: &[&str] = &[
    // raster
    "jpg", "jpeg", "jpe", "bmp", "gif", "png", "tga", "tif", "tiff", "webp", "psd",
    // raw
    "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "raf", "rw2", "orf", "pef", "srw", "dng",
    "raw", "rwl", "dcr", "kdc", "mrw", "x3f", "3fr", "fff", "iiq", "mef", "erf",
];

/// Returns true if `ext` (any case, no leading dot) is a recognised photo.
pub fn is_photo_extension(ext: &str) -> bool {
    let lower = ext.to_ascii_lowercase();
    PHOTO_EXTENSIONS.contains(&lower.as_str())
}

/// Returns true if `ext` (any case, no leading dot) can be decoded to pixels by
/// this crate today.
pub fn is_decodable_extension(ext: &str) -> bool {
    let lower = ext.to_ascii_lowercase();
    DECODABLE_EXTENSIONS.contains(&lower.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_list_is_the_union_of_tiers() {
        // Every raster and raw entry must appear in the flat list, and the flat
        // list must introduce nothing extra. This is the invariant that keeps
        // the three tiers and the union from drifting apart.
        for e in RASTER_EXTENSIONS.iter().chain(RAW_EXTENSIONS.iter()) {
            assert!(
                PHOTO_EXTENSIONS.contains(e),
                "{e} missing from PHOTO_EXTENSIONS"
            );
        }
        for e in PHOTO_EXTENSIONS {
            let in_a_tier = RASTER_EXTENSIONS.contains(e) || RAW_EXTENSIONS.contains(e);
            assert!(in_a_tier, "{e} in flat list but in no tier");
        }
    }

    #[test]
    fn no_duplicates_in_flat_list() {
        let mut seen = std::collections::HashSet::new();
        for e in PHOTO_EXTENSIONS {
            assert!(seen.insert(*e), "duplicate extension {e}");
        }
    }

    #[test]
    fn all_entries_are_lowercase_and_dotless() {
        for e in PHOTO_EXTENSIONS {
            assert_eq!(*e, e.to_ascii_lowercase(), "{e} not lower-case");
            assert!(!e.starts_with('.'), "{e} has a leading dot");
        }
    }

    #[test]
    fn decodable_is_a_subset_of_photo() {
        for e in DECODABLE_EXTENSIONS {
            assert!(
                PHOTO_EXTENSIONS.contains(e),
                "decodable {e} not recognised as a photo"
            );
        }
    }

    #[test]
    fn recognition_is_case_insensitive() {
        assert!(is_photo_extension("JPG"));
        assert!(is_photo_extension("Cr2"));
        assert!(!is_photo_extension("txt"));
        assert!(is_decodable_extension("PNG"));
        assert!(!is_decodable_extension("cr2"));
    }
}
