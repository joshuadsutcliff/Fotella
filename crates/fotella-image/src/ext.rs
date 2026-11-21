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
//! * [`DECODABLE_EXTENSIONS`]: formats this crate can actually decode today.
//! * [`RASTER_EXTENSIONS`]: recognised still-image formats, including those
//!   without an enabled decoder.
//! * [`RAW_EXTENSIONS`]: camera RAW containers admitted to the photo catalog.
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
pub const DECODABLE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "tif", "tiff", "webp", "heic", "heif", "hif",
];

/// Recognised non-RAW still formats. Some are recognition-only until a decoder
/// is enabled; excluded editor, cinema, medical and texture formats are not
/// admitted as photographs.
pub const RASTER_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "bmp", "gif", "png", "tga", "tif", "tiff", "webp", "psd", "psb",
    "heic", "heif", "hif", "avif", "jxl", "exr", "hdr", "pfm", "pnm", "pbm", "pgm", "ppm", "pam",
    "qoi", "pcx", "ico",
];

/// Camera RAW containers admitted as photos. `crw` joins the RAW worker decode
/// tier; `mos` is recognised but not decoded by this build.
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
    "crw", // Canon legacy RAW
    "mos", // Leaf/Aptus RAW, recognition-only
];

/// Content kinds recognised by the bounded signature sniff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectedKind {
    Jpeg,
    Png,
    Jxl,
    Tiff,
    WebP,
    Avif,
    Heif,
    Gif,
    Qoi,
}

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const JPEG_SIGNATURE: &[u8; 3] = b"\xff\xd8\xff";
const JXL_CODESTREAM_SIGNATURE: &[u8; 2] = b"\xff\x0a";
const JXL_CONTAINER_SIGNATURE: &[u8; 12] = b"\0\0\0\x0cJXL \r\n\x87\n";
const TIFF_LE_SIGNATURE: &[u8; 4] = b"II*\0";
const TIFF_BE_SIGNATURE: &[u8; 4] = b"MM\0*";
const WEBP_RIFF_SIGNATURE: &[u8; 4] = b"RIFF";
const WEBP_FORM_SIGNATURE: &[u8; 4] = b"WEBP";
const GIF87_SIGNATURE: &[u8; 6] = b"GIF87a";
const GIF89_SIGNATURE: &[u8; 6] = b"GIF89a";
const QOI_SIGNATURE: &[u8; 4] = b"qoif";
const ISO_BMFF_FTYP: &[u8; 4] = b"ftyp";
const AVIF_BRANDS: [&[u8; 4]; 2] = [b"avif", b"avis"];
const HEIF_BRANDS: [&[u8; 4]; 6] = [b"heic", b"heix", b"hevc", b"hevx", b"mif1", b"msf1"];

/// Detect the supported media kind from a file header, without relying on its
/// extension. ISO-BMFF brand names may appear as the major brand or a
/// compatible brand; unknown brands are intentionally not guessed.
pub fn detect_kind(head: &[u8]) -> Option<DetectedKind> {
    if head.starts_with(PNG_SIGNATURE) {
        return Some(DetectedKind::Png);
    }
    if head.starts_with(JPEG_SIGNATURE) {
        return Some(DetectedKind::Jpeg);
    }
    if head.starts_with(JXL_CODESTREAM_SIGNATURE) || head.starts_with(JXL_CONTAINER_SIGNATURE) {
        return Some(DetectedKind::Jxl);
    }
    if head.starts_with(TIFF_LE_SIGNATURE) || head.starts_with(TIFF_BE_SIGNATURE) {
        return Some(DetectedKind::Tiff);
    }
    if head.len() >= 12
        && head.starts_with(WEBP_RIFF_SIGNATURE)
        && &head[8..12] == WEBP_FORM_SIGNATURE
    {
        return Some(DetectedKind::WebP);
    }
    if head.starts_with(GIF87_SIGNATURE) || head.starts_with(GIF89_SIGNATURE) {
        return Some(DetectedKind::Gif);
    }
    if head.starts_with(QOI_SIGNATURE) {
        return Some(DetectedKind::Qoi);
    }
    if head.len() >= 16 && &head[4..8] == ISO_BMFF_FTYP {
        let box_size = u32::from_be_bytes(head[..4].try_into().ok()?) as usize;
        // This sniff only supports ordinary, bounded ftyp boxes. Size zero
        // extends to EOF and size one introduces an extended-size field, so
        // neither can be parsed safely from an arbitrary header prefix.
        if box_size < 16 || box_size > head.len() || !box_size.is_multiple_of(4) {
            return None;
        }
        let brand = &head[8..12];
        let (compatible, _) = head[16..box_size].as_chunks::<4>();
        if AVIF_BRANDS.iter().any(|known| brand == known.as_slice())
            || compatible
                .iter()
                .any(|candidate| AVIF_BRANDS.contains(&candidate))
        {
            return Some(DetectedKind::Avif);
        }
        if HEIF_BRANDS.iter().any(|known| brand == known.as_slice())
            || compatible
                .iter()
                .any(|candidate| HEIF_BRANDS.contains(&candidate))
        {
            return Some(DetectedKind::Heif);
        }
    }
    None
}

