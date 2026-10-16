//! Typed errors for the thumbnail crate.

use std::path::PathBuf;

/// Result alias used throughout `grainfold-thumb`.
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

    /// Decoding the source image failed. Propagated from `grainfold-image`.
    #[error("decoding source {path}: {source}")]
    Decode {
        /// Source image path.
        path: PathBuf,
        /// Underlying decode error.
        #[source]
        source: grainfold_image::ImageError,
    },

    /// Encoding the scaled thumbnail to PNG for the pack failed.
    #[error("encoding thumbnail for {path}: {source}")]
    Encode {
        /// Source image path.
        path: PathBuf,
        /// Underlying encode error.
        #[source]
        source: image::ImageError,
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
