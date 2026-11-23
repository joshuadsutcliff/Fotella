//! The watcher (Phase 3 contract section 9): its event vocabulary, the predicate
//! that decides which paths it never emits, and the engine behind `notify`.
//!
//! [`Translator`] turns what `notify` reports into [`WatchKind`]s. It has no
//! thread and takes the time as an argument, so every backend's event shape can
//! be fed to it on any platform. [`WatchService`] gives each root one thread that
//! feeds a translator from a real watcher and delivers to one bounded channel.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode, ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::device::{OsVolumes, VolumeSource};
use crate::error::Result as CatalogResult;
use crate::import::is_staging_name;
use crate::index::CatalogIndex;
use crate::library::{read_marker, LibraryRoot, RootId, LIBRARY_FILE_NAME, ROOT_MARKER_NAME};
use crate::scan::{
    admit, holds_root_marker, is_export_directory, Admission, ScanOptions, ScanStop, Scanner,
};

/// Prefix of a sidecar temporary, `.fotella.ini.<pid>-<n>.tmp` (contract
/// section 9, matching the sidecar sweep form).
pub const SIDECAR_TEMP_PREFIX: &str = ".fotella.ini.";

/// Suffix of a sidecar temporary (contract section 9).
pub const SIDECAR_TEMP_SUFFIX: &str = ".tmp";

/// How long half a rename waits for its other half (contract section 9.1).
pub const RENAME_PAIR_WINDOW: Duration = Duration::from_millis(250);

/// How often each root's marker is read (contract section 9.1).
pub const ROOT_PROBE_INTERVAL: Duration = Duration::from_secs(2);

/// The longest a root's thread sleeps between looks at its work (contract
/// section 9.1).
pub const ENGINE_TICK: Duration = Duration::from_millis(50);

/// Events one root's raw queue holds before a report is lost, and detected as
/// lost (contract section 9.1). A guard, not a measured capacity.
pub const RAW_QUEUE_EVENTS: usize = 16_384;

/// Events the one consumer channel holds before a root's thread waits (contract
/// section 9.1). A guard, not a measured capacity.
pub const WATCH_QUEUE_EVENTS: usize = 4_096;

/// Entries a new directory is walked for before the engine gives up and emits
/// `Overflow` (contract section 9). A guard, not a measured capacity.
pub const DIR_EXPAND_MAX_ENTRIES: u64 = 65_536;

/// Raw events taken from the queue per tick, so loss detection and the root
/// probe still run during a burst.
const RAW_BATCH_EVENTS: usize = 1_024;

/// How many trailing components of a lost root's path are tried on each mounted
/// volume (contract section 9.1).
const RELOCATE_MAX_SUFFIX: usize = 4;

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
    /// A media file appeared: [`watch_admits`] accepted it when it was emitted.
    /// A new directory arrives as one of these per file inside it.
    Created {
        /// The new file.
        path: PathBuf,
    },
    /// A media file changed. A changed length or mtime queues a rehash; a path
    /// with no row is handled as `Created`.
    Modified {
        /// The changed file.
        path: PathBuf,
    },
    /// A file or directory went away. No row is deleted for it: an absent file
    /// is hidden on read and the next complete pass relinks or prunes its row.
    Removed {
        /// The removed path.
        path: PathBuf,
    },
    /// A paired rename of a file or a directory, applied with [`apply_rename`].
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

impl WatchKind {
    /// What the consumer does with this event (contract section 9).
    pub fn action(&self) -> WatchAction {
        match self {
            WatchKind::Created { path } | WatchKind::RenamedTo { path } => {
                WatchAction::Upsert { path: path.clone() }
            }
            WatchKind::Modified { path } => WatchAction::Refresh { path: path.clone() },
            WatchKind::Removed { path } | WatchKind::RenamedFrom { path } => {
                WatchAction::MarkMissing { path: path.clone() }
            }
            WatchKind::Renamed { from, to } => WatchAction::Move {
                from: from.clone(),
                to: to.clone(),
            },
            WatchKind::Overflow => WatchAction::RescanRoot,
            WatchKind::RootLost => WatchAction::HoldRoot,
            WatchKind::RootFound { path } => {
                WatchAction::ReidentifyThenRescan { path: path.clone() }
            }
        }
    }
}

