//! Stars, captions, keywords and hidden state: the app-side metadata store.
//!
//! The authoritative values live in each folder's `.fotella.ini` under
//! `[fotella.meta:<file>]`. The catalog index holds a projection of them for
//! fast queries; the projection is rebuildable and the sidecar wins, so every
//! read here goes to the sidecar on disk and the index is only ever written
//! from what the sidecar says. The legacy app's per-folder INI is a courtesy
//! source for a one-time seed and is only ever read, never opened for write.
//!
//! The store also implements the UI's `MetadataStore` seam.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fotella_catalog::authority::{
    KEY_CAPTION, KEY_CAPTURE_DATE, KEY_HIDDEN, KEY_KEYWORDS, KEY_STAR,
};
use fotella_catalog::Provenance;
use fotella_catalog::ScannedPhoto;
use fotella_catalog::{
    normalise_capture_date, CatalogIndex, DurableMetadata, HiddenFilter, LosslessIni, PhotoRow,
    Query, SortKey,
};
use fotella_edit::{
    clear_metadata, copy_records, edit_section, move_records, read_metadata,
    seed_metadata_from_legacy, write_metadata,
};
use fotella_ui::metadata::{
    AlbumInfo, CaptureDate, CaptureSource, MetaField, MetaFilter, MetadataStore, PhotoMeta,
    SearchQuery,
};

use crate::albums::{checked_title, AlbumBook};
use crate::sidecar::{
    read_optional, with_folder_lock, with_two_folder_locks, FaultHook, FileGuard, Stage,
    FOTELLA_SIDECAR,
};

/// What [`SidecarMetadata::project_all`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProjectReport {
    /// Rows projected onto the index.
    pub projected: usize,
    /// Folders whose sidecar was rewritten to record a legacy seed.
    pub seeded_folders: usize,
    /// Folders left untouched, each with the reason.
    pub refused: Vec<(PathBuf, String)>,
}

/// A step of [`SidecarMetadata::move_photo`], named in the move fault seam.
/// The numbers are those of the move order in contract section 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveStep {
    /// Step 1: the image file, linked at the destination and removed at the source.
    File,
    /// Step 2: the destination `.fotella.ini`.
    DestSidecar,
    /// Step 3: the source `.fotella.ini`.
    SrcSidecar,
    /// Step 4: the index row moved to the new path (the reprojection follows).
    IndexRow,
}

impl MoveStep {
    fn describe(self) -> &'static str {
        match self {
            MoveStep::File => "step 1 (image file)",
            MoveStep::DestSidecar => "step 2 (destination sidecar)",
            MoveStep::SrcSidecar => "step 3 (source sidecar)",
            MoveStep::IndexRow => "step 4 (index row)",
        }
    }
}

/// A hook fired after each move step completes. An `Err` stops the move there.
pub type MoveHook = dyn Fn(MoveStep) -> Result<(), String> + Send + Sync;

/// The sidecar-backed metadata store over a catalog index.
pub struct SidecarMetadata {
    index: Mutex<CatalogIndex>,
    legacy_file: Option<String>,
    albums: Option<AlbumBook>,
    /// Test seam: called at each stage of every sidecar publish.
    fault: Option<Arc<FaultHook>>,
    /// Test seam: fired after each completed step of a move.
    move_fault: Option<Arc<MoveHook>>,
}

fn folder_and_name(photo: &Path) -> Result<(&Path, &str), String> {
    let folder = photo
        .parent()
        .ok_or_else(|| format!("{} has no folder", photo.display()))?;
    let name = photo
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no UTF-8 file name", photo.display()))?;
    Ok((folder, name))
}

/// The folder's `.fotella.ini`, parsed. Non-UTF-8 bytes are an error.
fn load_sidecar(folder: &Path) -> Result<LosslessIni, String> {
    let path = folder.join(FOTELLA_SIDECAR);
    let bytes = read_optional(&path)?;
    LosslessIni::parse_bytes(bytes.as_deref()).map_err(|e| format!("{}: {e}", path.display()))
}

impl SidecarMetadata {
    /// A store over `index`. `legacy_file` is the legacy app's per-folder INI
    /// file name, or `None` for no courtesy read.
    pub fn new(index: CatalogIndex, legacy_file: Option<String>) -> Self {
        SidecarMetadata {
            index: Mutex::new(index),
            legacy_file,
            albums: None,
            fault: None,
            move_fault: None,
        }
    }

    /// Test seam: route every sidecar publish through `hook`, called at each
    /// [`Stage`]. An `Err` stops the publish there as a crash would. The
    /// production store installs none.
    // [claude-code 2026-11-03] Only tests call this (through lib.rs), so the
    // binary target sees it unused.
    #[allow(dead_code)]
    #[doc(hidden)]
    pub fn with_fault(mut self, hook: Arc<FaultHook>) -> Self {
        self.fault = Some(hook);
        self
    }

