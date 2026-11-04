//! Test-reachable seam over the catalog library (Phase 3 contract section 17).
//!
//! It pairs one [`Library`] with the application store, so a gate drives a
//! mutation and its query through the application rather than through the
//! catalog. No behaviour lives here: every method delegates. It is not yet
//! called by the binary, because the window wiring belongs to a later increment.
//!
//! A mutation uses the store's one connection, and [`AppLibrary::scan`] holds
//! that connection's lock for the whole pass, so its progress callback must not
//! call the store. Only [`AppLibrary::spawn_scan`] opens its own connection
//! (contract section 17.5).

use std::path::{Path, PathBuf};

use fotella_catalog::{
    AddOutcome, CatalogIndex, Library, LibraryError, LibraryRoot, LibraryScanReport, RootId,
    RootStatus, ScanHandle, ScanOptions, ScanProgress,
};

use crate::metadata::SidecarMetadata;

/// The persisted set of roots and the application store over one database.
pub struct AppLibrary {
    db_path: PathBuf,
    library: Library,
    store: SidecarMetadata,
}

impl AppLibrary {
    /// Open the database at `db_path` and the set of roots beside it.
    pub fn open(db_path: impl AsRef<Path>) -> Result<AppLibrary, LibraryError> {
        let db_path = db_path.as_ref().to_path_buf();
        let index = CatalogIndex::open(&db_path)?;
        let library = Library::beside(&db_path)?;
        let store = SidecarMetadata::new(index, None);
        Ok(AppLibrary {
            db_path,
            library,
            store,
        })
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

    /// See [`Library::scan_blocking`]. `progress` must not call the store.
    pub fn scan<F>(
        &self,
        options: ScanOptions,
        progress: F,
    ) -> Result<LibraryScanReport, LibraryError>
    where
        F: FnMut(ScanProgress),
    {
        self.store
            .with_index(|index| self.library.scan_blocking(index, options, progress))
    }

    /// See [`Library::spawn_scan`]: the pass gets its own connection.
    pub fn spawn_scan(&self, options: ScanOptions) -> ScanHandle {
        self.library.spawn_scan(&self.db_path, options)
    }
}
