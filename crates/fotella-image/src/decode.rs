//! JPEG, PNG, TIFF and WebP decode to RGBA8 via the `image` crate, for thumbnails
//! and the version 1 byte renderer. The float path reads native depth through
//! [`crate::source`] instead.
//!
//! The ratified design (section 2) requires that "a malformed image cannot take
//! down the application". The `image` crate decodes in safe Rust for these two
//! formats, so a corrupt file returns an [`ImageError::Decode`] rather than
//! panicking or aborting. The eventual crash-isolated decoder process (design
//! section 2) wraps this same entry point; keeping decode a pure function of
//! bytes makes that wrapping trivial and keeps the function cheap to call from
//! a worker thread.

use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use crate::error::{ImageError, Result};
use crate::ext::DECODABLE_EXTENSIONS;

/// A decoded image in memory: 8-bit RGBA, width and height in pixels.
///
/// RGBA8 is chosen because it is what both the thumbnail scaler and the GPU
/// upload path (wgpu, via iced) want, so there is one conversion at decode time
/// and none afterwards.
///
/// Pixels are always returned in *display order*: the EXIF orientation tag has
/// already been applied by the decode path, so `width`, `height` and `rgba`
/// describe the image as a viewer should see it, not as the sensor stored it.
/// A portrait photo shot on a camera held sideways comes back upright. The raw
/// EXIF value is preserved in [`DecodedImage::orientation`] for callers that
/// need to know what transform was applied (for example to avoid applying it a
/// second time when re-encoding with the metadata intact).
#[derive(Clone)]
pub struct DecodedImage {
    /// Width in pixels, in display order (after orientation is applied).
    pub width: u32,
    /// Height in pixels, in display order (after orientation is applied).
    pub height: u32,
    /// Row-major RGBA8 pixels in display order, length `width * height * 4`.
    pub rgba: Vec<u8>,
    /// The EXIF orientation tag (tag 0x112) that was read from the file and
    /// already applied to `rgba`, as a value in `1..=8`. `1` means no transform,
    /// and is also the value reported when a file carries no orientation tag or
    /// the tag was absent/invalid, because an untagged image is displayed as
    /// stored. See [the EXIF orientation reference][exif].
    ///
    /// [exif]: https://web.archive.org/web/20200412005226/https://www.impulseadventure.com/photo/exif-orientation.html
    pub orientation: u8,
}

impl std::fmt::Debug for DecodedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("orientation", &self.orientation)
            .field("rgba_len", &self.rgba.len())
            .finish()
    }
}

impl DecodedImage {
    /// Number of pixels in the image.
    pub fn pixel_count(&self) -> usize {
        self.width as usize * self.height as usize
    }
}

/// Lower-cased extension of a path, or empty string if it has none.
fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Decode a supported raster file from disk into [`DecodedImage`].
///
/// Returns [`ImageError::UnsupportedExtension`] without touching the disk if the
/// extension is not one we decode today, so a caller scanning a mixed folder can
/// cheaply route RAW and other formats to a placeholder. The format is chosen
/// from the file's content via `with_guessed_format`, not purely the extension,
/// so a mislabelled file still decodes if its bytes are a format we support.
pub fn decode_file(path: impl AsRef<Path>) -> Result<DecodedImage> {
    let path = path.as_ref();
    let ext = ext_of(path);
    if !DECODABLE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(ImageError::UnsupportedExtension {
            path: path.to_path_buf(),
            ext,
        });
    }

    let bytes = std::fs::read(path).map_err(|e| ImageError::io(path, e))?;
    decode_bytes(&bytes, path)
}