    /// Test seam: fire `hook` after each completed step of `move_photo`. An
    /// `Err` stops the move there, as a crash would, and the returned error
    /// names the step. The production store installs none.
    // [claude-code 2026-11-03] Only tests call this, as with `with_fault`.
    #[allow(dead_code)]
    #[doc(hidden)]
    pub fn with_move_fault(mut self, hook: Arc<MoveHook>) -> Self {
        self.move_fault = Some(hook);
        self
    }

    /// Write `ini` to the guarded `.fotella.ini` durably, through the fault
    /// hook if installed. The guard is the only way to write the file.
    fn commit(&self, guard: &FileGuard, ini: &LosslessIni) -> Result<(), String> {
        let hook = |stage: Stage| match &self.fault {
            Some(fault) => fault(stage),
            None => Ok(()),
        };
        guard.commit(&ini.to_string_lossless(), &hook)
    }

    /// Fire the move hook for a completed `step`.
    fn after_step(&self, name: &str, step: MoveStep) -> Result<(), String> {
        match &self.move_fault {
            Some(hook) => hook(step).map_err(|reason| {
                format!("{name}: move stopped after {}: {reason}", step.describe())
            }),
            None => Ok(()),
        }
    }

    /// Keep album titles and descriptions in the album book at `path`.
    pub fn with_album_book(mut self, path: PathBuf) -> Self {
        self.albums = Some(AlbumBook::new(path));
        self
    }

    /// Give the index back, for a restart.
    #[allow(dead_code)] // used by the library test seam, not the binary
    pub fn into_index(self) -> CatalogIndex {
        self.index.into_inner().unwrap_or_else(|e| e.into_inner())
    }

