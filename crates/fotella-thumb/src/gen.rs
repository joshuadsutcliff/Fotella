//! Thumbnail generation and the cache key.
//!
//! A thumbnail is produced by decoding the source (via `fotella-image`),
//! scaling it to fit inside a square box with Lanczos3 resampling, and encoding
//! the result to PNG for storage in the packed cache. The source aspect ratio
//! is preserved; the box is a bound, not a target size.
//!
//! The cache key is the heart of the "do not regenerate on rescan" requirement.
//! It is a 128-bit FNV-1a hash over the canonicalised path, the file
//! modification time in nanoseconds, and the requested box edge. Changing any
//! of the three yields a different key, so editing a photo (new mtime) or
//! asking for a different size produces a cache miss and a fresh thumbnail,
//! while a plain rescan of unchanged files hits every time.

use std::path::Path;
use std::time::SystemTime;

use image::imageops::FilterType;
use image::{ImageFormat, RgbaImage};

use crate::error::{Result, ThumbError};

/// A fully materialised thumbnail: dimensions plus PNG-encoded bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Thumbnail {
    /// Thumbnail width in pixels (<= box edge).
    pub width: u32,
    /// Thumbnail height in pixels (<= box edge).
    pub height: u32,
    /// PNG-encoded bytes, exactly as stored in the pack.
    pub png: Vec<u8>,
}

impl std::fmt::Debug for Thumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Thumbnail")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("png_len", &self.png.len())
            .finish()
    }
}

/// A 128-bit cache key derived from path, mtime and requested size.
///
/// 128 bits because at a few hundred thousand photos a 64-bit space starts to
/// carry a non-trivial collision probability, and the key is cheap. Stored as
/// two `u64` halves so it serialises as a fixed 16 bytes in the pack index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThumbKey {
    /// High 64 bits.
    pub hi: u64,
    /// Low 64 bits.
    pub lo: u64,
}

impl ThumbKey {
    /// Derive a key from a path, its modification time and the requested box
    /// edge. The path is used as given; callers that want cross-run stability
    /// across relative-vs-absolute forms should canonicalise before calling.
    pub fn new(path: &Path, modified: Option<SystemTime>, box_edge: u32) -> Self {
        // Two independent FNV-1a streams seeded differently give a 128-bit key
        // without a crypto dependency. FNV is adequate here: the key guards a
        // rebuildable cache, not anything security-sensitive.
        let mtime_nanos = modified
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);

        let path_bytes = path.to_string_lossy();
        let mut hi = fnv1a(0xcbf2_9ce4_8422_2325, path_bytes.as_bytes());
        hi = fnv1a(hi, &mtime_nanos.to_le_bytes());
        hi = fnv1a(hi, &box_edge.to_le_bytes());

        let mut lo = fnv1a(0x8403_7fa5_1e2b_9d17, &box_edge.to_le_bytes());
        lo = fnv1a(lo, &mtime_nanos.to_le_bytes());
        lo = fnv1a(lo, path_bytes.as_bytes());

        ThumbKey { hi, lo }
    }

    /// Serialise to 16 big-endian bytes for the pack index.
    pub fn to_bytes(self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[0..8].copy_from_slice(&self.hi.to_be_bytes());
        out[8..16].copy_from_slice(&self.lo.to_be_bytes());
        out
    }

    /// Parse from 16 big-endian bytes.
    pub fn from_bytes(b: [u8; 16]) -> Self {
        let hi = u64::from_be_bytes(b[0..8].try_into().unwrap());
        let lo = u64::from_be_bytes(b[8..16].try_into().unwrap());
        ThumbKey { hi, lo }
    }
}

/// 64-bit FNV-1a over `data`, continuing from `seed`.
fn fnv1a(seed: u64, data: &[u8]) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = seed;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// Generate a thumbnail from a decoded RGBA8 image, scaling to fit `box_edge`.
///
/// Kept separate from file I/O so a caller that already has pixels (for example
/// a crash-isolated decoder that handed back RGBA) can skip the second decode.
pub fn thumbnail_from_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    box_edge: u32,
    src_path: &Path,
) -> Result<Thumbnail> {
    let img = RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or_else(|| {
        ThumbError::CorruptCache(format!(
            "rgba buffer length {} does not match {width}x{height}",
            rgba.len()
        ))
    })?;

    // `thumbnail` preserves aspect ratio and fits inside the box. Lanczos3 is
    // the quality default; `thumbnail` already uses a good filter but we scale
    // explicitly through resize so the filter choice is recorded and stable.
    let (tw, th) = fit_box(width, height, box_edge);
    let scaled = image::imageops::resize(&img, tw.max(1), th.max(1), FilterType::Lanczos3);

    let mut png = Vec::new();
    scaled
        .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| ThumbError::Encode {
            path: src_path.to_path_buf(),
            source: Box::new(e),
        })?;

    Ok(Thumbnail {
        width: scaled.width(),
        height: scaled.height(),
        png,
    })
}

