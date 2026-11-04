//! Watcher event vocabulary (Phase 3 contract section 9).
//!
//! The watcher itself is P3-I4. This module freezes the event type it emits
//! and the single predicate that decides which names it never emits.

use std::path::{Path, PathBuf};

use crate::import::is_staging_name;
use crate::library::{RootId, ROOT_MARKER_NAME};
use crate::scan::{admit, Admission};

/// Prefix of a sidecar temporary, `.fotella.ini.<pid>-<n>.tmp` (contract
/// section 9, matching the sidecar sweep form).
pub const SIDECAR_TEMP_PREFIX: &str = ".fotella.ini.";

/// Suffix of a sidecar temporary (contract section 9).
pub const SIDECAR_TEMP_SUFFIX: &str = ".tmp";

/// One watcher event for one root (contract section 9). Paths are absolute and
/// under the event's root. Ordering holds within one root, never across roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchEvent {
    /// The root the event belongs to.
    pub root: RootId,
    /// What happened.
    pub kind: WatchKind,
}

/// The nine watcher event kinds, and nothing else (contract section 9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchKind {
    /// A file appeared. The consumer stats it and upserts it if
    /// [`watch_admits`] accepts it, which applies the same `admit` rule as
    /// `Scanner`.
    Created {
        /// The new file.
        path: PathBuf,
    },
    /// A file changed. A changed length or mtime queues a rehash.
    Modified {
        /// The changed file.
        path: PathBuf,
    },
    /// A file went away. The row is marked missing, and nothing is pruned
    /// while the root is unavailable.
    Removed {
        /// The removed file.
        path: PathBuf,
    },
    /// A paired rename, applied with `CatalogIndex::move_path(from, to)`.
    Renamed {
        /// The old path.
        from: PathBuf,
        /// The new path.
        to: PathBuf,
    },
    /// An unpaired rename source, treated as `Removed`.
    RenamedFrom {
        /// The old path.
        path: PathBuf,
    },
    /// An unpaired rename target, treated as `Created`.
    RenamedTo {
        /// The new path.
        path: PathBuf,
    },
    /// Events were lost, so the whole root is rescanned.
    Overflow,
    /// The root became unavailable.
    RootLost,
    /// The marker reappeared, possibly at a new path.
    RootFound {
        /// The directory now carrying the marker.
        path: PathBuf,
    },
}

/// True when the watcher must never emit an event for a file of this name
/// (contract section 9): a staging file (section 11), a sidecar temporary
/// `.fotella.ini.<pid>-<n>.tmp` (matched as the sidecar sweep matches it, by
/// prefix and suffix), or the root marker `.fotella-root`. Excluded and export
/// directories are path rules, decided by the caller, not by this name check.
pub fn is_watch_ignored(name: &str) -> bool {
    is_staging_name(name)
        || (name.starts_with(SIDECAR_TEMP_PREFIX) && name.ends_with(SIDECAR_TEMP_SUFFIX))
        || name == ROOT_MARKER_NAME
}

/// The watcher's admission: `None` for a name the watcher never emits
/// ([`is_watch_ignored`]), else the shared [`admit`] decision `Scanner` uses.
/// There is no watcher loop yet (P3-I4), so this is its admission rule.
pub fn watch_admits(path: &Path) -> Option<Admission> {
    let name = path.file_name().map(|n| n.to_string_lossy());
    if name.as_deref().is_some_and(is_watch_ignored) {
        return None;
    }
    admit(path)
}
