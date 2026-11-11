//! Test-reachable seam over the catalog library (Phase 3 contract sections 9,
//! 17 and 18).
//!
//! It pairs one [`Library`] with the application store, so a gate drives a
//! mutation and its query through the application rather than through the
//! catalog. The watcher consumer lives here because its typed actions combine
//! the catalog library, index and metadata projection. The window reaches this
//! seam through `library_ui`, whose watch worker starts one watch per root and
//! applies each event here, off the window's thread (WI-11).
//!
//! A mutation uses the store's one connection, and [`AppLibrary::scan`] holds
//! that connection's lock for the whole pass, so its progress callback must not
//! call the store. Only [`AppLibrary::spawn_scan`] opens its own connection
//! (contract section 17.5).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fotella_catalog::{
    apply_rename, is_export_directory, watch_admits, AddOutcome, CatalogError, CatalogIndex,
    Device, DeviceError, DeviceInterface, DeviceMonitor, Discovery, HiddenFilter, Library,
    LibraryError, LibraryRoot, LibraryScanReport, Query, RenameApplied, RootId, RootStatus,
    RootWatchState, ScanHandle, ScanOptions, ScanProgress, ScannedPhoto, VolumeSource, WatchAction,
    WatchEvent, WatchService, ROOT_MARKER_NAME,
};

use crate::metadata::SidecarMetadata;

/// File name of the album book (see `albums.rs`).
pub const ALBUM_BOOK_NAME: &str = "fotella-albums.ini";

/// The settings directory that holds the album book and the roots file, set
/// once at startup. `None` means they stay beside the index, which is the case
/// under an explicit `--index` and in every test that builds a library.
static SETTINGS_SCOPE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Name the directory the album book and the roots file live in. Called once
/// by `main` when no `--index` was given. A second call keeps the first value.
pub fn set_settings_scope(dir: PathBuf) {
    let _ = SETTINGS_SCOPE.set(dir);
}

/// The directory of the album book and the roots file for the library whose
/// index is `db_path`.
pub fn settings_scope_dir(db_path: &Path) -> PathBuf {
    match SETTINGS_SCOPE.get() {
        Some(dir) => dir.clone(),
        None => match db_path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => PathBuf::new(),
        },
    }
}

/// Where the album book of the library at `db_path` lives.
pub fn album_book_path(db_path: &Path) -> PathBuf {
    settings_scope_dir(db_path).join(ALBUM_BOOK_NAME)
}

/// Where the roots file of the library at `db_path` lives.
pub fn roots_file_path(db_path: &Path) -> PathBuf {
    settings_scope_dir(db_path).join(fotella_catalog::LIBRARY_FILE_NAME)
}

/// The persisted set of roots and the application store over one database.
pub struct AppLibrary {
    db_path: PathBuf,
    library: Library,
    store: SidecarMetadata,
    watcher: WatchService,
    devices: DeviceInterface,
    /// Roots whose watch reported them lost (`HoldRoot`). Their rows stay in
    /// the index, and nothing under them is pruned, until they come back.
    held: BTreeSet<RootId>,
}

/// A spawned scan whose completed rows are projected from sidecars before
/// `join` returns.
pub struct AppScanHandle {
    handle: ScanHandle,
    db_path: PathBuf,
}

impl AppScanHandle {
    /// The next committed progress report, without blocking the window.
    pub fn try_progress(&self) -> Option<ScanProgress> {
        self.handle.try_progress()
    }

    /// Whether the catalog thread has ended. Never blocks.
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    /// Ask the catalog pass to stop at its next entry boundary.
    pub fn cancel(&self) {
        self.handle.cancel();
    }

    /// Stop the catalog pass and wait for its thread, without the projection a
    /// complete pass earns. A mutation needs this first: a running scan makes
    /// the library answer `ScanActive` (contract section 17.7).
    pub fn abandon(self) {
        self.handle.cancel();
        let _ = self.handle.join();
    }