/// The flat union of every extension fotella treats as a photo during a scan.
///
/// This is what `fotella-catalog`'s scanner consumes. It is the concatenation
/// of [`RASTER_EXTENSIONS`] and [`RAW_EXTENSIONS`] with duplicates removed, held
/// as a single `const` so callers pay no runtime cost. Membership is checked
/// case-insensitively by callers after lower-casing the extension.
pub const PHOTO_EXTENSIONS: &[&str] = &[
    // raster
    "jpg", "jpeg", "jpe", "bmp", "gif", "png", "tga", "tif", "tiff", "webp", "psd",
    // modern and lightweight stills
    "jfif", "psb", "heic", "heif", "hif", "avif", "jxl", "exr", "hdr", "pfm", "pnm", "pbm", "pgm", "ppm",
    "pam", "qoi", "pcx", "ico", // raw
    "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "raf", "rw2", "orf", "pef", "srw", "dng",
    "raw", "rwl", "dcr", "kdc", "mrw", "x3f", "3fr", "fff", "iiq", "mef", "erf", "crw", "mos",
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

/// The File Types checkbox that governs `ext` (any case, no leading dot), or
/// `None` for a type with no checkbox (JPEG, HEIC and the rest are always on).
pub fn file_kind_for_extension(ext: &str) -> Option<fotella_core::FileKind> {
    use fotella_core::FileKind;
    let lower = ext.to_ascii_lowercase();
    let e = lower.as_str();
    Some(match e {
        "bmp" => FileKind::Bmp,
        "gif" => FileKind::Gif,
        "png" => FileKind::Png,
        "tga" => FileKind::Tga,
        "tif" | "tiff" => FileKind::Tif,
        "webp" => FileKind::Webp,
        "psd" | "psb" => FileKind::Psd,
        "mov" => FileKind::Quicktime,
        _ if RAW_EXTENSIONS.contains(&e) => FileKind::Raw,
        _ if crate::source::VIDEO_EXTENSIONS.contains(&e) => FileKind::Movies,
        _ => return None,
    })
}

/// Whether the File Types choices in `types` admit a file with extension
/// `ext`. An extension with no checkbox is always admitted.
pub fn extension_allowed(types: &fotella_core::FileTypes, ext: &str) -> bool {
    file_kind_for_extension(ext).is_none_or(|kind| types.get(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ftyp(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
        let size = (16 + compatible.len() * 4) as u32;
        let mut bytes = Vec::with_capacity(size as usize);
        bytes.extend_from_slice(&size.to_be_bytes());
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(major);
        bytes.extend_from_slice(&0u32.to_be_bytes());
        for brand in compatible {
            bytes.extend_from_slice(*brand);
        }
        bytes
    }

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
    fn file_types_govern_exactly_their_own_extensions() {
        use fotella_core::{FileKind, FileTypes};
        let cases = [
            ("bmp", FileKind::Bmp),
            ("GIF", FileKind::Gif),
            ("png", FileKind::Png),
            ("tga", FileKind::Tga),
            ("tiff", FileKind::Tif),
            ("tif", FileKind::Tif),
            ("webp", FileKind::Webp),
            ("psb", FileKind::Psd),
            ("cr2", FileKind::Raw),
            ("dng", FileKind::Raw),
            ("avi", FileKind::Movies),
            ("mp4", FileKind::Movies),
            ("mov", FileKind::Quicktime),
        ];
        for (ext, kind) in cases {
            let mut off = FileTypes::default();
            off.set(kind, false);
            assert!(!extension_allowed(&off, ext), "{ext} off");
            assert!(extension_allowed(&FileTypes::default(), ext), "{ext} on");
            for other in FileKind::ALL.into_iter().filter(|k| *k != kind) {
                let mut other_off = FileTypes::default();
                other_off.set(other, false);
                assert!(extension_allowed(&other_off, ext), "{ext} vs {other:?}");
            }
        }
        let none = FileTypes {
            bmp: false,
            gif: false,
            png: false,
            tga: false,
            tif: false,
            webp: false,
            psd: false,
            raw: false,
            movies: false,
            quicktime: false,
        };
        for always in ["jpg", "jpeg", "jfif", "heic", "avif"] {
            assert!(extension_allowed(&none, always), "{always} has no checkbox");
        }
    }

    #[test]
    fn hif_is_recognised_and_decodable() {
        for ext in ["hif", "HIF", "Hif"] {
            assert!(is_photo_extension(ext), "{ext}");
            assert!(is_decodable_extension(ext), "{ext}");
        }
    }

    #[test]
    fn recognition_is_case_insensitive() {
        assert!(is_photo_extension("JPG"));
        assert!(is_photo_extension("HEIC"));
        assert!(is_photo_extension("Cr2"));
        assert!(!is_photo_extension("txt"));
        assert!(is_photo_extension("CRW"));
        for excluded in ["dcm", "dpx", "cin", "fits", "dds", "xpm", "kra", "afphoto"] {
            assert!(!is_photo_extension(excluded), "{excluded}");
        }
        assert!(is_decodable_extension("PNG"));
        assert!(!is_decodable_extension("cr2"));
    }

    #[test]
    fn signature_sniffer_recognises_all_supported_header_families() {
        let mut webp = *b"RIFF\0\0\0\0WEBP";
        webp[4..8].copy_from_slice(&4u32.to_le_bytes());
        let signatures: &[(&[u8], DetectedKind)] = &[
            (b"\x89PNG\r\n\x1a\nrest", DetectedKind::Png),
            (b"\xff\xd8\xff\xe0", DetectedKind::Jpeg),
            (b"\xff\x0a\x00", DetectedKind::Jxl),
            (b"\0\0\0\x0cJXL \r\n\x87\n", DetectedKind::Jxl),
            (b"II*\0", DetectedKind::Tiff),
            (b"MM\0*", DetectedKind::Tiff),
            (&webp, DetectedKind::WebP),
            (b"GIF87a", DetectedKind::Gif),
            (b"GIF89a", DetectedKind::Gif),
            (b"qoif\0\0\0\x01", DetectedKind::Qoi),
        ];
        for (head, expected) in signatures {
            assert_eq!(detect_kind(head), Some(*expected), "{head:?}");
        }
    }

    #[test]
    fn iso_bmff_ftyp_discriminates_avif_and_heif_brands() {
        assert_eq!(detect_kind(&ftyp(b"avif", &[])), Some(DetectedKind::Avif));
        assert_eq!(
            detect_kind(&ftyp(b"mif1", &[b"heic"])),
            Some(DetectedKind::Heif)
        );
        assert_eq!(
            detect_kind(&ftyp(b"mif1", &[b"avis"])),
            Some(DetectedKind::Avif)
        );
        assert_eq!(detect_kind(&ftyp(b"isom", &[])), None);
    }

    #[test]
    fn ftyp_compatible_brands_stay_within_a_valid_box() {
        assert_eq!(
            detect_kind(&ftyp(b"isom", &[b"avif"])),
            Some(DetectedKind::Avif)
        );
        assert_eq!(
            detect_kind(&ftyp(b"isom", &[b"heic"])),
            Some(DetectedKind::Heif)
        );
    }

    #[test]
    fn ftyp_does_not_scan_minor_version_or_following_payload_as_brands() {
        let mut minor_is_avif = ftyp(b"isom", &[]);
        minor_is_avif[12..16].copy_from_slice(b"avif");
        assert_eq!(detect_kind(&minor_is_avif), None);

        let mut trailing_box_payload = ftyp(b"isom", &[]);
        trailing_box_payload.extend_from_slice(b"avif");
        assert_eq!(detect_kind(&trailing_box_payload), None);
    }

    #[test]
    fn ftyp_rejects_invalid_truncated_and_extended_sizes() {
        for size in [0u32, 1, 8, 15] {
            let mut bytes = ftyp(b"avif", &[]);
            bytes[..4].copy_from_slice(&size.to_be_bytes());
            assert_eq!(detect_kind(&bytes), None, "size {size}");
        }

        let mut truncated = ftyp(b"avif", &[]);
        truncated[..4].copy_from_slice(&20u32.to_be_bytes());
        assert_eq!(detect_kind(&truncated), None);
    }

    #[test]
    fn signature_sniffer_refuses_short_or_unrelated_headers() {
        for head in [
            b"".as_slice(),
            b"RIF",
            b"RIFF1234WEB",
            b"\x89PNG",
            b"text/plain",
        ] {
            assert_eq!(detect_kind(head), None, "{head:?}");
        }
    }
}