/// The consumer's action for each [`WatchKind`] (contract section 9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchAction {
    /// Stat the file, take its [`Admission`], upsert it.
    Upsert {
        /// The file.
        path: PathBuf,
    },
    /// Stat the file; a changed length or mtime queues a rehash, no row upserts.
    Refresh {
        /// The file.
        path: PathBuf,
    },
    /// Delete nothing. The row is reconciled by the next complete pass.
    MarkMissing {
        /// The file or directory.
        path: PathBuf,
    },
    /// [`apply_rename`], then as its result says.
    Move {
        /// The old path.
        from: PathBuf,
        /// The new path.
        to: PathBuf,
    },
    /// `Library::spawn_rescan_root` with `ScanOptions::library_default()`.
    RescanRoot,
    /// Report the root unavailable. Prune nothing under it.
    HoldRoot,
    /// `Library::add_root(path)` (contract section 8), then as for `RescanRoot`.
    ReidentifyThenRescan {
        /// The directory carrying the marker.
        path: PathBuf,
    },
}

/// What [`apply_rename`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameApplied {
    /// One file's row moved, keeping its id.
    File,
    /// A directory: this many rows under it moved, keeping their ids.
    Directory {
        /// Rows moved.
        rows: usize,
    },
    /// Nothing was indexed at `from`. The consumer upserts `to` if it is a file.
    NotIndexed,
}

/// Apply a [`WatchKind::Renamed`] (contract section 9): the file's row, or the
/// rows under a directory. `CatalogError::PathAlreadyIndexed` means the index and
/// the disk disagree, and the consumer rescans the root.
pub fn apply_rename(
    index: &mut CatalogIndex,
    from: &Path,
    to: &Path,
) -> CatalogResult<RenameApplied> {
    if index.move_path(from, to)? {
        return Ok(RenameApplied::File);
    }
    match index.rebase_root(from, to)? {
        0 => Ok(RenameApplied::NotIndexed),
        rows => Ok(RenameApplied::Directory { rows }),
    }
}

/// True when the watcher must never emit an event for a file of this name
/// (contract section 9): a staging file (section 11), a sidecar temporary
/// `.fotella.ini.<pid>-<n>.tmp` (matched as the sidecar sweep matches it, by
/// prefix and suffix), the root marker `.fotella-root`, the persisted set of
/// roots and its temporary, or a SQLite index and its companions, because
/// `--index` can place those under a root and every write would be sniffed,
/// or an export output stage `.fotella-output-<job>-<seq>.part`.
/// Excluded and export directories need more than a name:
/// [`is_watch_ignored_path`] applies them and calls this for each component.
pub fn is_watch_ignored(name: &str) -> bool {
    is_staging_name(name)
        || fotella_core::durable::is_output_staging_name(name)
        || (name.starts_with(SIDECAR_TEMP_PREFIX) && name.ends_with(SIDECAR_TEMP_SUFFIX))
        || name == ROOT_MARKER_NAME
        || name == LIBRARY_FILE_NAME
        || (name.starts_with('.')
            && name[1..].starts_with(LIBRARY_FILE_NAME)
            && name.ends_with(SIDECAR_TEMP_SUFFIX))
        || [".sqlite", ".sqlite-wal", ".sqlite-shm", ".sqlite-journal"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

/// The one test of whether a path under `root` is never emitted (contract section
/// 9): the root itself, a path outside it, any component [`is_watch_ignored`]
/// refuses, or a path at or inside an excluded directory, an export directory or
/// a nested root, as the walk prunes them. A name is read from `options`, a
/// directory's markers from the disk. A file whose own name matches an excluded
/// directory name is not refused; an absent path's type is unknown, so it is.
pub fn is_watch_ignored_path(root: &Path, path: &Path, options: &ScanOptions) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return true;
    };
    let names: Vec<_> = relative
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect();
    let Some((leaf, parents)) = names.split_last() else {
        return true;
    };
    if names.iter().any(|name| is_watch_ignored(name)) {
        return true;
    }
    if parents.iter().any(|n| options.is_excluded_dir_name(n)) {
        return true;
    }
    let leaf_type = entry_type(path);
    if leaf_type != EntryType::File && options.is_excluded_dir_name(leaf) {
        return true;
    }
    if is_export_directory(root) {
        return true;
    }
    let mut dir = root.to_path_buf();
    for name in parents {
        dir.push(&**name);
        if is_export_directory(&dir) || holds_root_marker(&dir) {
            return true;
        }
    }
    leaf_type == EntryType::Directory && (is_export_directory(path) || holds_root_marker(path))
}

