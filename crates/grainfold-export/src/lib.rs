//! Encode edited RGBA8 pixels as a new JPEG or PNG file.

use std::error::Error;
use std::fmt;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};

/// The file format to encode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExportFormat {
    /// Lossy JPEG with a fixed quality of 90. Alpha is discarded because JPEG
    /// has no alpha channel.
    Jpeg,
    /// Lossless RGBA PNG.
    Png,
}

/// A recoverable export failure.
#[derive(Debug)]
pub enum ExportError {
    /// The RGBA slice does not contain exactly four bytes per pixel.
    InvalidBufferLength {
        /// Image width supplied by the caller.
        width: u32,
        /// Image height supplied by the caller.
        height: u32,
        /// Required RGBA byte count, if it can be represented as `u64`.
        expected: Option<u64>,
        /// Actual byte count.
        actual: usize,
    },
    /// The destination already exists and was left untouched.
    DestinationExists {
        /// Path that export refused to replace.
        path: PathBuf,
    },
    /// The codec rejected the image.
    Encode {
        /// Requested output format.
        format: ExportFormat,
        /// Underlying codec error.
        source: image::ImageError,
    },
    /// The destination could not be created or written.
    Io {
        /// Destination path.
        path: PathBuf,
        /// Underlying filesystem error.
        source: std::io::Error,
    },
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBufferLength {
                width,
                height,
                expected,
                actual,
            } => match expected {
                Some(expected) => write!(
                    f,
                    "invalid RGBA buffer length for {width}x{height}: expected {expected} bytes, got {actual}"
                ),
                None => write!(
                    f,
                    "RGBA buffer length for {width}x{height} exceeds the supported size; got {actual} bytes"
                ),
            },
            Self::DestinationExists { path } => {
                write!(f, "export destination already exists: {}", path.display())
            }
            Self::Encode { format, source } => {
                write!(f, "encoding {format:?} export: {source}")
            }
            Self::Io { path, source } => write!(f, "writing {}: {source}", path.display()),
        }
    }
}

impl Error for ExportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Encode { source, .. } => Some(source),
            Self::Io { source, .. } => Some(source),
            Self::InvalidBufferLength { .. } | Self::DestinationExists { .. } => None,
        }
    }
}

/// Write an RGBA8 image to a new file.
///
/// The destination is opened with the operating system's exclusive-create
/// operation. If anything already occupies `path`, this function returns
/// [`ExportError::DestinationExists`] without changing its contents.
pub fn export_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
) -> Result<(), ExportError> {
    validate_buffer(width, height, rgba)?;
    let encoded = encode_rgba(width, height, rgba, format)?;

    let mut file = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(ExportError::DestinationExists {
                path: path.to_owned(),
            });
        }
        Err(source) => {
            return Err(ExportError::Io {
                path: path.to_owned(),
                source,
            });
        }
    };

    file.write_all(&encoded).map_err(|source| ExportError::Io {
        path: path.to_owned(),
        source,
    })
}

fn validate_buffer(width: u32, height: u32, rgba: &[u8]) -> Result<(), ExportError> {
    let expected = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4));

    if expected != Some(rgba.len() as u64) {
        return Err(ExportError::InvalidBufferLength {
            width,
            height,
            expected,
            actual: rgba.len(),
        });
    }

    Ok(())
}

fn encode_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
) -> Result<Vec<u8>, ExportError> {
    let mut encoded = Vec::new();
    let result = match format {
        ExportFormat::Png => {
            PngEncoder::new(&mut encoded).write_image(rgba, width, height, ExtendedColorType::Rgba8)
        }
        ExportFormat::Jpeg => {
            let (pixels, remainder) = rgba.as_chunks::<4>();
            debug_assert!(remainder.is_empty());
            let rgb: Vec<u8> = pixels
                .iter()
                .flat_map(|pixel| pixel[..3].iter().copied())
                .collect();
            JpegEncoder::new_with_quality(&mut encoded, 90).encode(
                &rgb,
                width,
                height,
                ExtendedColorType::Rgb8,
            )
        }
    };

    result.map_err(|source| ExportError::Encode { format, source })?;
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageReader;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let unique = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("grainfold-export-{}-{unique}", std::process::id()));
            std::fs::create_dir(&path).expect("create test directory");
            Self(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> (u32, u32, Vec<u8>) {
        (
            2,
            2,
            vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 17, 34, 51, 0],
        )
    }

    #[test]
    fn refuses_to_overwrite_an_existing_file() {
        let dir = TempDir::new();
        let path = dir.join("existing.png");
        let sentinel = b"source photo must survive";
        std::fs::write(&path, sentinel).unwrap();
        let (width, height, rgba) = fixture();

        let error = export_rgba(width, height, &rgba, ExportFormat::Png, &path).unwrap_err();

        assert!(matches!(error, ExportError::DestinationExists { path: p } if p == path));
        assert_eq!(std::fs::read(&path).unwrap(), sentinel);
    }

    #[test]
    fn png_decodes_to_the_exact_exported_pixels() {
        let dir = TempDir::new();
        let path = dir.join("round-trip.png");
        let (width, height, rgba) = fixture();

        export_rgba(width, height, &rgba, ExportFormat::Png, &path).unwrap();
        let decoded = ImageReader::open(&path)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgba8();

        assert_eq!(decoded.dimensions(), (width, height));
        assert_eq!(decoded.into_raw(), rgba);
    }

    #[test]
    fn jpeg_writes_a_decodable_rgb_image() {
        let dir = TempDir::new();
        let path = dir.join("export.jpg");
        let (width, height, rgba) = fixture();

        export_rgba(width, height, &rgba, ExportFormat::Jpeg, &path).unwrap();
        let decoded = ImageReader::open(&path).unwrap().decode().unwrap();

        assert_eq!((decoded.width(), decoded.height()), (width, height));
    }

    #[test]
    fn invalid_buffer_is_a_typed_error_and_creates_no_file() {
        let dir = TempDir::new();
        let path = dir.join("invalid.png");

        let error = export_rgba(2, 2, &[0; 15], ExportFormat::Png, &path).unwrap_err();

        assert!(matches!(
            error,
            ExportError::InvalidBufferLength {
                expected: Some(16),
                actual: 15,
                ..
            }
        ));
        assert!(!path.exists());
    }
}