    /// Run `f` on the store's one connection.
    #[allow(dead_code)] // used by the library test seam, not the binary
    pub fn with_index<R>(&self, f: impl FnOnce(&mut CatalogIndex) -> R) -> R {
        f(&mut self.lock())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CatalogIndex> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The legacy INI beside `folder`, read only. `None` when not configured,
    /// absent or unparseable.
    fn load_legacy(&self, folder: &Path) -> Option<LosslessIni> {
        let name = self.legacy_file.as_deref()?;
        let bytes = read_optional(&folder.join(name)).ok()??;
        LosslessIni::parse_bytes(Some(&bytes)).ok()
    }

    /// Project one photo's sidecar values onto the index. `false` when the
    /// photo is not indexed.
    fn project_one(
        &self,
        photo: &Path,
        ini: &LosslessIni,
        legacy: Option<&LosslessIni>,
        name: &str,
    ) -> Result<bool, String> {
        let read =
            read_metadata(ini, legacy, name).map_err(|e| format!("{}: {e}", photo.display()))?;
        let has_edits = ini.section(&edit_section(name)).is_some();
        let derived = crate::capture::derive(photo);
        let derived = derived.as_ref().map(|(v, s)| (v.as_str(), *s));
        self.lock()
            .project_metadata(photo, &read.metadata, derived, None, has_edits)
            .map_err(|e| format!("{}: {e}", photo.display()))
    }

    /// Seed from the legacy INI once per folder, then project every photo.
    /// A folder whose sidecar cannot be read, or cannot be published after
    /// seeding, is refused and left untouched. A photo that fails to project
    /// is refused with its path and the pass continues with the next photo.
    pub fn project_all(&self, photos: &[PathBuf]) -> Result<ProjectReport, String> {
        let mut by_folder: BTreeMap<&Path, Vec<&PathBuf>> = BTreeMap::new();
        for photo in photos {
            let (folder, _) = folder_and_name(photo)?;
            by_folder.entry(folder).or_default().push(photo);
        }
        let mut report = ProjectReport::default();
        for (folder, members) in by_folder {
            // The load, the seed, its publish and the projection all hold the
            // folder lock, so no concurrent writer's change is lost.
            let folder_pass = with_folder_lock(folder, |guard| {
                let mut ini = load_sidecar(folder)?;
                let legacy = self.load_legacy(folder);
                if let Some(legacy) = &legacy {
                    let mut seeded = false;
                    for photo in &members {
                        let (_, name) = folder_and_name(photo)?;
                        if !seed_metadata_from_legacy(&mut ini, legacy, name).is_empty() {
                            seeded = true;
                        }
                    }
                    if seeded {
                        self.commit(guard, &ini)?;
                        report.seeded_folders += 1;
                    }
                }
                for photo in &members {
                    let outcome = folder_and_name(photo)
                        .and_then(|(_, name)| self.project_one(photo, &ini, legacy.as_ref(), name));
                    match outcome {
                        Ok(true) => report.projected += 1,
                        Ok(false) => {}
                        Err(reason) => report.refused.push((photo.to_path_buf(), reason)),
                    }
                }
                Ok(())
            });
            if let Err(reason) = folder_pass {
                report.refused.push((folder.to_path_buf(), reason));
            }
        }
        Ok(report)
    }

    /// The Fotella-authored values for `photo`, fresh from disk.
    pub fn read(&self, photo: &Path) -> Result<DurableMetadata, String> {
        let (folder, name) = folder_and_name(photo)?;
        let ini = load_sidecar(folder)?;
        let legacy = self.load_legacy(folder);
        read_metadata(&ini, legacy.as_ref(), name)
            .map(|r| r.metadata)
            .map_err(|e| format!("{}: {e}", photo.display()))
    }

    /// Write the `Some` fields of `change` to the sidecar, then reproject the
    /// row. Never seeds and never touches the legacy INI.
    /// The load, change, publish and reprojection hold the folder lock.
    pub fn write(&self, photo: &Path, change: &DurableMetadata) -> Result<(), String> {
        let (folder, name) = folder_and_name(photo)?;
        with_folder_lock(folder, |guard| {
            self.write_locked(guard, photo, folder, name, change)
        })
    }

    /// The body of [`SidecarMetadata::write`], for a caller already holding
    /// the folder's lock.
    fn write_locked(
        &self,
        guard: &FileGuard,
        photo: &Path,
        folder: &Path,
        name: &str,
        change: &DurableMetadata,
    ) -> Result<(), String> {
        let mut ini = load_sidecar(folder)?;
        write_metadata(&mut ini, name, change)
            .map_err(|e| format!("{}: refused, nothing written: {e}", photo.display()))?;
        self.commit(guard, &ini)?;
        let legacy = self.load_legacy(folder);
        self.project_one(photo, &ini, legacy.as_ref(), name)?;
        Ok(())
    }

    /// Remove `keys` from the photo's sidecar section, then reproject the row.
    /// When none of the keys is present nothing is published (contract
    /// section 3). Holds the folder lock throughout.
    pub fn clear(&self, photo: &Path, keys: &[&str]) -> Result<(), String> {
        let (folder, name) = folder_and_name(photo)?;
        with_folder_lock(folder, |guard| {
            let mut ini = load_sidecar(folder)?;
            if clear_metadata(&mut ini, name, keys).is_empty() {
                return Ok(());
            }
            self.commit(guard, &ini)?;
            let legacy = self.load_legacy(folder);
            self.project_one(photo, &ini, legacy.as_ref(), name)?;
            Ok(())
        })
    }

    /// Every indexed photo, hidden included, by capture date ascending,
    /// undated last, then by path.
    pub fn capture_order(&self) -> Result<Vec<PathBuf>, String> {
        let rows = self.query(&Query {
            sort: SortKey::CaptureDate,
            hidden: HiddenFilter::Include,
            ..Query::default()
        })?;
        Ok(rows.into_iter().map(|r| PathBuf::from(r.path)).collect())
    }

    /// Distinct album tokens carried by any indexed photo, hidden included,
    /// with how many photos carry each.
    fn indexed_albums(&self) -> Result<BTreeMap<String, usize>, String> {
        let rows = self.query(&Query {
            hidden: HiddenFilter::Include,
            ..Query::default()
        })?;
        let mut counts = BTreeMap::new();
        for row in rows {
            for token in row.albums {
                *counts.entry(token).or_insert(0) += 1;
            }
        }
        Ok(counts)
    }

    fn book(&self) -> Result<&AlbumBook, String> {
        self.albums
            .as_ref()
            .ok_or_else(|| "albums are not stored in this session".to_string())
    }

    /// Refuse a token that is in neither the book nor the index.
    fn require_album(&self, token: &str) -> Result<(), String> {
        let in_book = match &self.albums {
            Some(book) => book.record(token)?.is_some(),
            None => false,
        };
        if in_book || self.indexed_albums()?.contains_key(token) {
            Ok(())
        } else {
            Err(format!("no such album {token}"))
        }
    }

    /// Set the photo's full album list through the same partial update, durable
    /// publish and reproject path as a keywords save.
    fn change_membership(&self, photo: &Path, token: &str, add: bool) -> Result<(), String> {
        self.require_album(token)?;
        let (folder, name) = folder_and_name(photo)?;
        // The list is read under the same lock as its write.
        with_folder_lock(folder, |guard| {
            let ini = load_sidecar(folder)?;
            let legacy = self.load_legacy(folder);
            let mut list = read_metadata(&ini, legacy.as_ref(), name)
                .map_err(|e| format!("{}: {e}", photo.display()))?
                .metadata
                .albums
                .unwrap_or_default();
            let present = list.iter().any(|t| t == token);
            if add == present {
                return Ok(());
            }
            if add {
                list.push(token.to_string());
            } else {
                list.retain(|t| t != token);
            }
            self.write_locked(
                guard,
                photo,
                folder,
                name,
                &DurableMetadata {
                    albums: Some(list),
                    ..DurableMetadata::default()
                },
            )
        })
    }

    /// Rows matching `q`.
    pub fn query(&self, q: &Query) -> Result<Vec<PhotoRow>, String> {
        self.lock()
            .query(q)
            .map_err(|e| format!("query failed: {e}"))
    }

    /// The projected row for `photo`, if indexed.
    pub fn photo(&self, photo: &Path) -> Result<Option<PhotoRow>, String> {
        self.lock()
            .photo(photo)
            .map_err(|e| format!("{}: {e}", photo.display()))
    }
}

/// What the shared refusal checks of a move or a copy settled on.
struct Transfer {
    name: String,
    src_folder: PathBuf,
    dest: PathBuf,
}

/// Canonical form of `p` when it resolves, else `p` as given.
/// The `YYYY-MM` of a canonical `YYYY-MM-DDTHH:MM:SS` capture value, or
/// `None` when the value is not in that shape.
fn capture_month(value: &str) -> Option<String> {
    let month = value.get(..7)?;
    let b = month.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    (digits(0..4) && b[4] == b'-' && digits(5..7)).then(|| month.to_owned())
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

impl SidecarMetadata {
    /// Every refusal check shared by a move and a copy, in order, before any
    /// write. `verb` names the operation in the messages.
    fn check_transfer(&self, photo: &Path, folder: &Path, verb: &str) -> Result<Transfer, String> {
        let (src_folder, name) = folder_and_name(photo)?;
        if canon(src_folder) == canon(folder) {
            return Err(format!("{name} is already in {}", folder.display()));
        }
        if !folder.is_dir() {
            return Err(format!(
                "cannot {verb} {name}: {} is not an existing folder",
                folder.display()
            ));
        }
        if !std::fs::metadata(photo)
            .map(|m| m.is_file())
            .unwrap_or(false)
        {
            return Err(format!(
                "cannot {verb} {name}: {} is not an existing file",
                photo.display()
            ));
        }
        let dest = folder.join(name);
        if std::fs::symlink_metadata(&dest).is_ok() {
            return Err(format!(
                "cannot {verb} {name}: {} already exists",
                dest.display()
            ));
        }
        Ok(Transfer {
            name: name.to_string(),
            src_folder: src_folder.to_path_buf(),
            dest,
        })
    }

    fn require_unindexed(&self, t: &Transfer, verb: &str) -> Result<(), String> {
        let existing = self
            .lock()
            .id_for(&t.dest)
            .map_err(|e| format!("{}: {e}", t.dest.display()))?;
        if existing.is_some() {
            return Err(format!(
                "cannot {verb} {}: {} already has a row in the library index",
                t.name,
                t.dest.display()
            ));
        }
        Ok(())
    }
}

// [claude-code 2026-11-03] No binary caller yet (recovery is caller-invoked and
// the UI does not offer it in this increment); tests reach it through lib.rs.
#[allow(dead_code)]
/// The record sections for `name` in `ini`, normalised to the current prefixes
/// and read in a fixed order, as one lossless text. Empty when there are none.
/// `ini` itself is not changed.
fn records_text(ini: &LosslessIni, name: &str) -> Result<String, String> {
    let mut from = ini.clone();
    let mut carried = LosslessIni::parse_bytes(None).map_err(|e| e.to_string())?;
    move_records(&mut from, &mut carried, name, name).map_err(|e| e.to_string())?;
    Ok(carried.to_string_lossless())
}

impl SidecarMetadata {
    /// Finish a move that stopped part way, given the original move's
    /// arguments. It inspects the image file, the destination sidecar, the
    /// source sidecar and the index row, finishes whichever is undone in the
    /// move's order, and returns the new path.
    ///
    /// - File: at the destination only is the expected half-done state. At
    ///   both, with equal bytes, the old name is removed (`move_photo` moves
    ///   the file with one rename and never produces this state; it is handled
    ///   as defensive input, for example a tree left by an older build). At
    ///   the source only,
    ///   the move never started and this REFUSES (call `move_photo`); it does
    ///   not complete a move that was not begun. At neither, or at both with
    ///   different bytes, it refuses.
    /// - Sidecars: records in the source and absent from the destination are
    ///   carried (destination first, then the source is cleared); equal
    ///   records in both are removed from the source; differing records in
    ///   both refuse, never merged. A source sidecar that does not exist is
    ///   never created.
    /// - Index row: still at the old path is moved with `move_path`, keeping
    ///   its id; then the destination sidecar is reprojected. A row at both
    ///   paths, or at neither, refuses.
    ///
    /// Idempotent: on a converged tree a second call writes no sidecar and
    /// moves no row. Nothing is overwritten. The legacy INI is never opened
    /// for write.
    ///
    /// Both folders' locks are held, taken in canonical path order, from the
    /// first read to the reprojection.
    #[allow(dead_code)] // no binary caller yet, see records_text
    pub fn recover_move(&self, photo: &Path, folder: &Path) -> Result<PathBuf, String> {
        let (src_folder, _) = folder_and_name(photo)?;
        with_two_folder_locks(src_folder, folder, |src_guard, dst_guard| {
            self.recover_move_locked(photo, folder, src_guard, dst_guard)
        })
    }

    /// The body of [`SidecarMetadata::recover_move`], under both locks.
    #[allow(dead_code)] // no binary caller yet, see records_text
    fn recover_move_locked(
        &self,
        photo: &Path,
        folder: &Path,
        src_guard: &FileGuard,
        dst_guard: &FileGuard,
    ) -> Result<PathBuf, String> {
        let (src_folder, name) = folder_and_name(photo)?;
        if canon(src_folder) == canon(folder) {
            return Err(format!("{name} is already in {}", folder.display()));
        }
        let dest = folder.join(name);
        let is_file = |p: &Path| std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false);
        let refuse = |why: String| format!("cannot recover the move of {name}: {why}");

        // Everything is inspected before anything is written.
        let src_ini = load_sidecar(src_folder)?;
        let dst_ini = load_sidecar(folder)?;
        let src_records = records_text(&src_ini, name)?;
        let dst_records = records_text(&dst_ini, name)?;
        let mut src_next = src_ini.clone();
        let mut dst_next = dst_ini.clone();
        let (publish_dest, publish_src) = if src_records.is_empty() {
            (false, false)
        } else if dst_records.is_empty() {
            move_records(&mut src_next, &mut dst_next, name, name)
                .map_err(|e| refuse(e.to_string()))?;
            (true, true)
        } else if src_records == dst_records {
            let mut sink = LosslessIni::parse_bytes(None).map_err(|e| e.to_string())?;
            move_records(&mut src_next, &mut sink, name, name)
                .map_err(|e| refuse(e.to_string()))?;
            (false, true)
        } else {
            return Err(refuse(format!(
                "the records for {name} differ between {} and {}; they are never merged",
                src_folder.display(),
                folder.display()
            )));
        };
        let (at_src, at_dest) = (is_file(photo), is_file(&dest));
        match (at_src, at_dest) {
            (false, false) => {
                return Err(refuse(format!(
                    "the file is at neither {} nor {}",
                    photo.display(),
                    dest.display()
                )))
            }
            (true, false) => {
                return Err(refuse(format!(
                    "the move has not started (the file is still at {}); use move_photo",
                    photo.display()
                )))
            }
            (true, true) => {
                let same = std::fs::read(photo).map_err(|e| refuse(e.to_string()))?
                    == std::fs::read(&dest).map_err(|e| refuse(e.to_string()))?;
                if !same {
                    return Err(refuse(format!(
                        "{} and {} both exist with different bytes",
                        photo.display(),
                        dest.display()
                    )));
                }
            }
            (false, true) => {}
        }
        let (old_id, new_id) = {
            let index = self.lock();
            (
                index.id_for(photo).map_err(|e| refuse(e.to_string()))?,
                index.id_for(&dest).map_err(|e| refuse(e.to_string()))?,
            )
        };
        if old_id.is_some() && new_id.is_some() {
            return Err(refuse(format!(
                "the index has a row at both {} and {}",
                photo.display(),
                dest.display()
            )));
        }
        if old_id.is_none() && new_id.is_none() {
            return Err(refuse(format!("{name} has no row in the library index")));
        }

        // Step 1: the old name, only when the file is at both names.
        if at_src {
            std::fs::remove_file(photo)
                .map_err(|e| refuse(format!("removing the old name: {e}")))?;
        }
        // Steps 2 and 3.
        if publish_dest {
            self.commit(dst_guard, &dst_next)
                .map_err(|e| format!("{name}: destination sidecar step failed: {e}"))?;
        }
        if publish_src {
            self.commit(src_guard, &src_next)
                .map_err(|e| format!("{name}: source sidecar step failed: {e}"))?;
        }
        // Step 4 and the reprojection. The reprojection is skipped only when
        // the row was already at the new path and the sidecars needed nothing.
        if old_id.is_some() {
            self.lock()
                .move_path(photo, &dest)
                .map_err(|e| format!("{name}: index step failed: {e}"))?;
        }
        let legacy = self.load_legacy(folder);
        self.project_one(&dest, &dst_next, legacy.as_ref(), name)
            .map_err(|e| format!("{name}: reprojection step failed: {e}"))?;
        Ok(dest)
    }

    /// The body of `move_photo`, under both folders' locks.
    fn move_photo_locked(
        &self,
        photo: &Path,
        folder: &Path,
        t: Transfer,
        src_guard: &FileGuard,
        dst_guard: &FileGuard,
    ) -> Result<PathBuf, String> {
        let mut src_ini = load_sidecar(&t.src_folder)?;
        let mut dst_ini = load_sidecar(folder)?;
        let dst_before = dst_ini.to_string_lossless();
        let mut src_next = src_ini.clone();
        let mut dst_next = dst_ini.clone();
        move_records(&mut src_next, &mut dst_next, &t.name, &t.name)
            .map_err(|e| format!("cannot move {}: {e}", t.name))?;
        self.require_unindexed(&t, "move")?;
        let indexed = self.photo(photo)?.is_some();
        if !indexed {
            return Err(format!("{} is not in the library index", t.name));
        }
        let carried = dst_next.to_string_lossless() != dst_before;
        src_ini = src_next;
        dst_ini = dst_next;

        // Step 1: the image file, never overwriting.
        fotella_core::rename_no_replace(photo, &t.dest)
            .map_err(|e| format!("cannot move {}: {e}", t.name))?;
        self.after_step(&t.name, MoveStep::File)?;
        // Steps 2 and 3: destination sidecar first, then the source.
        if carried {
            self.commit(dst_guard, &dst_ini)
                .map_err(|e| format!("{}: destination sidecar step failed: {e}", t.name))?;
            self.after_step(&t.name, MoveStep::DestSidecar)?;
            if src_guard.target().exists() {
                self.commit(src_guard, &src_ini)
                    .map_err(|e| format!("{}: source sidecar step failed: {e}", t.name))?;
                self.after_step(&t.name, MoveStep::SrcSidecar)?;
            }
        }
        // Step 4: the index row.
        self.lock()
            .move_path(photo, &t.dest)
            .map_err(|e| format!("{}: index step failed: {e}", t.name))?;
        self.after_step(&t.name, MoveStep::IndexRow)?;
        let legacy = self.load_legacy(folder);
        self.project_one(&t.dest, &dst_ini, legacy.as_ref(), &t.name)
            .map_err(|e| format!("{}: reprojection step failed: {e}", t.name))?;
        Ok(t.dest)
    }

    /// The body of `copy_photo`, under both folders' locks (the source read
    /// feeds the destination write).
    fn copy_photo_locked(
        &self,
        photo: &Path,
        folder: &Path,
        t: Transfer,
        dst_guard: &FileGuard,
    ) -> Result<PathBuf, String> {
        let src_ini = load_sidecar(&t.src_folder)?;
        let mut dst_ini = load_sidecar(folder)?;
        let dst_before = dst_ini.to_string_lossless();
        copy_records(&src_ini, &mut dst_ini, &t.name, &t.name)
            .map_err(|e| format!("cannot copy {}: {e}", t.name))?;
        self.require_unindexed(&t, "copy")?;
        let carried = dst_ini.to_string_lossless() != dst_before;

        let copy_bytes = || -> std::io::Result<()> {
            let mut from = std::fs::File::open(photo)?;
            let mut to = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&t.dest)?;
            std::io::copy(&mut from, &mut to)?;
            to.sync_all()
        };
        if let Err(e) = copy_bytes() {
            return Err(format!("cannot copy {}: {e}", t.name));
        }
        if carried {
            self.commit(dst_guard, &dst_ini)
                .map_err(|e| format!("{}: destination sidecar step failed: {e}", t.name))?;
        }
        let meta = std::fs::metadata(&t.dest)
            .map_err(|e| format!("{}: index step failed: {e}", t.name))?;
        let extension = t
            .dest
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or_default()
            .to_lowercase();
        self.lock()
            .upsert(&ScannedPhoto {
                path: t.dest.clone(),
                size: meta.len(),
                modified: meta.modified().ok(),
                extension,
            })
            .map_err(|e| format!("{}: index step failed: {e}", t.name))?;
        let legacy = self.load_legacy(folder);
        self.project_one(&t.dest, &dst_ini, legacy.as_ref(), &t.name)
            .map_err(|e| format!("{}: reprojection step failed: {e}", t.name))?;
        Ok(t.dest)
    }
}