/// The watcher's admission: `None` for a name the watcher never emits
/// ([`is_watch_ignored`]), else the shared [`admit`] decision `Scanner` uses.
pub fn watch_admits(path: &Path) -> Option<Admission> {
    let name = path.file_name().map(|n| n.to_string_lossy());
    if name.as_deref().is_some_and(is_watch_ignored) {
        return None;
    }
    let types = fotella_core::active_file_types();
    admit(path).filter(|a| fotella_image::extension_allowed(&types, &a.extension))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryType {
    Absent,
    File,
    Directory,
    /// A symlink or a special file. A scan yields neither as a photo.
    Other,
}

/// `lstat`, so a symlink is not followed, as the walk does not follow one.
fn entry_type(path: &Path) -> EntryType {
    match fs::symlink_metadata(path) {
        Err(_) => EntryType::Absent,
        Ok(meta) if meta.is_dir() => EntryType::Directory,
        Ok(meta) if meta.is_file() => EntryType::File,
        Ok(_) => EntryType::Other,
    }
}

/// One place in a root's output order. A held half keeps its place, so nothing
/// behind it overtakes it (contract section 9.1).
#[derive(Debug)]
enum Slot {
    Ready(WatchKind),
    From {
        path: PathBuf,
        tracker: Option<usize>,
        at: Instant,
    },
    To {
        path: PathBuf,
        at: Instant,
    },
}

/// Turns one root's `notify` events into [`WatchKind`]s (contract section 9.1).
/// Public as a test seam: the event shapes of all three backends can be fed to it
/// on any platform.
#[doc(hidden)]
pub struct Translator {
    id: RootId,
    root: PathBuf,
    options: ScanOptions,
    volumes: Arc<dyn VolumeSource>,
    queue: VecDeque<Slot>,
    lost: bool,
    last_to_tracker: Option<usize>,
    last_probe: Option<Instant>,
    expand_bound: u64,
}

impl Translator {
    /// A translator for a root at `path`, not yet checked against the disk.
    pub fn new(root: &LibraryRoot, options: ScanOptions, volumes: Arc<dyn VolumeSource>) -> Self {
        Translator {
            id: root.id.clone(),
            root: fs::canonicalize(&root.path).unwrap_or_else(|_| root.path.clone()),
            options,
            volumes,
            queue: VecDeque::new(),
            lost: false,
            last_to_tracker: None,
            last_probe: None,
            expand_bound: DIR_EXPAND_MAX_ENTRIES,
        }
    }

    /// Lower the bound on a directory walk, so a test need not make that many
    /// files.
    pub fn set_expand_bound(&mut self, entries: u64) {
        self.expand_bound = entries;
    }

    /// Whether the root is lost.
    pub fn is_lost(&self) -> bool {
        self.lost
    }

    /// The path the root is watched at.
    pub fn root_path(&self) -> &Path {
        &self.root
    }

    /// Read the marker now, emitting `RootLost` the first time it fails.
    pub fn check_root(&mut self) {
        if !self.lost && !marker_holds(&self.root, &self.id) {
            self.lose_root();
        }
    }

    /// Emit `RootLost` because the root could not be watched.
    pub fn arm_failed(&mut self) {
        if !self.lost {
            self.lose_root();
        }
    }

    fn lose_root(&mut self) {
        self.lost = true;
        self.last_to_tracker = None;
        self.queue.clear();
        self.queue.push_back(Slot::Ready(WatchKind::RootLost));
    }

    /// The watcher for `path` is running, so nothing after this point is missed.
    /// Emits `RootFound`.
    pub fn armed(&mut self, path: PathBuf) {
        self.lost = false;
        self.root = path.clone();
        self.queue
            .push_back(Slot::Ready(WatchKind::RootFound { path }));
    }

    /// Events were lost. Adjacent undelivered `Overflow`s are one rescan; one
    /// already delivered is not merged with, because its rescan may be over.
    pub fn overflowed(&mut self) {
        if self.lost || matches!(self.queue.back(), Some(Slot::Ready(WatchKind::Overflow))) {
            return;
        }
        self.queue.push_back(Slot::Ready(WatchKind::Overflow));
    }

    /// One report from `notify`. An error means the stream can no longer be
    /// trusted, so it is either a lost root or an `Overflow`.
    pub fn feed(&mut self, event: notify::Result<Event>, now: Instant) {
        if self.lost {
            return;
        }
        let event = match event {
            Ok(event) => event,
            Err(_) => {
                self.check_root();
                self.overflowed();
                return;
            }
        };
        if event.need_rescan() {
            self.overflowed();
            return;
        }
        let marker = self.root.join(ROOT_MARKER_NAME);
        let touches_root = event.paths.iter().any(|p| *p == self.root || *p == marker);
        if touches_root && !matches!(event.kind, EventKind::Access(_)) {
            self.check_root();
            if self.lost {
                return;
            }
        }
        let tracker = event.tracker();
        let mut paths = event.paths;
        match event.kind {
            EventKind::Modify(ModifyKind::Name(mode)) => {
                self.rename(mode, tracker, &mut paths, now);
            }
            EventKind::Create(_) => paths.iter().for_each(|p| self.created(p)),
            EventKind::Modify(_) | EventKind::Access(AccessKind::Close(AccessMode::Write)) => {
                paths.iter().for_each(|p| self.modified(p));
            }
            EventKind::Remove(_) => paths.iter().for_each(|p| self.removed(p)),
            EventKind::Any => {
                for path in &paths {
                    if entry_type(path) == EntryType::Absent {
                        self.removed(path);
                    } else {
                        self.modified(path);
                    }
                }
            }
            EventKind::Access(_) | EventKind::Other => {}
        }
    }

    fn ignored(&self, path: &Path) -> bool {
        is_watch_ignored_path(&self.root, path, &self.options)
    }

    fn created(&mut self, path: &Path) {
        if self.ignored(path) {
            return;
        }
        match entry_type(path) {
            EntryType::File if watch_admits(path).is_some() => {
                self.queue.push_back(Slot::Ready(WatchKind::Created {
                    path: path.to_path_buf(),
                }));
            }
            EntryType::Directory => {
                for kind in self.expand(path) {
                    self.queue.push_back(Slot::Ready(kind));
                }
            }
            _ => {}
        }
    }

    fn modified(&mut self, path: &Path) {
        if self.ignored(path) || entry_type(path) != EntryType::File || watch_admits(path).is_none()
        {
            return;
        }
        let kind = WatchKind::Modified {
            path: path.to_path_buf(),
        };
        if !matches!(self.queue.back(), Some(Slot::Ready(last)) if *last == kind) {
            self.queue.push_back(Slot::Ready(kind));
        }
    }

    /// FSEvents flags stick to a path, so a remove can be reported for a file
    /// that was recreated. The disk decides.
    fn removed(&mut self, path: &Path) {
        if self.ignored(path) {
            return;
        }
        if entry_type(path) == EntryType::Absent {
            self.queue.push_back(Slot::Ready(WatchKind::Removed {
                path: path.to_path_buf(),
            }));
        } else {
            self.modified(path);
        }
    }

    fn rename(
        &mut self,
        mode: RenameMode,
        tracker: Option<usize>,
        paths: &mut Vec<PathBuf>,
        now: Instant,
    ) {
        match mode {
            RenameMode::Both => self.rename_both(tracker, paths),
            RenameMode::From => {
                for path in paths.drain(..) {
                    self.hold_from(path, tracker, now);
                }
            }
            RenameMode::To => {
                // A rename out of an ignored name has no held half, so this
                // tracker's `Both` must not emit it a second time.
                if tracker.is_some() {
                    self.last_to_tracker = tracker;
                }
                for path in paths.drain(..) {
                    self.rename_to(path, tracker);
                }
            }
            RenameMode::Any | RenameMode::Other => {
                for path in paths.drain(..) {
                    self.rename_any(path, now);
                }
            }
        }
    }

    /// inotify reports From, To and then this. Only a `Both` no `To` preceded
    /// carries news.
    fn rename_both(&mut self, tracker: Option<usize>, paths: &[PathBuf]) {
        if tracker.is_some() && tracker == self.last_to_tracker {
            return;
        }
        let [from, to] = paths else {
            return;
        };
        let kinds = match (self.ignored(from), self.ignored(to)) {
            (false, false) => vec![self.pair_kind(from, to)],
            (true, false) => self.unpaired_to(to),
            (false, true) => vec![WatchKind::RenamedFrom { path: from.clone() }],
            (true, true) => Vec::new(),
        };
        for kind in kinds {
            self.queue.push_back(Slot::Ready(kind));
        }
    }

    fn hold_from(&mut self, path: PathBuf, tracker: Option<usize>, at: Instant) {
        if self.ignored(&path) {
            return;
        }
        let held = self
            .queue
            .iter()
            .any(|slot| matches!(slot, Slot::From { path: p, .. } if *p == path));
        if !held {
            self.queue.push_back(Slot::From { path, tracker, at });
        }
    }

    fn rename_to(&mut self, path: PathBuf, tracker: Option<usize>) {
        if self.ignored(&path) {
            return;
        }
        if let Some(i) = self.find_from(&path, tracker) {
            self.pair_at(i, &path);
        } else {
            for kind in self.unpaired_to(&path) {
                self.queue.push_back(Slot::Ready(kind));
            }
        }
    }

    /// FSEvents names one path and neither direction nor partner, so the disk
    /// says which half this is, and either half can arrive first.
    fn rename_any(&mut self, path: PathBuf, at: Instant) {
        if self.ignored(&path) {
            return;
        }
        if entry_type(&path) == EntryType::Absent {
            if let Some(i) = self.find_to(&path) {
                let Slot::To { path: to, .. } = &self.queue[i] else {
                    return;
                };
                let to = to.clone();
                let kind = self.pair_kind(&path, &to);
                self.place_pair(i, kind, &to);
            } else {
                self.hold_from(path, None, at);
            }
        } else if let Some(i) = self.find_from(&path, None) {
            self.pair_at(i, &path);
        } else {
            self.queue.push_back(Slot::To { path, at });
        }
    }

    fn find_from(&self, to: &Path, tracker: Option<usize>) -> Option<usize> {
        self.queue.iter().position(|slot| match slot {
            Slot::From {
                path,
                tracker: held,
                ..
            } => match (tracker, *held) {
                (Some(a), Some(b)) => a == b,
                (None, None) => may_pair(path, to),
                _ => false,
            },
            _ => false,
        })
    }

    fn find_to(&self, from: &Path) -> Option<usize> {
        self.queue
            .iter()
            .position(|slot| matches!(slot, Slot::To { path, .. } if may_pair(from, path)))
    }

    fn pair_at(&mut self, i: usize, to: &Path) {
        let Slot::From { path: from, .. } = &self.queue[i] else {
            return;
        };
        let from = from.clone();
        let kind = self.pair_kind(&from, to);
        self.place_pair(i, kind, to);
    }

    /// The pair takes the first half's place. An earlier report of the new path
    /// is the same change seen again, and would make the rename collide with it.
    fn place_pair(&mut self, i: usize, kind: WatchKind, to: &Path) {
        self.queue[i] = Slot::Ready(kind);
        self.queue.retain(|slot| {
            !matches!(
                slot,
                Slot::Ready(WatchKind::Created { path } | WatchKind::Modified { path })
                    if path == to
            )
        });
    }

    /// A rename to something a scan would not index is the old path going away.
    fn pair_kind(&self, from: &Path, to: &Path) -> WatchKind {
        let keeps = match entry_type(to) {
            EntryType::Directory => true,
            EntryType::File => watch_admits(to).is_some(),
            EntryType::Absent | EntryType::Other => false,
        };
        if keeps {
            WatchKind::Renamed {
                from: from.to_path_buf(),
                to: to.to_path_buf(),
            }
        } else {
            WatchKind::RenamedFrom {
                path: from.to_path_buf(),
            }
        }
    }

    fn unpaired_to(&self, path: &Path) -> Vec<WatchKind> {
        match entry_type(path) {
            EntryType::File if watch_admits(path).is_some() => vec![WatchKind::RenamedTo {
                path: path.to_path_buf(),
            }],
            EntryType::Directory => self.expand(path),
            _ => Vec::new(),
        }
    }

    /// A directory arriving whole reports nothing for what is inside it, so the
    /// engine walks it under the same rules as a scan. A walk it cannot finish is
    /// reported as events lost, rather than as part of the answer.
    fn expand(&self, dir: &Path) -> Vec<WatchKind> {
        let options = ScanOptions {
            max_entries: Some(self.expand_bound),
            cancel: None,
            ..self.options.clone()
        };
        let mut found = Vec::new();
        let end = Scanner::new(options).scan_each(dir, |photo| {
            found.push(WatchKind::Created { path: photo.path });
            Ok(())
        });
        match end {
            Ok(end) if end.stop == ScanStop::Complete && end.unreadable.is_empty() => found,
            // Gone again already: whatever removed it reports that.
            Err(crate::error::CatalogError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Vec::new()
            }
            _ => vec![WatchKind::Overflow],
        }
    }

    /// Run the probe if it is due. While the root is lost this also looks for it,
    /// and returns the path to arm; the caller then calls [`Translator::armed`].
    pub fn tick(&mut self, now: Instant) -> Option<PathBuf> {
        if self
            .last_probe
            .is_some_and(|last| now.duration_since(last) < ROOT_PROBE_INTERVAL)
        {
            return None;
        }
        self.last_probe = Some(now);
        if self.lost {
            return self.locate();
        }
        self.check_root();
        None
    }

    /// Where this token's marker is now: the last path, a sibling of it, or that
    /// path's tail on a mounted volume. Two places hold it: a clone, which stays
    /// lost until the user picks (contract section 8).
    fn locate(&self) -> Option<PathBuf> {
        if marker_holds(&self.root, &self.id) {
            return Some(self.root.clone());
        }
        let mut holders = BTreeSet::new();
        for candidate in self.candidates() {
            if marker_holds(&candidate, &self.id) {
                holders.insert(fs::canonicalize(&candidate).unwrap_or(candidate));
            }
        }
        if holders.len() == 1 {
            holders.pop_first()
        } else {
            None
        }
    }

    fn candidates(&self) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        if let Some(entries) = self.root.parent().and_then(|p| fs::read_dir(p).ok()) {
            candidates.extend(entries.flatten().map(|entry| entry.path()));
        }
        let names: Vec<&std::ffi::OsStr> = self
            .root
            .components()
            .filter_map(|c| match c {
                Component::Normal(name) => Some(name),
                _ => None,
            })
            .collect();
        for volume in self.volumes.mounted_volumes().unwrap_or_default() {
            candidates.push(volume.clone());
            for suffix in 1..=names.len().min(RELOCATE_MAX_SUFFIX) {
                let mut path = volume.clone();
                path.extend(&names[names.len() - suffix..]);
                candidates.push(path);
            }
        }
        candidates
    }

    /// Everything deliverable now, in order. A half held past the window goes out
    /// unpaired, and what it was holding back follows it.
    pub fn take_ready(&mut self, now: Instant) -> Vec<WatchKind> {
        let mut out = Vec::new();
        while let Some(front) = self.queue.front() {
            let due = match front {
                Slot::Ready(_) => true,
                Slot::From { at, .. } | Slot::To { at, .. } => {
                    now.duration_since(*at) >= RENAME_PAIR_WINDOW
                }
            };
            if !due {
                break;
            }
            match self.queue.pop_front() {
                Some(Slot::Ready(kind)) => out.push(kind),
                Some(Slot::From { path, .. }) => out.push(WatchKind::RenamedFrom { path }),
                Some(Slot::To { path, .. }) => out.extend(self.unpaired_to(&path)),
                None => {}
            }
        }
        out
    }
}