    /// Wait for the catalog scan, then rebuild metadata through the app store.
    pub fn join(self) -> Result<LibraryScanReport, LibraryError> {
        let (report, refused) = self.join_reporting()?;
        match refused.into_iter().next() {
            Some((path, reason)) => Err(LibraryError::Io {
                path,
                source: std::io::Error::other(reason),
            }),
            None => Ok(report),
        }
    }

    /// [`AppScanHandle::join`] for a caller that shows what happened: a refused
    /// sidecar comes back beside the report instead of replacing it, so what
    /// the scan skipped stays on screen.
    pub fn join_reporting(
        self,
    ) -> Result<(LibraryScanReport, Vec<(PathBuf, String)>), LibraryError> {
        let report = self.handle.join()?;
        let index = CatalogIndex::open(&self.db_path)?;
        let store =
            SidecarMetadata::production(index).with_album_book(album_book_path(&self.db_path));
        let paths = store
            .with_index(|index| {
                index.query(&Query {
                    hidden: HiddenFilter::Include,
                    ..Query::default()
                })
            })?
            .into_iter()
            .map(|row| PathBuf::from(row.path))
            .filter(|path| path.is_file())
            .collect::<Vec<_>>();
        let projected = store
            .project_all(&paths)
            .map_err(|reason| LibraryError::Io {
                path: self.db_path.clone(),
                source: std::io::Error::other(reason),
            })?;
        Ok((report, projected.refused))
    }
}

impl AppLibrary {
    /// Open the database at `db_path` and the set of roots beside it.
    pub fn open(db_path: impl AsRef<Path>) -> Result<AppLibrary, LibraryError> {
        Self::open_with_source(db_path, Arc::new(fotella_catalog::OsVolumes))
    }

    /// Open with one source for device discovery and lost-root relocation.
    #[doc(hidden)]
    pub fn open_with_source(
        db_path: impl AsRef<Path>,
        source: Arc<dyn VolumeSource>,
    ) -> Result<AppLibrary, LibraryError> {
        let db_path = db_path.as_ref().to_path_buf();
        let index = CatalogIndex::open(&db_path)?;
        let library = Library::open(roots_file_path(&db_path))?;
        let store = SidecarMetadata::production(index).with_album_book(album_book_path(&db_path));
        Ok(AppLibrary {
            db_path,
            library,
            store,
            watcher: WatchService::with_source(ScanOptions::library_default(), Arc::clone(&source)),
            devices: DeviceInterface::with_source(source),
            held: BTreeSet::new(),
        })
    }

    /// Read the roots file again. Another `AppLibrary` on the same database
    /// (the window's, or the watch worker's) may have changed it.
    pub fn reload_roots(&mut self) -> Result<(), LibraryError> {
        self.library = Library::open(roots_file_path(&self.db_path))?;
        Ok(())
    }

    /// Whether the root's watch reported it lost and it has not come back.
    pub fn is_held(&self, id: &RootId) -> bool {
        self.held.contains(id)
    }

    /// The application store, the query path for every assertion.
    pub fn store(&self) -> &SidecarMetadata {
        &self.store
    }

    /// The rows, in add order.
    pub fn roots(&self) -> &[LibraryRoot] {
        self.library.roots()
    }

    /// The root's status, computed from the disk.
    pub fn status(&self, root: &LibraryRoot) -> RootStatus {
        self.library.status(root)
    }

    /// See [`Library::add_root`].
    pub fn add_root(&mut self, path: impl AsRef<Path>) -> Result<AddOutcome, LibraryError> {
        self.store
            .with_index(|index| self.library.add_root(path, index))
    }