impl MetadataStore for SidecarMetadata {
    fn load(&self, photo: &Path) -> Result<PhotoMeta, String> {
        let m = self.read(photo)?;
        Ok(PhotoMeta {
            star: m.star.unwrap_or(false),
            caption: m.caption.unwrap_or_default(),
            keywords: m.keywords.unwrap_or_default(),
            hidden: m.hidden.unwrap_or(false),
            capture: self.photo(photo)?.and_then(|row| {
                Some(CaptureDate {
                    source: CaptureSource::from_name(row.capture_date_source.as_deref()?)?,
                    value: row.capture_date?,
                })
            }),
        })
    }

    fn save(&self, photo: &Path, field: MetaField, meta: &PhotoMeta) -> Result<(), String> {
        let mut change = DurableMetadata::default();
        match field {
            MetaField::Star => change.star = Some(meta.star),
            MetaField::Caption => change.caption = Some(meta.caption.clone()),
            MetaField::Keywords => change.keywords = Some(meta.keywords.clone()),
            MetaField::Hidden => change.hidden = Some(meta.hidden),
            MetaField::CaptureDate => {
                return Err(format!(
                    "{}: the capture date is not saved this way; use set_capture_date",
                    photo.display()
                ))
            }
        }
        self.write(photo, &change)
    }

