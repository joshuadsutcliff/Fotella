//! Error types for `fotella-catalog`.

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

    /// The legacy sidecar content was not valid UTF-8.
    ///
    /// the legacy app writes `[encoding] utf8=1`, so a non-UTF-8 sidecar is malformed
    /// rather than a legacy codepage we must guess at.
    #[error("sidecar is not valid utf-8: {0}")]
    SidecarEncoding(#[from] std::str::Utf8Error),

    /// A prune was refused because a catalog root is unavailable.
    ///
    /// An unavailable root (an unmounted external volume, a renamed or deleted
    /// directory) would make every photo beneath it read as absent, so an
    /// existence-based prune would delete the whole subtree. Pruning refuses in
    /// that case rather than destroy index rows for files that are merely
    /// unreachable. See [`crate::CatalogIndex::prune_missing`].
    #[error("refusing to prune: catalog root is unavailable: {root}")]
    RootUnavailable {
        /// The root that was missing or not a directory.
        root: PathBuf,
    },

    /// A set-based prune was refused because the keep set was empty.
    ///
    /// An empty keep set almost always means the scan that produced it failed
    /// or was interrupted, not that every photo was genuinely deleted. Honouring
    /// it would wipe the index. Pruning refuses instead; a caller that really
    /// does want to empty the index should drop and rebuild it explicitly. See
    /// [`crate::CatalogIndex::prune_to_paths`].
    #[error(
        "refusing to prune: keep set is empty (a scan that found nothing must not wipe the index)"
    )]
    EmptyKeepSet,

    /// The index file was written by a newer Fotella. It was opened read-only
    /// to learn this and left untouched.
    #[error(
        "index schema version {found} is newer than supported version {supported}; the file was left untouched"
    )]
    SchemaTooNew {
        /// `PRAGMA user_version` found in the file.
        found: i32,
        /// The newest version this build understands.
        supported: i32,
    },

    /// The index file is not a Fotella index this build can upgrade. It was
    /// opened read-only to learn this and left untouched.
    #[error("index file is unusable ({reason}); the file was left untouched")]
    SchemaUnusable {
        /// Why the file was refused.
        reason: String,
    },

    /// A move was refused because the destination path is already indexed.
    #[error("refusing to move: destination is already indexed: {path}")]
    PathAlreadyIndexed {
        /// The destination path.
        path: String,
    },

    /// A walk ended early, so [`crate::Scanner::scan`] refuses to return a
    /// partial list (contract section 10).
    #[error("scan stopped early ({stop:?}) after {walked} entries")]
    ScanStopped {
        /// Why the walk ended.
        stop: crate::scan::ScanStop,
        /// Entries walked before it ended.
        walked: u64,
    },
}

impl CatalogError {
    /// Whether SQLite reported the file as damaged or as not a database at
    /// all (`SQLITE_CORRUPT` or `SQLITE_NOTADB`).
    pub fn is_corruption(&self) -> bool {
        matches!(
            self,
            CatalogError::Sqlite(rusqlite::Error::SqliteFailure(e, _))
                if matches!(
                    e.code,
                    rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
                )
        )
    }

    /// Build an [`CatalogError::Io`] that remembers the path.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        CatalogError::Io {
            path: path.into(),
            source,
        }
    }
}