    /// Add one photo already inside an available persisted root. This is the
    /// Add File path: it never creates a row outside library membership, and a
    /// file the library would not keep is refused rather than reported as added.
    pub fn add_file(&self, path: impl AsRef<Path>) -> Result<(), LibraryError> {
        let refuse = |path: &Path, why: &str| LibraryError::Io {
            path: path.to_path_buf(),
            source: std::io::Error::other(why.to_owned()),
        };
        let path = path
            .as_ref()
            .canonicalize()
            .map_err(|source| LibraryError::Io {
                path: path.as_ref().to_path_buf(),
                source,
            })?;
        let owner = self.library.roots().iter().find(|root| {
            self.library.status(root) == RootStatus::Available && path.starts_with(&root.path)
        });
        let Some(owner) = owner else {
            return Err(refuse(
                &path,
                "it is outside every available library folder; add its folder instead",
            ));
        };
        // The same directories a scan will not enter, so its next complete
        // pass cannot prune the row this adds.
        let unkept = path
            .ancestors()
            .skip(1)
            .take_while(|dir| *dir != owner.path)
            .any(|dir| dir.join(ROOT_MARKER_NAME).exists() || is_export_directory(dir));
        if unkept {
            return Err(refuse(
                &path,
                "it is in a nested library or an export folder, which a scan does not enter",
            ));
        }
        if !path.is_file() || watch_admits(&path).is_none() {
            return Err(refuse(&path, "it is not a supported photo"));
        }
        self.upsert_watch_path(&path)
            .map_err(|reason| refuse(&path, &reason))
    }

    /// See [`Library::remove_root`].
    pub fn remove_root(&mut self, id: &RootId) -> Result<Vec<String>, LibraryError> {
        self.store
            .with_index(|index| self.library.remove_root(id, index))
    }

    /// See [`Library::pick_root`].
    pub fn pick_root(
        &mut self,
        id: &RootId,
        path: impl AsRef<Path>,
    ) -> Result<LibraryRoot, LibraryError> {
        self.store
            .with_index(|index| self.library.pick_root(id, path, index))
    }

    /// See [`Library::scan_blocking`]. `progress` must not call the store. Once
    /// paths are known, project their durable sidecars through the shared store.
    pub fn scan<F>(
        &self,
        options: ScanOptions,
        progress: F,
    ) -> Result<LibraryScanReport, LibraryError>
    where
        F: FnMut(ScanProgress),
    {
        let report = self
            .store
            .with_index(|index| self.library.scan_blocking(index, options, progress))?;
        self.project_indexed(None)?;
        Ok(report)
    }

    /// See [`Library::spawn_scan`]: the pass gets its own connection.
    pub fn spawn_scan(&self, options: ScanOptions) -> AppScanHandle {
        AppScanHandle {
            handle: self.library.spawn_scan(&self.db_path, options),
            db_path: self.db_path.clone(),
        }
    }

    /// Start the catalog watcher for one persisted root.
    pub fn start_watch(&mut self, id: &RootId) -> Result<(), String> {
        let root = self
            .library
            .roots()
            .iter()
            .find(|root| &root.id == id)
            .cloned()
            .ok_or_else(|| LibraryError::RootNotFound.to_string())?;
        self.watcher.start(root).map_err(|e| e.to_string())
    }

    /// Stop one watch without waiting for its thread.
    pub fn stop_watch(&mut self, id: &RootId) -> bool {
        self.watcher.stop(id)
    }

    /// The state of one started watch.
    pub fn watch_state(&self, id: &RootId) -> Option<RootWatchState> {
        self.watcher.state(id)
    }

    /// Receive the next watcher event.
    pub fn receive_watch_event(&self, timeout: Duration) -> Option<WatchEvent> {
        self.watcher.recv_timeout(timeout)
    }

