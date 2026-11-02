//! Typed errors for the thumbnail crate.

use std::path::PathBuf;

/// Result alias used throughout `fotella-thumb`.
pub type Result<T> = std::result::Result<T, ThumbError>;

/// Everything that can go wrong generating or caching a thumbnail.
#[derive(Debug, thiserror::Error)]
pub enum ThumbError {
    /// An I/O error touching the source image or the cache files.
    #[error("io on {path}: {source}")]
    Io {
        /// Path involved.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Decoding the source image failed. Propagated from `fotella-image`.
    #[error("decoding source {path}: {source}")]
    Decode {
        /// Source image path.
        path: PathBuf,
        /// Underlying decode error.
        /// Boxed so `ThumbError` stays under clippy's `result_large_err` threshold on Windows, where `PathBuf` is 32 bytes.
        #[source]
        source: Box<fotella_image::ImageError>,
    },

    /// Encoding the scaled thumbnail to PNG for the pack failed.
    #[error("encoding thumbnail for {path}: {source}")]
    Encode {
        /// Source image path.
        path: PathBuf,
        /// Underlying encode error.
        /// Boxed so `ThumbError` stays under clippy's `result_large_err` threshold on Windows, where `PathBuf` is 32 bytes.
        #[source]
        source: Box<image::ImageError>,
    },

    /// The cache index or pack file was malformed. A corrupt cache is never
    /// fatal: the design treats thumbnails as a rebuildable cache, so the
    /// caller is expected to discard and rebuild. This error reports the cause.
    #[error("corrupt thumbnail cache: {0}")]
    CorruptCache(String),
}

impl ThumbError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        ThumbError::Io {
            path: path.into(),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_error_is_small() {
        assert!(
            std::mem::size_of::<ThumbError>() <= 64,
            "ThumbError is {} bytes",
            std::mem::size_of::<ThumbError>()
        );
    }

    #[test]
    fn messages_unchanged() {
        let io = ThumbError::Io {
            path: "a/b.jpg".into(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "gone"),
        };
        assert_eq!(io.to_string(), "io on a/b.jpg: gone");

        let corrupt = ThumbError::CorruptCache("bad index".into());
        assert_eq!(corrupt.to_string(), "corrupt thumbnail cache: bad index");

        let inner_err = fotella_image::ImageError::UnsupportedExtension {
            path: "a/b.jpg".into(),
            ext: "jpg".into(),
        };
        let inner = inner_err.to_string();
        let decode = ThumbError::Decode {
            path: "a/b.jpg".into(),
            source: Box::new(inner_err),
        };
        assert_eq!(
            decode.to_string(),
            format!("decoding source a/b.jpg: {inner}")
        );
        assert_eq!(
            std::error::Error::source(&decode).unwrap().to_string(),
            inner
        );
    }
}