/// With no tracker, a pair is a guess. A wrong one would give one photo's identity
/// to another, so it is only made for a rename in place or a move that keeps the
/// name. Anything else stays two halves, and a pass relinks them by content.
fn may_pair(from: &Path, to: &Path) -> bool {
    from.parent() == to.parent() || from.file_name() == to.file_name()
}

fn marker_holds(dir: &Path, id: &RootId) -> bool {
    read_marker(dir).as_ref() == Some(id)
}

/// The write side of one root's raw queue (contract section 9.1). It never blocks
/// the watcher's own thread: a report that does not fit is recorded as lost.
#[doc(hidden)]
#[derive(Clone)]
pub struct RawSink {
    tx: SyncSender<notify::Result<Event>>,
    lost: Arc<AtomicBool>,
}

impl RawSink {
    /// Queue one report, or record that one was lost.
    pub fn push(&self, event: notify::Result<Event>) {
        if self.tx.try_send(event).is_err() {
            self.lost.store(true, Ordering::SeqCst);
        }
    }
}

/// The read side of one root's raw queue.
#[doc(hidden)]
pub struct RawSource {
    rx: Receiver<notify::Result<Event>>,
    lost: Arc<AtomicBool>,
}

impl RawSource {
    /// The next report, waiting up to `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<notify::Result<Event>> {
        self.rx.recv_timeout(timeout).ok()
    }

    /// The next report if one is waiting.
    pub fn try_recv(&self) -> Option<notify::Result<Event>> {
        self.rx.try_recv().ok()
    }

    /// Whether a report was lost since the last call.
    pub fn take_lost(&self) -> bool {
        self.lost.swap(false, Ordering::SeqCst)
    }
}