    /// Apply one typed watcher event. A returned report is the bounded rescan
    /// caused by overflow, a rename collision or a found root.
    pub fn apply_watch_event(
        &mut self,
        event: &WatchEvent,
    ) -> Result<Option<LibraryScanReport>, String> {
        match event.kind.action() {
            WatchAction::Upsert { path } | WatchAction::Refresh { path } => {
                self.upsert_watch_path(&path)?;
                Ok(None)
            }
            // Delete nothing (contract section 9): an absent file is hidden
            // on read, and the next complete pass relinks or prunes its row.
            // A file that came back before this ran is upserted.
            WatchAction::MarkMissing { path } => {
                if path.is_file() {
                    self.upsert_watch_path(&path)?;
                }
                Ok(None)
            }
            // The root is offline. Its rows stay in the index as unavailable,
            // and no rescan runs under it until `RootFound`.
            WatchAction::HoldRoot => {
                self.held.insert(event.root.clone());
                Ok(None)
            }
            WatchAction::Move { from, to } => {
                let moved = self
                    .store
                    .with_index(|index| apply_rename(index, &from, &to));
                match moved {
                    Ok(RenameApplied::NotIndexed) => {
                        self.upsert_watch_path(&to)?;
                        Ok(None)
                    }
                    Ok(RenameApplied::File | RenameApplied::Directory { .. }) => Ok(None),
                    Err(CatalogError::PathAlreadyIndexed { .. }) => {
                        self.rescan_watch_root(&event.root).map(Some)
                    }
                    Err(e) => Err(e.to_string()),
                }
            }
            WatchAction::RescanRoot => self.rescan_watch_root(&event.root).map(Some),
            WatchAction::ReidentifyThenRescan { path } => {
                self.store
                    .with_index(|index| self.library.add_root(path, index))
                    .map_err(|e| e.to_string())?;
                let report = self.rescan_watch_root(&event.root)?;
                self.held.remove(&event.root);
                Ok(Some(report))
            }
        }
    }

    /// Everything attached now, through the catalog device interface.
    pub fn devices(&self) -> Result<Vec<Device>, DeviceError> {
        self.devices.devices()
    }

    /// Discover the camera folders, or the explicit direct-device result.
    pub fn discover(&self, device: &Device) -> Result<Discovery, DeviceError> {
        self.devices.discover(device)
    }

    /// Monitor attachment changes through the same device interface.
    pub fn monitor_devices(&self) -> DeviceMonitor {
        self.devices.monitor()
    }

    fn upsert_watch_path(&self, path: &Path) -> Result<(), String> {
        let Some(admission) = watch_admits(path) else {
            return Ok(());
        };
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let photo = ScannedPhoto {
            path: path.to_path_buf(),
            size: metadata.len(),
            modified: metadata.modified().ok(),
            extension: admission.extension,
        };
        self.store
            .with_index(|index| index.upsert(&photo))
            .map_err(|e| e.to_string())?;
        self.project_paths(std::slice::from_ref(&photo.path))
            .map_err(|e| e.to_string())
    }

    fn rescan_watch_root(&self, id: &RootId) -> Result<LibraryScanReport, String> {
        let report = self
            .store
            .with_index(|index| {
                self.library
                    .rescan_root(id, index, ScanOptions::library_default(), |_| {})
            })
            .map_err(|e| e.to_string())?;
        self.project_indexed(Some(id)).map_err(|e| e.to_string())?;
        Ok(report)
    }

    fn project_indexed(&self, only: Option<&RootId>) -> Result<(), LibraryError> {
        let roots: Vec<PathBuf> = self
            .library
            .roots()
            .iter()
            .filter(|root| only.is_none_or(|id| &root.id == id))
            .map(|root| root.path.clone())
            .collect();
        let paths = self
            .store
            .with_index(|index| {
                index.query(&Query {
                    hidden: HiddenFilter::Include,
                    ..Query::default()
                })
            })?
            .into_iter()
            .map(|row| PathBuf::from(row.path))
            .filter(|path| path.is_file() && roots.iter().any(|root| path.starts_with(root)))
            .collect::<Vec<_>>();
        self.project_paths(&paths)
    }

    fn project_paths(&self, paths: &[PathBuf]) -> Result<(), LibraryError> {
        project_paths(&self.store, &self.db_path, paths)
    }
}

fn project_paths(
    store: &SidecarMetadata,
    db_path: &Path,
    paths: &[PathBuf],
) -> Result<(), LibraryError> {
    let projected = store
        .project_all(paths)
        .map_err(|reason| LibraryError::Io {
            path: db_path.to_path_buf(),
            source: std::io::Error::other(reason),
        })?;
    if let Some((path, reason)) = projected.refused.into_iter().next() {
        return Err(LibraryError::Io {
            path,
            source: std::io::Error::other(reason),
        });
    }
    Ok(())
}