    fn matching(&self, filter: MetaFilter) -> Result<Option<Vec<PathBuf>>, String> {
        let rows = self.query(&Query {
            starred_only: filter.starred_only,
            hidden: if filter.show_hidden {
                HiddenFilter::Include
            } else {
                HiddenFilter::Exclude
            },
            ..Query::default()
        })?;
        Ok(Some(
            rows.into_iter().map(|r| PathBuf::from(r.path)).collect(),
        ))
    }

    fn search(&self, q: &SearchQuery) -> Result<Option<Vec<PathBuf>>, String> {
        let needle = q.text.trim();
        let mut text_albums = Vec::new();
        if !needle.is_empty() {
            let lowered = needle.to_lowercase();
            for info in self.albums()? {
                if info.title.to_lowercase().contains(&lowered) {
                    text_albums.push(info.token);
                }
            }
        }
        let rows = self.query(&Query {
            text: (!needle.is_empty()).then(|| needle.to_string()),
            text_albums,
            album: q.album.clone(),
            starred_only: q.filter.starred_only,
            hidden: if q.filter.show_hidden {
                HiddenFilter::Include
            } else {
                HiddenFilter::Exclude
            },
            sort: SortKey::CaptureDate,
            ..Query::default()
        })?;
        Ok(Some(
            rows.into_iter().map(|r| PathBuf::from(r.path)).collect(),
        ))
    }

