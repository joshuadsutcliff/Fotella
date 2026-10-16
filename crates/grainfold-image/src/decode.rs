//! JPEG and PNG decode via the `image` crate.
//!
//! The ratified design (section 2) requires that "a malformed image cannot take
//! down the application". The `image` crate decodes in safe Rust for these two
//! formats, so a corrupt file returns an [`ImageError::Decode`] rather than
//! panicking or aborting. The eventual crash-isolated decoder process (design
//! section 2) wraps this same entry point; keeping decode a pure function of
//! bytes makes that wrapping trivial and keeps the function cheap to call from
//! a worker thread.

use std::path::{Path, PathBuf};

use image::ImageReader;

use crate::error::{ImageError, Result};
use crate::ext::DECODABLE_EXTENSIONS;

/// A decoded image in memory: 8-bit RGBA, width and height in pixels.
///
/// RGBA8 is chosen because it is what both the thumbnail scaler and the GPU
/// upload path (wgpu, via iced) want, so there is one conversion at decode time
/// and none afterwards.
#[derive(Clone)]
pub struct DecodedImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major RGBA8 pixels, length `width * height * 4`.
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for DecodedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodedImage")
            .field("width", &self.width)
            .field("height", &self.height)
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

/// Decode a JPEG or PNG file from disk into [`DecodedImage`].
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

/// Decode JPEG or PNG bytes already in memory. `path` is used only for error
/// context. This is the entry point a crash-isolated worker would call with
/// bytes it read itself.
pub fn decode_bytes(bytes: &[u8], path: impl Into<PathBuf>) -> Result<DecodedImage> {
    let path = path.into();
    let cursor = std::io::Cursor::new(bytes);
    let reader = ImageReader::new(cursor)
        .with_guessed_format()
        .map_err(|e| ImageError::io(&path, e))?;

    let dynimg = reader.decode().map_err(|e| ImageError::decode(&path, e))?;
    let rgba = dynimg.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    Ok(DecodedImage {
        width,
        height,
        rgba: rgba.into_raw(),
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
    fn mislabelled_png_as_jpg_still_decodes_by_content() {
        // Bytes are PNG, extension says jpg. with_guessed_format reads the magic
        // bytes, so this still decodes.
        let bytes = encode_fixture(4, 4, ImageFormat::Png);
        let img = decode_bytes(&bytes, "actually.jpg").unwrap();
        assert_eq!((img.width, img.height), (4, 4));
    }

    /// Minimal unique temp dir without pulling a dev-dependency. Uses a
    /// per-process atomic counter alongside the clock so parallel test threads
    /// cannot collide on a fast machine (the nanosecond clock alone can).
    fn tempdir() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        let unique = format!(
            "grainfold-image-test-{}-{}-{}",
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