/// [`decode_file`] under the shared memory governor. The header is read
/// first for the dimensions and native pixel layout, and the decode's
/// buffers are leased before any of them is allocated: the file's bytes, the
/// native decoded frame, an orientation copy of it, and the RGBA8 result.
/// Once the decode returns only the RGBA8 result is alive, so the lease
/// shrinks to it and stays with the caller for as long as the pixels are
/// kept. The decode holds the governor's job lock shared, so a job whose plan
/// serializes decode and render does not overlap it.
pub fn decode_file_governed(
    path: impl AsRef<Path>,
    governor: &fotella_core::MemoryGovernor,
) -> Result<(DecodedImage, fotella_core::MemoryLease)> {
    let path = path.as_ref();
    let ext = ext_of(path);
    if !DECODABLE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(ImageError::UnsupportedExtension {
            path: path.to_path_buf(),
            ext,
        });
    }
    let _job = governor.shared_job();
    let file_bytes = std::fs::metadata(path)
        .map_err(|e| ImageError::io(path, e))?
        .len();
    let (width, height, native) = if matches!(ext.as_str(), "heic" | "heif" | "hif") {
        let bytes = std::fs::read(path).map_err(|e| ImageError::io(path, e))?;
        let header = crate::heif::parse_heif_header(&bytes, path)?;
        (header.width, header.height, 4u64)
    } else {
        let decoder = ImageReader::open(path)
            .map_err(|e| ImageError::io(path, e))?
            .with_guessed_format()
            .map_err(|e| ImageError::io(path, e))?
            .into_decoder()
            .map_err(|e| ImageError::decode(path, e))?;
        let (w, h) = decoder.dimensions();
        (w, h, u64::from(decoder.color_type().bytes_per_pixel()))
    };
    let pixels = u64::from(width) * u64::from(height);
    let refuse = |source| ImageError::Memory {
        path: path.to_path_buf(),
        source,
    };
    let bound = native
        .checked_mul(2)
        .and_then(|n| n.checked_add(4))
        .and_then(|per_pixel| pixels.checked_mul(per_pixel))
        .and_then(|bytes| bytes.checked_add(file_bytes))
        .ok_or(refuse(fotella_core::MemoryError::ArithmeticOverflow {
            context: "decode lease",
        }))?;
    let mut lease = governor
        .try_acquire(fotella_core::MemoryKind::Decode, bound)
        .map_err(refuse)?;
    let decoded = decode_file(path)?;
    lease.shrink_to((decoded.rgba.len() as u64).min(bound));
    Ok((decoded, lease))
}