    fn capture_order(&self) -> Result<Option<Vec<PathBuf>>, String> {
        SidecarMetadata::capture_order(self).map(Some)
    }

    fn capture_months(&self) -> Result<Option<Vec<(PathBuf, Option<String>)>>, String> {
        let rows = self.query(&Query {
            hidden: HiddenFilter::Include,
            ..Query::default()
        })?;
        Ok(Some(
            rows.into_iter()
                .map(|r| {
                    let month = r.capture_date.as_deref().and_then(capture_month);
                    (PathBuf::from(r.path), month)
                })
                .collect(),
        ))
    }

    fn albums(&self) -> Result<Vec<AlbumInfo>, String> {
        let counts = self.indexed_albums()?;
        let mut by_token: BTreeMap<String, AlbumInfo> = BTreeMap::new();
        if let Some(book) = &self.albums {
            for r in book.records()? {
                by_token.insert(
                    r.token.clone(),
                    AlbumInfo {
                        members: counts.get(&r.token).copied().unwrap_or(0),
                        token: r.token,
                        title: r.title,
                        description: r.description,
                    },
                );
            }
        }
        for (token, members) in counts {
            by_token.entry(token.clone()).or_insert(AlbumInfo {
                title: token.clone(),
                token,
                description: String::new(),
                members,
            });
        }
        let mut out: Vec<AlbumInfo> = by_token.into_values().collect();
        out.sort_by(|a, b| {
            a.title
                .to_lowercase()
                .cmp(&b.title.to_lowercase())
                .then_with(|| a.token.cmp(&b.token))
        });
        Ok(out)
    }

