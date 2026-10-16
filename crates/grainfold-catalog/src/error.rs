//! Error types for `grainfold-catalog`.

use std::path::PathBuf;

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, CatalogError>;

/// Errors produced by scanning, indexing and sidecar handling.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// An I/O error, carrying the path it happened on where known.
    #[error("io error at {path}: {source}")]
    Io {
        /// Path the I/O error was observed on.
        path: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },

    /// An I/O error without an associated path.
    #[error("io error: {0}")]
    IoBare(#[from] std::io::Error),

    /// A SQLite error from the index layer.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// The `.picasa.ini` content was not valid UTF-8.
    ///
    /// Picasa writes `[encoding] utf8=1`, so a non-UTF-8 sidecar is malformed
    /// rather than a legacy codepage we must guess at.
    #[error("sidecar is not valid utf-8: {0}")]
    SidecarEncoding(#[from] std::str::Utf8Error),
}

impl CatalogError {
    /// Build an [`CatalogError::Io`] that remembers the path.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        CatalogError::Io {
            path: path.into(),
            source,
        }
    }
}