/// A raw queue holding `capacity` reports.
#[doc(hidden)]
pub fn raw_queue(capacity: usize) -> (RawSink, RawSource) {
    let (tx, rx) = mpsc::sync_channel(capacity);
    let lost = Arc::new(AtomicBool::new(false));
    (
        RawSink {
            tx,
            lost: Arc::clone(&lost),
        },
        RawSource { rx, lost },
    )
}

/// What one root's watch is doing (contract section 9.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootWatchState {
    /// Its thread has not armed the watcher yet.
    Starting,
    /// The watcher is running.
    Watching,
    /// The root is not available, and its thread is looking for it.
    Unavailable,
    /// The root is there but the watcher would not start (an inotify watch limit,
    /// say). `RootLost` was emitted; the thread keeps trying.
    ArmFailed {
        /// The watcher's error text.
        reason: String,
    },
}

/// A failure to start a watch.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum WatchError {
    /// This token already has a running watch. A clone's two rows share one
    /// token, and neither is watched until the user picks one.
    #[error("this root is already being watched")]
    AlreadyWatching,
}

struct RootWatch {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<RootWatchState>>,
    thread: JoinHandle<()>,
}

/// The watcher engine (contract section 9.1). Each root has one thread and one
/// `notify` watcher; every root delivers to the one bounded channel read here.
pub struct WatchService {
    options: ScanOptions,
    volumes: Arc<dyn VolumeSource>,
    tx: SyncSender<WatchEvent>,
    rx: Receiver<WatchEvent>,
    roots: HashMap<RootId, RootWatch>,
}