    fn create_album(&self, title: &str, description: &str) -> Result<AlbumInfo, String> {
        let book = self.book()?;
        checked_title(title)?;
        let indexed: BTreeSet<String> = self.indexed_albums()?.into_keys().collect();
        let r = book.create(title, description, &indexed)?;
        Ok(AlbumInfo {
            token: r.token,
            title: r.title,
            description: r.description,
            members: 0,
        })
    }

    fn describe_album(
        &self,
        token: &str,
        title: &str,
        description: &str,
    ) -> Result<AlbumInfo, String> {
        let book = self.book()?;
        checked_title(title)?;
        let counts = self.indexed_albums()?;
        if book.record(token)?.is_none() && !counts.contains_key(token) {
            return Err(format!("no such album {token}"));
        }
        let r = book.describe(token, title, description)?;
        Ok(AlbumInfo {
            members: counts.get(token).copied().unwrap_or(0),
            token: r.token,
            title: r.title,
            description: r.description,
        })
    }

    fn add_to_album(&self, photo: &Path, token: &str) -> Result<(), String> {
        self.change_membership(photo, token, true)
    }

    fn remove_from_album(&self, photo: &Path, token: &str) -> Result<(), String> {
        self.change_membership(photo, token, false)
    }

    fn set_capture_date(&self, photo: &Path, text: &str) -> Result<CaptureDate, String> {
        let Some(value) = normalise_capture_date(text) else {
            return Err(format!(
                "{}: \"{text}\" is not a date; use YYYY-MM-DD HH:MM:SS",
                photo.display()
            ));
        };
        self.write(
            photo,
            &DurableMetadata {
                capture_date: Some(value),
                ..DurableMetadata::default()
            },
        )?;
        match self.load(photo)?.capture {
            Some(c) if c.source == CaptureSource::Fotella => Ok(c),
            other => Err(format!(
                "{}: the capture date was written but the index reads back {other:?}",
                photo.display()
            )),
        }
    }