/// Decode a source image file and produce a thumbnail scaled to `box_edge`.
///
/// This is the function a worker thread runs. It never panics on a bad image:
/// a decode failure becomes a [`ThumbError::Decode`] the pool reports per item.
pub fn generate(path: &Path, box_edge: u32) -> Result<Thumbnail> {
    if let fotella_cloud::HydrationStatus::Placeholder(provider) =
        fotella_cloud::classify_path_hydration(path, &[])
    {
        return Err(ThumbError::Decode {
            path: path.to_path_buf(),
            source: Box::new(fotella_image::ImageError::UnsupportedFormat {
                path: path.to_path_buf(),
                format: format!("{} placeholder", provider.label()),
                reason: "cloud placeholder is unhydrated; open or export to download".into(),
            }),
        });
    }
    let decoded = fotella_image::decode_file(path).map_err(|e| ThumbError::Decode {
        path: path.to_path_buf(),
        source: Box::new(e),
    })?;
    thumbnail_from_rgba(&decoded.rgba, decoded.width, decoded.height, box_edge, path)
}

/// Compute the fitted dimensions for an image of `w`x`h` inside a square box of
/// edge `box_edge`, preserving aspect ratio and never upscaling.
fn fit_box(w: u32, h: u32, box_edge: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (box_edge, box_edge);
    }
    if w <= box_edge && h <= box_edge {
        return (w, h);
    }
    let scale = (box_edge as f64 / w as f64).min(box_edge as f64 / h as f64);
    let tw = (w as f64 * scale).round() as u32;
    let th = (h as f64 * scale).round() as u32;
    (tw.max(1), th.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn key_changes_with_mtime() {
        let p = Path::new("/photos/a.jpg");
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(2000);
        assert_ne!(
            ThumbKey::new(p, Some(t0), 256),
            ThumbKey::new(p, Some(t1), 256)
        );
    }

    #[test]
    fn key_changes_with_size_and_path() {
        let t = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1000));
        let a = ThumbKey::new(Path::new("/photos/a.jpg"), t, 256);
        let b = ThumbKey::new(Path::new("/photos/a.jpg"), t, 128);
        let c = ThumbKey::new(Path::new("/photos/b.jpg"), t, 256);
        assert_ne!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn key_is_stable_for_same_inputs() {
        let p = Path::new("/photos/a.jpg");
        let t = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1000));
        assert_eq!(ThumbKey::new(p, t, 256), ThumbKey::new(p, t, 256));
    }

    #[test]
    fn key_byte_round_trip() {
        let k = ThumbKey {
            hi: 0x0123_4567_89ab_cdef,
            lo: 0xfedc_ba98_7654_3210,
        };
        assert_eq!(ThumbKey::from_bytes(k.to_bytes()), k);
    }

    #[test]
    fn fit_box_preserves_aspect_and_never_upscales() {
        assert_eq!(fit_box(1000, 500, 256), (256, 128));
        assert_eq!(fit_box(500, 1000, 256), (128, 256));
        // Smaller than box: unchanged, no upscale.
        assert_eq!(fit_box(100, 80, 256), (100, 80));
    }

    #[test]
    fn generate_from_rgba_fits_box() {
        // A 400x200 opaque image scaled into a 100 box -> 100x50.
        let w = 400u32;
        let h = 200u32;
        let rgba = vec![200u8; (w * h * 4) as usize];
        let thumb = thumbnail_from_rgba(&rgba, w, h, 100, Path::new("x.png")).unwrap();
        assert_eq!((thumb.width, thumb.height), (100, 50));
        assert!(!thumb.png.is_empty());
        // The PNG must itself decode back to those dimensions.
        let back = fotella_image::decode_bytes(&thumb.png, "thumb.png").unwrap();
        assert_eq!((back.width, back.height), (100, 50));
    }
}