impl std::fmt::Debug for WatchService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchService")
            .field("roots", &self.roots.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl WatchService {
    /// A service with no roots. `options` must be the options the root's scans
    /// use, because the path rule comes from them.
    pub fn new(options: ScanOptions) -> Self {
        WatchService::with_source(options, Arc::new(OsVolumes))
    }

    /// [`WatchService::new`] asking `volumes` where a lost root may have gone.
    pub fn with_source(options: ScanOptions, volumes: Arc<dyn VolumeSource>) -> Self {
        let (tx, rx) = mpsc::sync_channel(WATCH_QUEUE_EVENTS);
        WatchService {
            options,
            volumes,
            tx,
            rx,
            roots: HashMap::new(),
        }
    }

    /// Start watching a root, and return at once: the thread does every
    /// filesystem call. A change is only sure to be reported once
    /// [`WatchService::state`] is [`RootWatchState::Watching`], so the scan that
    /// covers the gap starts after that. A root that is not available reports
    /// `RootLost` and is then looked for.
    pub fn start(&mut self, root: LibraryRoot) -> Result<(), WatchError> {
        if self
            .roots
            .get(&root.id)
            .is_some_and(|watch| !watch.thread.is_finished())
        {
            return Err(WatchError::AlreadyWatching);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(RootWatchState::Starting));
        let id = root.id.clone();
        let thread = {
            let stop = Arc::clone(&stop);
            let state = Arc::clone(&state);
            let tx = self.tx.clone();
            let translator =
                Translator::new(&root, self.options.clone(), Arc::clone(&self.volumes));
            std::thread::spawn(move || run_root(translator, &stop, &state, &tx))
        };
        self.roots.insert(
            id,
            RootWatch {
                stop,
                state,
                thread,
            },
        );
        Ok(())
    }

    /// Stop watching a root, and return at once. `false` if it was not started.
    /// Nothing more is queued for it, and what is queued already stays readable.
    pub fn stop(&mut self, id: &RootId) -> bool {
        match self.roots.remove(id) {
            Some(watch) => {
                watch.stop.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// What a started root's watch is doing.
    pub fn state(&self, id: &RootId) -> Option<RootWatchState> {
        let watch = self.roots.get(id)?;
        Some(
            watch
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        )
    }

    /// The next event. Never blocks.
    pub fn try_event(&self) -> Option<WatchEvent> {
        self.rx.try_recv().ok()
    }

    /// The next event, waiting up to `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<WatchEvent> {
        self.rx.recv_timeout(timeout).ok()
    }
}

impl Drop for WatchService {
    /// Tell every thread to stop, without waiting for one on a hung mount.
    fn drop(&mut self) {
        for watch in self.roots.values() {
            watch.stop.store(true, Ordering::SeqCst);
        }
    }
}

fn arm(path: &Path, sink: &RawSink) -> notify::Result<RecommendedWatcher> {
    let sink = sink.clone();
    let mut watcher =
        RecommendedWatcher::new(move |event| sink.push(event), notify::Config::default())?;
    watcher.watch(path, RecursiveMode::Recursive)?;
    Ok(watcher)
}

fn set_state(state: &Mutex<RootWatchState>, value: RootWatchState) {
    *state.lock().unwrap_or_else(|e| e.into_inner()) = value;
}

/// One root's thread. Everything that can wait on this root's disk runs here, so
/// a hung mount stalls only its own root.
fn run_root(
    mut translator: Translator,
    stop: &AtomicBool,
    state: &Mutex<RootWatchState>,
    out: &SyncSender<WatchEvent>,
) {
    let id = translator.id.clone();
    let (sink, source) = raw_queue(RAW_QUEUE_EVENTS);
    let mut watcher = None;

    translator.check_root();
    if translator.is_lost() {
        set_state(state, RootWatchState::Unavailable);
    } else {
        // Armed before anything is read, so nothing after this point is missed.
        match arm(translator.root_path(), &sink) {
            Ok(armed) => {
                watcher = Some(armed);
                set_state(state, RootWatchState::Watching);
            }
            Err(error) => {
                translator.arm_failed();
                set_state(
                    state,
                    RootWatchState::ArmFailed {
                        reason: error.to_string(),
                    },
                );
            }
        }
    }

    while !stop.load(Ordering::SeqCst) {
        if let Some(event) = source.recv_timeout(ENGINE_TICK) {
            translator.feed(event, Instant::now());
            for _ in 1..RAW_BATCH_EVENTS {
                let Some(event) = source.try_recv() else {
                    break;
                };
                translator.feed(event, Instant::now());
            }
        }
        if source.take_lost() {
            translator.overflowed();
        }
        if let Some(path) = translator.tick(Instant::now()) {
            match arm(&path, &sink) {
                Ok(armed) => {
                    watcher = Some(armed);
                    translator.armed(path);
                    set_state(state, RootWatchState::Watching);
                }
                Err(error) => set_state(
                    state,
                    RootWatchState::ArmFailed {
                        reason: error.to_string(),
                    },
                ),
            }
        }
        if translator.is_lost() && watcher.take().is_some() {
            set_state(state, RootWatchState::Unavailable);
        }
        for kind in translator.take_ready(Instant::now()) {
            let event = WatchEvent {
                root: id.clone(),
                kind,
            };
            if !deliver(out, event, stop) {
                return;
            }
        }
    }
}

/// Wait for room rather than drop: a slow consumer backs up into the raw queue,
/// where a loss is detected and becomes `Overflow`. `false` means stop.
fn deliver(out: &SyncSender<WatchEvent>, event: WatchEvent, stop: &AtomicBool) -> bool {
    let mut event = event;
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        match out.try_send(event) {
            Ok(()) => return true,
            Err(TrySendError::Full(back)) => {
                event = back;
                std::thread::sleep(ENGINE_TICK);
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
}

/// How long an own write stays registered at most (WI-11 change 4). The match
/// is by path and identity, and this bound is only a backstop, so a busy
/// machine that delivers an event late still matches it within the bound.
pub const OWN_WRITE_WINDOW: Duration = Duration::from_secs(10);

/// Entries the own-write registry keeps before the oldest go.
const OWN_WRITE_MAX: usize = 4_096;

/// What a path looked like right after Fotella's own write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnIdentity {
    /// Fotella moved the file away. The path should be absent.
    Absent,
    /// Fotella wrote or moved a file here: its length and mtime after the write.
    File {
        len: u64,
        modified: Option<std::time::SystemTime>,
    },
}

fn identity_of(path: &Path) -> OwnIdentity {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => OwnIdentity::File {
            len: m.len(),
            modified: m.modified().ok(),
        },
        _ => OwnIdentity::Absent,
    }
}

type OwnWrites = Mutex<HashMap<PathBuf, (OwnIdentity, Instant)>>;

fn own_writes() -> &'static OwnWrites {
    static REGISTRY: std::sync::OnceLock<OwnWrites> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record that Fotella itself just wrote, moved or removed `path` (WI-11
/// change 4): a move or rename registers both its paths, an export or a
/// sidecar publish its output. Call after the write, so the identity read
/// here (length and mtime, or absence) is what the write left. An event for
/// the path matches only while the disk still shows that identity, so a
/// later external change to the same path is never taken for an echo.
pub fn note_own_write(path: &Path) {
    let identity = identity_of(path);
    let now = Instant::now();
    let mut map = own_writes().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, (_, at)| now.duration_since(*at) < OWN_WRITE_WINDOW);
    if map.len() >= OWN_WRITE_MAX {
        if let Some(oldest) = map
            .iter()
            .min_by_key(|(_, (_, at))| *at)
            .map(|(p, _)| p.clone())
        {
            map.remove(&oldest);
        }
    }
    map.insert(path.to_path_buf(), (identity, now));
}

/// Whether an event at `path` is the echo of Fotella's own write: the path
/// was registered by [`note_own_write`] within [`OWN_WRITE_WINDOW`] and the
/// disk still shows the identity the write left.
pub fn is_own_write(path: &Path) -> bool {
    let now = Instant::now();
    let registered = {
        let map = own_writes().lock().unwrap_or_else(|e| e.into_inner());
        map.get(path).copied()
    };
    match registered {
        Some((identity, at)) if now.duration_since(at) < OWN_WRITE_WINDOW => {
            identity_of(path) == identity
        }
        _ => false,
    }
}

/// Whether `event` only echoes Fotella's own writes: every path it names is
/// [`is_own_write`]. Root events (`Overflow`, `RootLost`, `RootFound`) never
/// are.
pub fn is_own_echo(event: &WatchEvent) -> bool {
    match &event.kind {
        WatchKind::Created { path }
        | WatchKind::Modified { path }
        | WatchKind::Removed { path }
        | WatchKind::RenamedFrom { path }
        | WatchKind::RenamedTo { path } => is_own_write(path),
        WatchKind::Renamed { from, to } => is_own_write(from) && is_own_write(to),
        WatchKind::Overflow | WatchKind::RootLost | WatchKind::RootFound { .. } => false,
    }
}