    fn clear(&self, photo: &Path, field: MetaField) -> Result<PhotoMeta, String> {
        let key = match field {
            MetaField::Star => KEY_STAR,
            MetaField::Caption => KEY_CAPTION,
            MetaField::Keywords => KEY_KEYWORDS,
            MetaField::Hidden => KEY_HIDDEN,
            MetaField::CaptureDate => KEY_CAPTURE_DATE,
        };
        SidecarMetadata::clear(self, photo, &[key])?;
        self.load(photo)
    }

    /// Move the photo into `folder`. Four things are touched, in this order:
    /// the image file (one atomic no-replace rename through
    /// `fotella_core::rename_no_replace`, so the file is never at both names
    /// and a cross-volume move fails with nothing moved), the destination `.fotella.ini` (published first, so a crash
    /// between the two sidecar writes duplicates the records rather than
    /// losing them), the source `.fotella.ini` (sections removed), and the
    /// index row (`move_path` keeps the row id, then the row is reprojected
    /// from the destination sidecar). Every refusal is checked before any
    /// write. If the rename fails, nothing was moved and the move is refused.
    /// A failure at any later
    /// step returns `Err` naming the step and leaves what was done in place;
    /// [`SidecarMetadata::recover_move`] finishes such a move. The test seam
    /// `with_move_fault` fires after each step that ran (steps 2 and 3 are
    /// skipped, and fire nothing, for a photo with no sections). The legacy
    /// INI is never opened for write.
    ///
    /// Both folders' locks are held, taken in canonical path order, from the
    /// sidecar reads to the reprojection.
    fn move_photo(&self, photo: &Path, folder: &Path) -> Result<PathBuf, String> {
        let t = self.check_transfer(photo, folder, "move")?;
        let src_folder = t.src_folder.clone();
        with_two_folder_locks(&src_folder, folder, |src_guard, dst_guard| {
            self.move_photo_locked(photo, folder, t, src_guard, dst_guard)
        })
    }

    fn duplicates(&self) -> Result<Option<Vec<Vec<PathBuf>>>, String> {
        let groups = self
            .lock()
            .exact_duplicates()
            .map_err(|e| format!("duplicate query failed: {e}"))?;
        Ok(Some(
            groups
                .into_iter()
                .map(|g| g.into_iter().map(PathBuf::from).collect())
                .collect(),
        ))
    }

    /// The photos among `photos` with any key classified as a two-writer
    /// conflict. Read-only. A photo whose sidecar cannot be read fails the call
    /// with its path, as `load` would.
    fn conflicts(&self, photos: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        for photo in photos {
            let (folder, name) = folder_and_name(photo)?;
            let ini = load_sidecar(folder)?;
            let legacy = self.load_legacy(folder);
            let read = read_metadata(&ini, legacy.as_ref(), name)
                .map_err(|e| format!("{}: {e}", photo.display()))?;
            if read
                .provenance
                .iter()
                .any(|(_, p)| *p == Provenance::Conflict)
            {
                out.push(photo.clone());
            }
        }
        Ok(out)
    }

    /// Copy the photo into `folder` under the same name. A copy is a new
    /// identity: it gets its own index row, and undo and redo history are not
    /// carried. The source file, sidecar and row are untouched. Order: the
    /// bytes (create-new, never overwriting, synced), the destination sidecar
    /// when any section was carried, then the new row and its projection.
    fn copy_photo(&self, photo: &Path, folder: &Path) -> Result<PathBuf, String> {
        let t = self.check_transfer(photo, folder, "copy")?;
        let src_folder = t.src_folder.clone();
        with_two_folder_locks(&src_folder, folder, |_src_guard, dst_guard| {
            self.copy_photo_locked(photo, folder, t, dst_guard)
        })
    }
}