/// Decode supported raster bytes already in memory. `path` is used only for error
/// context. This is the entry point a crash-isolated worker would call with
/// bytes it read itself.
///
/// The returned pixels are in display order: the EXIF orientation tag (if any)
/// is read from the file and applied here, so every caller gets an upright
/// image without each having to repeat the orientation dance. The applied
/// orientation is reported in [`DecodedImage::orientation`].
pub fn decode_bytes(bytes: &[u8], path: impl Into<PathBuf>) -> Result<DecodedImage> {
    let path = path.into();
    if crate::ext::detect_kind(bytes) == Some(crate::ext::DetectedKind::Heif) {
        return crate::heif::decode_heif_bytes(bytes, &path);
    }
    let cursor = std::io::Cursor::new(bytes);
    let reader = ImageReader::new(cursor)
        .with_guessed_format()
        .map_err(|e| ImageError::io(&path, e))?;

    // Feature unification can compile codecs that this crate has not enabled
    // for its own contract. Keep this entry point pinned to the four reviewed
    // raster formats even when another workspace dependency enables more.
    match reader.format() {
        Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Tiff | ImageFormat::WebP) => {}
        Some(format) => {
            return Err(ImageError::UnsupportedFormat {
                path,
                format: format!("{format:?}"),
                reason: "the byte decoder enables JPEG, PNG, TIFF and WebP only".into(),
            });
        }
        // Let the decoder classify unknown or malformed bytes as its existing
        // recoverable Io/Decode error. Known formats outside the contract are
        // still refused above before decoding.
        None => {}
    }

    // Decode through an explicit decoder so the EXIF orientation can be read
    // before the pixels are produced. `ImageReader::decode` does not apply
    // orientation, which is the whole bug this path exists to fix: the JPEG and
    // PNG decoders in the `image` crate parse the orientation tag (tag 0x112)
    // but only `apply_orientation` acts on it.
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| ImageError::decode(&path, e))?;
    // `orientation()` falls back to `Orientation::NoTransforms` when the file
    // carries no EXIF or the tag is absent/invalid, so an untagged image stays
    // as stored. We still record its EXIF value (1) for the caller.
    let orientation = decoder
        .orientation()
        .map_err(|e| ImageError::decode(&path, e))?;
    let mut dynimg =
        DynamicImage::from_decoder(decoder).map_err(|e| ImageError::decode(&path, e))?;
    dynimg.apply_orientation(orientation);

    let rgba = dynimg.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    Ok(DecodedImage {
        width,
        height,
        rgba: rgba.into_raw(),
        orientation: orientation.to_exif(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    /// Build a small gradient image and encode it to the given format in memory.
    /// JPEG has no alpha channel, so for JPEG the image is flattened to RGB
    /// before encoding; the encoder rejects RGBA8 input.
    fn encode_fixture(w: u32, h: u32, format: ImageFormat) -> Vec<u8> {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let r = (x * 255 / w.max(1)) as u8;
                let g = (y * 255 / h.max(1)) as u8;
                img.put_pixel(x, y, Rgba([r, g, 128, 255]));
            }
        }
        let dynimg = DynamicImage::ImageRgba8(img);
        let mut buf = Vec::new();
        match format {
            ImageFormat::Jpeg => {
                // Flatten to RGB8: JPEG cannot carry an alpha channel.
                let rgb = dynimg.to_rgb8();
                rgb.write_to(&mut Cursor::new(&mut buf), format).unwrap();
            }
            ImageFormat::WebP => dynimg.write_to(&mut Cursor::new(&mut buf), format).unwrap(),
            _ => {
                dynimg.write_to(&mut Cursor::new(&mut buf), format).unwrap();
            }
        }
        buf
    }

    #[test]
    fn decodes_png_bytes_to_rgba() {
        let bytes = encode_fixture(16, 10, ImageFormat::Png);
        let img = decode_bytes(&bytes, "fixture.png").unwrap();
        assert_eq!(img.width, 16);
        assert_eq!(img.height, 10);
        assert_eq!(img.rgba.len(), 16 * 10 * 4);
        // PNG is lossless, so the top-left pixel must be exactly what we wrote.
        assert_eq!(&img.rgba[0..4], &[0, 0, 128, 255]);
    }

    #[test]
    fn decodes_jpeg_bytes_to_rgba() {
        let bytes = encode_fixture(32, 24, ImageFormat::Jpeg);
        let img = decode_bytes(&bytes, "fixture.jpg").unwrap();
        assert_eq!(img.width, 32);
        assert_eq!(img.height, 24);
        assert_eq!(img.rgba.len(), 32 * 24 * 4);
        // JPEG is lossy so we do not assert exact pixels, only that alpha is
        // opaque since the source was opaque.
        assert_eq!(img.rgba[3], 255);
    }

    #[test]
    fn decodes_webp_bytes_to_rgba() {
        let bytes = encode_fixture(16, 10, ImageFormat::WebP);
        let img = decode_bytes(&bytes, "fixture.webp").unwrap();
        assert_eq!((img.width, img.height), (16, 10));
        assert_eq!(img.rgba.len(), 16 * 10 * 4);
    }

    #[test]
    fn decode_file_round_trips_from_disk() {
        let dir = tempdir();
        let path = dir.join("round.png");
        std::fs::write(&path, encode_fixture(8, 8, ImageFormat::Png)).unwrap();
        let img = decode_file(&path).unwrap();
        assert_eq!((img.width, img.height), (8, 8));
    }

    #[test]
    fn unsupported_extension_does_not_touch_disk() {
        // A path that does not exist: if the function read it first it would be
        // an Io error. It must be UnsupportedExtension instead, proving the
        // extension gate runs before any file access.
        let err = decode_file("/no/such/file.cr2").unwrap_err();
        matches!(err, ImageError::UnsupportedExtension { .. })
            .then_some(())
            .expect("expected UnsupportedExtension");
    }

    #[test]
    fn malformed_bytes_are_a_recoverable_error_not_a_panic() {
        // Garbage that is not any image format. Must return Err, never panic.
        let garbage = vec![0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        let err = decode_bytes(&garbage, "junk.png").unwrap_err();
        // Could be classified as Io (format guess failed) or Decode; both are
        // recoverable error variants, which is the property under test.
        assert!(matches!(
            err,
            ImageError::Io { .. } | ImageError::Decode { .. }
        ));
    }

    #[test]
    fn refuses_feature_unified_formats_outside_the_decode_contract() {
        // QOI may be linked by another workspace dependency, but is still
        // recognition-only for this decode entry point.
        let err = decode_bytes(b"qoif\0\0\0\x01", "outside.qoi").unwrap_err();
        assert!(matches!(
            err,
            ImageError::UnsupportedFormat { format, .. } if format == "Qoi"
        ));
    }

    #[test]
    fn mislabelled_png_as_jpg_still_decodes_by_content() {
        // Bytes are PNG, extension says jpg. with_guessed_format reads the magic
        // bytes, so this still decodes.
        let bytes = encode_fixture(4, 4, ImageFormat::Png);
        let img = decode_bytes(&bytes, "actually.jpg").unwrap();
        assert_eq!((img.width, img.height), (4, 4));
    }

    // ---- EXIF orientation matrix ----
    //
    // Eight asymmetric fixtures, one per EXIF orientation value 1..=8, each the
    // SAME scene stored under a different orientation tag. Decoding every one
    // must yield the identical canonical (display-order) image. These tests
    // fail on a decode path that ignores orientation: the untransformed
    // fixtures for 2..=8 come back rotated or flipped, and both the corner
    // assertions and the whole-image comparison catch it. The fixture bytes are
    // built by a hand-written coordinate map (not by the crate's own
    // `apply_orientation`), so the fixtures are an independent oracle rather
    // than a tautology against the code under test.

    /// The canonical scene in display order: an asymmetric `W x H` gradient
    /// where every pixel encodes its own `(x, y)`, so any rotation, flip or
    /// transpose produces a visibly different buffer. Non-square so a
    /// width/height swap (orientations 5..=8) cannot hide.
    fn canonical_display(w: u32, h: u32) -> Vec<[u8; 4]> {
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                px.push([(x * 37 + 5) as u8, (y * 37 + 5) as u8, 150, 255]);
            }
        }
        px
    }

    /// A stored-coordinate mapping: `(display_x, display_y, W, H) ->
    /// (stored_x, stored_y)`. Aliased so clippy's `type_complexity` lint stays
    /// quiet under `-D warnings`.
    type CoordMap = fn(u32, u32, u32, u32) -> (u32, u32);

    /// Map a display coordinate to the stored coordinate for EXIF orientation
    /// `n`, and report the stored dimensions. This is the EXIF orientation
    /// definition written out directly, independent of the `image` crate.
    fn stored_dims_and_map(n: u8, w: u32, h: u32) -> (u32, u32, CoordMap) {
        // Each closure takes (display_x, display_y, W, H) -> (stored_x, stored_y).
        match n {
            1 => (w, h, |x, y, _w, _h| (x, y)),
            2 => (w, h, |x, y, w, _h| (w - 1 - x, y)),
            3 => (w, h, |x, y, w, h| (w - 1 - x, h - 1 - y)),
            4 => (w, h, |x, y, _w, h| (x, h - 1 - y)),
            5 => (h, w, |x, y, _w, _h| (y, x)),
            6 => (h, w, |x, y, w, _h| (y, w - 1 - x)),
            7 => (h, w, |x, y, w, h| (h - 1 - y, w - 1 - x)),
            8 => (h, w, |x, y, _w, h| (h - 1 - y, x)),
            other => panic!("orientation out of range: {other}"),
        }
    }

    /// A little-endian TIFF EXIF chunk carrying exactly one IFD entry, the
    /// orientation tag (0x112) set to `n`. This is the minimum a decoder needs
    /// to report an orientation; we build it by hand so no helper crate or
    /// checked-in blob is required.
    fn exif_orientation_chunk(n: u16) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&[0x49, 0x49, 42, 0]); // "II" little-endian, magic 42
        v.extend_from_slice(&8u32.to_le_bytes()); // IFD0 begins at offset 8
        v.extend_from_slice(&1u16.to_le_bytes()); // one directory entry
        v.extend_from_slice(&0x0112u16.to_le_bytes()); // tag: Orientation
        v.extend_from_slice(&3u16.to_le_bytes()); // type: SHORT
        v.extend_from_slice(&1u32.to_le_bytes()); // count: 1
        v.extend_from_slice(&n.to_le_bytes()); // value
        v.extend_from_slice(&0u16.to_le_bytes()); // pad the 4-byte value field
        v.extend_from_slice(&0u32.to_le_bytes()); // next IFD: none
        v
    }

    /// Encode one fixture: take the canonical display image, write it out in the
    /// STORED layout for orientation `n`, and tag the PNG with orientation `n`.
    fn fixture_png(n: u8, w: u32, h: u32) -> Vec<u8> {
        use image::codecs::png::PngEncoder;
        use image::{ExtendedColorType, ImageEncoder};

        let display = canonical_display(w, h);
        let (sw, sh, map) = stored_dims_and_map(n, w, h);
        let mut stored = vec![0u8; (sw * sh * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = map(x, y, w, h);
                let si = ((sy * sw + sx) * 4) as usize;
                stored[si..si + 4].copy_from_slice(&display[(y * w + x) as usize]);
            }
        }
        let mut buf = Vec::new();
        let mut enc = PngEncoder::new(&mut buf);
        enc.set_exif_metadata(exif_orientation_chunk(n as u16))
            .unwrap();
        enc.write_image(&stored, sw, sh, ExtendedColorType::Rgba8)
            .unwrap();
        buf
    }

    #[test]
    fn orientation_tag_is_read_and_reported() {
        // Every fixture reports the EXIF value it was tagged with.
        for n in 1u8..=8 {
            let bytes = fixture_png(n, 2, 3);
            let img = decode_bytes(&bytes, format!("orient_{n}.png")).unwrap();
            assert_eq!(img.orientation, n, "decoded orientation must echo the tag");
        }
    }

    #[test]
    fn all_eight_orientations_decode_to_the_same_display_image() {
        let (w, h) = (2u32, 3u32);
        let expected = canonical_display(w, h);
        for n in 1u8..=8 {
            let bytes = fixture_png(n, w, h);
            let img = decode_bytes(&bytes, format!("orient_{n}.png")).unwrap();

            // Dimensions must be in display order regardless of how the file
            // stored them (5..=8 store transposed).
            assert_eq!(
                (img.width, img.height),
                (w, h),
                "orientation {n}: dimensions must be display-order"
            );

            // Whole-image equality: every pixel must land where the canonical
            // display image has it. This is the orientation matrix assertion.
            let got: Vec<[u8; 4]> = img.rgba.as_chunks::<4>().0.to_vec();
            assert_eq!(
                got, expected,
                "orientation {n}: pixels not in display order"
            );

            // The explicit corner assertion the task calls for: display (0,0).
            assert_eq!(
                &img.rgba[0..4],
                &expected[0][..],
                "orientation {n}: top-left corner pixel wrong"
            );
        }
    }

    /// Minimal unique temp dir without pulling a dev-dependency. Uses a
    /// per-process atomic counter alongside the clock so parallel test threads
    /// cannot collide on a fast machine (the nanosecond clock alone can).
    fn tempdir() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        let unique = format!(
            "fotella-image-test-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = base.join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
