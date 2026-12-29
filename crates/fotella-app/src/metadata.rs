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
    clear_metadata, copy_records, edit_section, move_records, move_records_within, read_metadata,
    seed_edits_from_legacy, seed_metadata_from_legacy, write_metadata,
};
use fotella_ui::metadata::{
    AlbumInfo, CaptureDate, CaptureSource, MetaField, MetaFilter, MetadataStore, PhotoMeta,
    SearchQuery,
};

use crate::albums::{checked_title, AlbumBook};
use crate::moves::MoveJournal;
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

/// The sidecar section that holds a folder's own flags.
pub const FOLDER_SECTION: &str = "fotella.folder";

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
    /// Test seam: fired after a move's intent is journaled, before step 1.
    intent_fault: Option<Arc<IntentHook>>,
    /// The move-intent journal every move appends to, when installed.
    journal: Option<MoveJournal>,
}

/// A hook fired after a move's intent is journaled. An `Err` stops the move
/// there, before the image step.
pub type IntentHook = dyn Fn() -> Result<(), String> + Send + Sync;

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
    /// The store the running app uses: Picasa courtesy seeding on (WI-17).
    pub fn production(index: CatalogIndex) -> Self {
        Self::new(index, Some(PICASA_COURTESY_FILE.to_string()))
    }

    /// A store over `index`. `legacy_file` is the legacy app's per-folder INI
    /// file name, or `None` for no courtesy read.
    pub fn new(index: CatalogIndex, legacy_file: Option<String>) -> Self {
        SidecarMetadata {
            index: Mutex::new(index),
            legacy_file,
            albums: None,
            fault: None,
            move_fault: None,
            intent_fault: None,
            journal: None,
        }
    }

    /// Journal every move to the move-intent journal at `path` (see
    /// `crate::moves`), so a move a crash interrupts is finished at startup.
    pub fn with_move_journal(mut self, path: PathBuf) -> Self {
        self.journal = Some(MoveJournal::new(path));
        self
    }

    /// Test seam: fire `hook` after a move's intent is journaled, before the
    /// image step. An `Err` stops the move there, as a crash would.
    // Only tests call this, as with `with_fault`.
    #[allow(dead_code)]
    #[doc(hidden)]
    pub fn with_intent_fault(mut self, hook: Arc<IntentHook>) -> Self {
        self.intent_fault = Some(hook);
        self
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
    /// absent or unparseable. For the Picasa courtesy file the exact names
    /// are probed in [`legacy_names`] order, so `.picasa.ini` wins when both
    /// exist. A case-insensitive match is tried only when no exact name
    /// exists, because `folder.join(name)` is case-sensitive on Linux.
    fn load_legacy(&self, folder: &Path) -> Option<LosslessIni> {
        let bytes = read_optional(&legacy_path(folder, self.legacy_file.as_deref()?)?).ok()??;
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
                        // E18: the legacy `filters=` ids Fotella has an op for,
                        // once, never over a Fotella edit record. A RAW photo
                        // is left alone (its record is a different version). A
                        // line that cannot be read is skipped, not fatal.
                        if !photo.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                            fotella_image::RAW_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
                        }) && seed_edits_from_legacy(&mut ini, legacy, name)
                            .is_ok_and(|s| s.seeded())
                        {
                            seeded = true;
                        }
                    }
                    if seeded {
                        self.commit(guard, &ini)?;
                        report.seeded_folders += 1;
                    }
                }
                let mut batch = Vec::with_capacity(members.len());
                for photo in &members {
                    let outcome = folder_and_name(photo).and_then(|(_, name)| {
                        let read = read_metadata(&ini, legacy.as_ref(), name)
                            .map_err(|e| format!("{}: {e}", photo.display()))?;
                        let has_edits = ini.section(&edit_section(name)).is_some();
                        let derived = crate::capture::derive(photo);
                        Ok((photo.as_path(), read.metadata, derived, None, has_edits))
                    });
                    match outcome {
                        Ok(item) => batch.push(item),
                        Err(reason) => report.refused.push((photo.to_path_buf(), reason)),
                    }
                }
                for chunk in batch.chunks(100) {
                    let count = self
                        .lock()
                        .project_metadata_batch(chunk)
                        .map_err(|e| format!("{}: {e}", folder.display()))?;
                    report.projected += count;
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

    /// Write each `Some` star, caption and keyword field of `offer` that the
    /// photo does not hold yet, through the one write path, and return the
    /// fields written. A field Fotella already holds, cleared included, is
    /// kept. The read and the write hold the folder lock (WI-17 import).
    pub fn fill_absent(
        &self,
        photo: &Path,
        offer: &DurableMetadata,
    ) -> Result<DurableMetadata, String> {
        let (folder, name) = folder_and_name(photo)?;
        with_folder_lock(folder, |guard| {
            let ini = load_sidecar(folder)?;
            let legacy = self.load_legacy(folder);
            let have = read_metadata(&ini, legacy.as_ref(), name)
                .map_err(|e| format!("{}: {e}", photo.display()))?
                .metadata;
            let change = DurableMetadata {
                star: offer.star.filter(|_| have.star.is_none()),
                caption: offer.caption.clone().filter(|_| have.caption.is_none()),
                keywords: offer.keywords.clone().filter(|_| have.keywords.is_none()),
                ..DurableMetadata::default()
            };
            if change != DurableMetadata::default() {
                self.write_locked(guard, photo, folder, name, &change)?;
            }
            Ok(change)
        })
    }

    /// Remove the star, caption and keyword fields of `wrote` that still hold
    /// the value written, and return how many were removed. A field changed
    /// since is kept. Holds the folder lock (WI-17 import undo).
    pub fn clear_if_unchanged(
        &self,
        photo: &Path,
        wrote: &DurableMetadata,
    ) -> Result<usize, String> {
        let (folder, name) = folder_and_name(photo)?;
        with_folder_lock(folder, |guard| {
            let mut ini = load_sidecar(folder)?;
            let legacy = self.load_legacy(folder);
            let have = read_metadata(&ini, legacy.as_ref(), name)
                .map_err(|e| format!("{}: {e}", photo.display()))?
                .metadata;
            let mut keys = Vec::new();
            if wrote.star.is_some() && have.star == wrote.star {
                keys.push(KEY_STAR);
            }
            if wrote.caption.is_some() && have.caption == wrote.caption {
                keys.push(KEY_CAPTION);
            }
            if wrote.keywords.is_some() && have.keywords == wrote.keywords {
                keys.push(KEY_KEYWORDS);
            }
            let removed = clear_metadata(&mut ini, name, &keys).len();
            if removed > 0 {
                self.commit(guard, &ini)?;
                let legacy = self.load_legacy(folder);
                self.project_one(photo, &ini, legacy.as_ref(), name)?;
            }
            Ok(removed)
        })
    }

    /// The album book, when this store keeps one.
    pub fn album_book(&self) -> Option<&AlbumBook> {
        self.albums.as_ref()
    }

    /// Whether `photo` is in the album `token`.
    pub fn in_album(&self, photo: &Path, token: &str) -> Result<bool, String> {
        Ok(self
            .read(photo)?
            .albums
            .is_some_and(|list| list.iter().any(|t| t == token)))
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
    /// The source file name.
    name: String,
    src_folder: PathBuf,
    /// The destination file name (the source name unless renamed).
    dst_name: String,
    dst_folder: PathBuf,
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
        let (_, name) = folder_and_name(photo)?;
        self.check_transfer_to(photo, &folder.join(name), verb)
    }

    /// [`SidecarMetadata::check_transfer`] to the full destination path
    /// `dest`. The same folder under a new name (a rename) is allowed; the
    /// same folder and the same name is refused.
    fn check_transfer_to(&self, photo: &Path, dest: &Path, verb: &str) -> Result<Transfer, String> {
        let (src_folder, name) = folder_and_name(photo)?;
        let (folder, dst_name) = folder_and_name(dest)?;
        if canon(src_folder) == canon(folder) && name == dst_name {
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
        if std::fs::symlink_metadata(dest).is_ok() {
            return Err(format!(
                "cannot {verb} {name}: {} already exists",
                dest.display()
            ));
        }
        Ok(Transfer {
            name: name.to_string(),
            src_folder: src_folder.to_path_buf(),
            dst_name: dst_name.to_string(),
            dst_folder: folder.to_path_buf(),
            dest: dest.to_path_buf(),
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

/// The record sections for `name` in `ini`, normalised to the current prefixes
/// and read in a fixed order, as one lossless text. Empty when there are none.
/// `ini` itself is not changed.
fn records_text(ini: &LosslessIni, name: &str) -> Result<String, String> {
    records_text_as(ini, name, name)
}

/// [`records_text`] for the records of `from`, written as if named `to`, so
/// records under two names compare.
fn records_text_as(ini: &LosslessIni, from: &str, to: &str) -> Result<String, String> {
    let mut source = ini.clone();
    let mut carried = LosslessIni::parse_bytes(None).map_err(|e| e.to_string())?;
    move_records(&mut source, &mut carried, from, to).map_err(|e| e.to_string())?;
    Ok(carried.to_string_lossless())
}

/// Whether the file at `p` has `len` bytes and the BLAKE3 hex `hash`. The
/// size is checked first; the hash is streamed.
fn file_matches(p: &Path, len: u64, hash: &str) -> Result<bool, String> {
    let size = std::fs::metadata(p)
        .map_err(|e| format!("{}: {e}", p.display()))?
        .len();
    if size != len {
        return Ok(false);
    }
    let h = fotella_catalog::hash_file(p).map_err(|e| e.to_string())?;
    Ok(h.as_str() == hash)
}

/// Whether the files at `a` and `b` hold the same bytes: sizes, then
/// streamed hashes.
fn files_equal(a: &Path, b: &Path) -> Result<bool, String> {
    let size = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| m.len())
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let len = size(a)?;
    if len != size(b)? {
        return Ok(false);
    }
    let h = fotella_catalog::hash_file(a).map_err(|e| e.to_string())?;
    file_matches(b, len, h.as_str())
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
    ///
    /// `dest` is the full new path, which may be in the same folder under a
    /// new name (a rename). With `expect`, the journaled source length and
    /// BLAKE3, a file at both names, or at the destination only, must match
    /// them. With no journal data, a file at both names is compared by size
    /// and streamed hash. With `index_was_rebuilt`, a row absent at both
    /// paths is not a refusal: the file and sidecar steps finish and the
    /// index step is skipped, because the first scan projects the row from
    /// the tree.
    ///
    /// The binary calls this from `crate::moves` at startup. The test-facing
    /// wrappers `recover_move` and `recover_move_to` live in
    /// `crate::recovery_seam`, which only the library target compiles, so the
    /// binary carries no unused entry point.
    pub(crate) fn recover_move_expecting(
        &self,
        photo: &Path,
        dest: &Path,
        expect: Option<(u64, &str)>,
        index_was_rebuilt: bool,
    ) -> Result<PathBuf, String> {
        let (src_folder, _) = folder_and_name(photo)?;
        let (folder, _) = folder_and_name(dest)?;
        with_two_folder_locks(src_folder, folder, |src_guard, dst_guard| {
            self.recover_move_locked(photo, dest, expect, index_was_rebuilt, src_guard, dst_guard)
        })
    }

    /// The body of [`SidecarMetadata::recover_move_to`], under both locks
    /// (one guard twice for a rename within a folder).
    fn recover_move_locked(
        &self,
        photo: &Path,
        dest: &Path,
        expect: Option<(u64, &str)>,
        index_was_rebuilt: bool,
        src_guard: &FileGuard,
        dst_guard: &FileGuard,
    ) -> Result<PathBuf, String> {
        let (src_folder, name) = folder_and_name(photo)?;
        let (folder, dst_name) = folder_and_name(dest)?;
        let same_folder = canon(src_folder) == canon(folder);
        if same_folder && name == dst_name {
            return Err(format!("{name} is already in {}", folder.display()));
        }
        let dest = dest.to_path_buf();
        let is_file = |p: &Path| std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false);
        let refuse = |why: String| format!("cannot recover the move of {name}: {why}");

        // Everything is inspected before anything is written. Within one
        // folder there is one sidecar: `dst_next` carries the whole change
        // and `src_next` is unused.
        let src_ini = load_sidecar(src_folder)?;
        let dst_ini = if same_folder {
            src_ini.clone()
        } else {
            load_sidecar(folder)?
        };
        let src_records = records_text_as(&src_ini, name, dst_name)?;
        let dst_records = records_text(&dst_ini, dst_name)?;
        let mut src_next = src_ini.clone();
        let mut dst_next = dst_ini.clone();
        let (publish_dest, publish_src) = if src_records.is_empty() {
            (false, false)
        } else if dst_records.is_empty() {
            if same_folder {
                move_records_within(&mut dst_next, name, dst_name)
                    .map_err(|e| refuse(e.to_string()))?;
                (true, false)
            } else {
                move_records(&mut src_next, &mut dst_next, name, dst_name)
                    .map_err(|e| refuse(e.to_string()))?;
                (true, true)
            }
        } else if src_records == dst_records {
            let mut sink = LosslessIni::parse_bytes(None).map_err(|e| e.to_string())?;
            if same_folder {
                move_records(&mut dst_next, &mut sink, name, name)
                    .map_err(|e| refuse(e.to_string()))?;
                (true, false)
            } else {
                move_records(&mut src_next, &mut sink, name, name)
                    .map_err(|e| refuse(e.to_string()))?;
                (false, true)
            }
        } else {
            return Err(refuse(format!(
                "the records for {name} differ between {} and {}; they are never merged",
                photo.display(),
                dest.display()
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
                let same = match expect {
                    Some((len, hash)) => {
                        file_matches(photo, len, hash).map_err(refuse)?
                            && file_matches(&dest, len, hash).map_err(refuse)?
                    }
                    None => files_equal(photo, &dest).map_err(refuse)?,
                };
                if !same {
                    return Err(refuse(format!(
                        "{} and {} both exist with different bytes",
                        photo.display(),
                        dest.display()
                    )));
                }
            }
            (false, true) => {
                if let Some((len, hash)) = expect {
                    if !file_matches(&dest, len, hash).map_err(refuse)? {
                        return Err(refuse(format!(
                            "{} does not hold the bytes journaled for {}",
                            dest.display(),
                            photo.display()
                        )));
                    }
                }
            }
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
        // After a rebuild the fresh index has no rows yet; the first scan
        // projects this one from the finished tree.
        let rowless = old_id.is_none() && new_id.is_none();
        if rowless && !index_was_rebuilt {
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
        if rowless {
            return Ok(dest);
        }
        let legacy = self.load_legacy(folder);
        self.project_one(&dest, &dst_next, legacy.as_ref(), dst_name)
            .map_err(|e| format!("{name}: reprojection step failed: {e}"))?;
        Ok(dest)
    }

    /// The body of `move_photo`, under both folders' locks.
    fn move_photo_locked(
        &self,
        photo: &Path,
        t: Transfer,
        src_guard: &FileGuard,
        dst_guard: &FileGuard,
    ) -> Result<PathBuf, String> {
        let same_folder = canon(&t.src_folder) == canon(&t.dst_folder);
        let src_ini = load_sidecar(&t.src_folder)?;
        // Within one folder there is one sidecar: `dst_ini` carries the whole
        // change and there is no separate source write.
        let (src_ini, dst_ini, carried) = if same_folder {
            let before = src_ini.to_string_lossless();
            let mut next = src_ini;
            move_records_within(&mut next, &t.name, &t.dst_name)
                .map_err(|e| format!("cannot move {}: {e}", t.name))?;
            let carried = next.to_string_lossless() != before;
            (None, next, carried)
        } else {
            let mut dst_ini = load_sidecar(&t.dst_folder)?;
            let dst_before = dst_ini.to_string_lossless();
            let mut src_next = src_ini;
            move_records(&mut src_next, &mut dst_ini, &t.name, &t.dst_name)
                .map_err(|e| format!("cannot move {}: {e}", t.name))?;
            let carried = dst_ini.to_string_lossless() != dst_before;
            (Some(src_next), dst_ini, carried)
        };
        self.require_unindexed(&t, "move")?;
        let indexed = self.photo(photo)?.is_some();
        if !indexed {
            return Err(format!("{} is not in the library index", t.name));
        }

        // The intent, journaled and synced before the first step.
        let journaled = match &self.journal {
            Some(journal) => {
                let len = std::fs::metadata(photo)
                    .map_err(|e| format!("cannot move {}: {e}", t.name))?
                    .len();
                let hash = fotella_catalog::hash_file(photo)
                    .map_err(|e| format!("cannot move {}: {e}", t.name))?;
                let id = journal
                    .append_intent(photo, &t.dest, len, hash.as_str())
                    .map_err(|e| format!("cannot move {}: {e}", t.name))?;
                Some((journal, id))
            }
            None => None,
        };
        if let Some(hook) = &self.intent_fault {
            hook().map_err(|reason| {
                format!(
                    "{}: move stopped after the intent was journaled: {reason}",
                    t.name
                )
            })?;
        }

        // Step 1: the image file, never overwriting. When it fails nothing
        // was moved, so the intent is closed at once.
        if let Err(e) = fotella_core::rename_no_replace(photo, &t.dest) {
            if let Some((journal, id)) = journaled {
                if let Err(j) = journal.append_done(id) {
                    eprintln!("{}: {j}", t.name);
                }
            }
            return Err(format!("cannot move {}: {e}", t.name));
        }
        // WI-11 change 4: the watcher sees this rename as Fotella's own, by
        // path and identity (the old name absent, the new one this file).
        fotella_catalog::note_own_write(photo);
        fotella_catalog::note_own_write(&t.dest);
        self.after_step(&t.name, MoveStep::File)?;
        // Steps 2 and 3: destination sidecar first, then the source.
        if carried {
            self.commit(dst_guard, &dst_ini)
                .map_err(|e| format!("{}: destination sidecar step failed: {e}", t.name))?;
            self.after_step(&t.name, MoveStep::DestSidecar)?;
            if let Some(src_ini) = &src_ini {
                if src_guard.target().exists() {
                    self.commit(src_guard, src_ini)
                        .map_err(|e| format!("{}: source sidecar step failed: {e}", t.name))?;
                    self.after_step(&t.name, MoveStep::SrcSidecar)?;
                }
            }
        }
        // Step 4: the index row.
        self.lock()
            .move_path(photo, &t.dest)
            .map_err(|e| format!("{}: index step failed: {e}", t.name))?;
        self.after_step(&t.name, MoveStep::IndexRow)?;
        let legacy = self.load_legacy(&t.dst_folder);
        self.project_one(&t.dest, &dst_ini, legacy.as_ref(), &t.dst_name)
            .map_err(|e| format!("{}: reprojection step failed: {e}", t.name))?;
        // Done, before the locks are released. The move itself succeeded, so
        // a failed append is reported, not returned: startup recovery finds
        // the converged tree and closes the intent.
        if let Some((journal, id)) = journaled {
            if let Err(e) = journal.append_done(id) {
                eprintln!("{}: {e}", t.name);
            }
        }
        Ok(t.dest)
    }

    /// Move `photo` to the full path `dest`, which may be in the same folder
    /// under a new name (a rename). See `MetadataStore::move_photo` for the
    /// steps; the same folder and the same name is refused.
    pub fn move_photo_to(&self, photo: &Path, dest: &Path) -> Result<PathBuf, String> {
        let t = self.check_transfer_to(photo, dest, "move")?;
        let (src_folder, dst_folder) = (t.src_folder.clone(), t.dst_folder.clone());
        with_two_folder_locks(&src_folder, &dst_folder, |src_guard, dst_guard| {
            self.move_photo_locked(photo, t, src_guard, dst_guard)
        })
    }

    /// Rename `photo` in its folder to the base name `base`, keeping its
    /// extension (WI-22). The name passes [`fotella_ui::gallery::check_photo_name`]
    /// first. A name another file in the folder holds, in any case, is
    /// refused, so a library moves between case-sensitive and
    /// case-insensitive volumes. The rename is [`Self::move_photo_to`]: the
    /// intent is journaled, the image step never overwrites, and the sidecar
    /// records and the index row (its id, so stars, albums and the edit
    /// stack) move with the name.
    ///
    /// A case-only rename (`a.jpg` to `A.jpg`) goes through a temporary
    /// name as two journaled moves. On a case-insensitive volume both names
    /// are one file, and one journaled move whose two ends alias one file
    /// would let recovery read "the file is at both names" and remove one.
    /// No intent ever has aliasing ends.
    pub fn rename_photo(&self, photo: &Path, base: &str) -> Result<PathBuf, String> {
        let (folder, old) = folder_and_name(photo)?;
        let new_name = fotella_ui::gallery::check_photo_name(old, base)?;
        let mut wanted_lower: Option<String> = None;
        let entries = std::fs::read_dir(folder)
            .map_err(|e| format!("cannot rename {old}: {}: {e}", folder.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("cannot rename {old}: {e}"))?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name != old && eq_ignore_case(&name, &new_name, &mut wanted_lower) {
                return Err(format!(
                    "cannot rename {old}: {name} already exists in {}",
                    folder.display()
                ));
            }
        }
        let dest = folder.join(&new_name);
        if !eq_ignore_case(old, &new_name, &mut wanted_lower) {
            return self.move_photo_to(photo, &dest);
        }
        let temp = folder.join(format!(
            "{}.fotella-rename-{}{}",
            fotella_ui::gallery::rename_base(old),
            std::process::id(),
            fotella_ui::gallery::rename_extension(old),
        ));
        let at = self.move_photo_to(photo, &temp)?;
        self.move_photo_to(&at, &dest)
            .map_err(|e| format!("{e}. The photo is kept as {}", at.display()))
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
            let mut lowered_needle: Option<String> = None;
            for info in self.albums()? {
                if contains_ignore_case(&info.title, needle, &mut lowered_needle) {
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
    /// startup recovery (`crate::moves`) finishes such a move. The test seam
    /// `with_move_fault` fires after each step that ran (steps 2 and 3 are
    /// skipped, and fire nothing, for a photo with no sections). The legacy
    /// INI is never opened for write.
    ///
    /// Both folders' locks are held, taken in canonical path order, from the
    /// sidecar reads to the reprojection. With a move journal installed, the
    /// intent (paths, byte length, BLAKE3) is appended under the locks before
    /// step 1 and `done` after the last step, so `crate::moves` can finish an
    /// interrupted move at startup. This is a thin call to
    /// [`SidecarMetadata::move_photo_to`] with `dest = folder.join(name)`.
    fn move_photo(&self, photo: &Path, folder: &Path) -> Result<PathBuf, String> {
        let (_, name) = folder_and_name(photo)?;
        self.move_photo_to(photo, &folder.join(name))
    }

    fn folder_hidden(&self, folder: &Path) -> Result<bool, String> {
        let ini = load_sidecar(folder)?;
        Ok(ini
            .section(FOLDER_SECTION)
            .and_then(|s| {
                s.get(KEY_HIDDEN)
                    .map(|v| v.trim().eq_ignore_ascii_case("yes"))
            })
            .unwrap_or(false))
    }

    fn set_folder_hidden(&self, folder: &Path, hidden: bool) -> Result<(), String> {
        with_folder_lock(folder, |guard| {
            let mut ini = load_sidecar(folder)?;
            let held = ini
                .section(FOLDER_SECTION)
                .and_then(|s| {
                    s.get(KEY_HIDDEN)
                        .map(|v| v.trim().eq_ignore_ascii_case("yes"))
                })
                .unwrap_or(false);
            if held == hidden {
                return Ok(());
            }
            if hidden {
                ini.set(FOLDER_SECTION, KEY_HIDDEN, "yes");
            } else {
                ini.remove(FOLDER_SECTION, KEY_HIDDEN);
                ini.remove_section_if_empty(FOLDER_SECTION);
            }
            self.commit(guard, &ini)
        })
    }

    fn can_move_photos(&self) -> bool {
        true
    }

    fn move_to_new_folder(
        &self,
        photos: &[PathBuf],
        parent: &Path,
        name: &str,
    ) -> (Vec<PathBuf>, Option<String>) {
        let refuse = |why: String| (Vec::new(), Some(why));
        if let Err(e) = fotella_ui::gallery::check_folder_name(name) {
            return refuse(e);
        }
        if photos.is_empty() {
            return refuse("no photos to move".to_string());
        }
        if !parent.is_dir() {
            return refuse(format!("{} is not an existing folder", parent.display()));
        }
        let target = parent.join(name);
        // Never overwrite: every name is checked before anything is created
        // or moved, and two photos of one name cannot land together.
        let mut seen = BTreeSet::new();
        for photo in photos {
            let Ok((_, file)) = folder_and_name(photo) else {
                return refuse(format!("{} has no file name", photo.display()));
            };
            if std::fs::symlink_metadata(target.join(file)).is_ok() {
                return refuse(format!(
                    "{file} already exists in {}; nothing was moved",
                    target.display()
                ));
            }
            if !seen.insert(file.to_lowercase()) {
                return refuse(format!(
                    "two selected photos are named {file}; nothing was moved"
                ));
            }
            if canon(photo.parent().unwrap_or(photo)) == canon(&target) {
                return refuse(format!("{file} is already in {}", target.display()));
            }
        }
        if target.exists() && !target.is_dir() {
            return refuse(format!("{} exists and is not a folder", target.display()));
        }
        if let Err(e) = std::fs::create_dir_all(&target) {
            return refuse(format!("cannot create {}: {e}", target.display()));
        }
        let mut moved = Vec::new();
        for photo in photos {
            match self.move_photo(photo, &target) {
                Ok(at) => moved.push(at),
                Err(e) => return (moved, Some(e)),
            }
        }
        (moved, None)
    }

    /// See [`SidecarMetadata::rename_photo`].
    fn rename_photo(&self, photo: &Path, base: &str) -> Result<PathBuf, String> {
        SidecarMetadata::rename_photo(self, photo, base)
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
    ///
    /// Groups photos by parent folder so `.fotella.ini`, `.picasa.ini` and any
    /// directory listing for case-insensitive legacy matching are read at most
    /// once per folder rather than once per photo.
    fn conflicts(&self, photos: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        let mut by_folder: BTreeMap<&Path, Vec<&PathBuf>> = BTreeMap::new();
        for photo in photos {
            let (folder, _) = folder_and_name(photo)?;
            by_folder.entry(folder).or_default().push(photo);
        }
        let mut folder_cache: BTreeMap<&Path, (LosslessIni, Option<LosslessIni>)> = BTreeMap::new();
        for folder in by_folder.keys() {
            let ini = load_sidecar(folder)?;
            let legacy = self.load_legacy(folder);
            folder_cache.insert(folder, (ini, legacy));
        }
        let mut out = Vec::new();
        for photo in photos {
            let (folder, name) = folder_and_name(photo)?;
            let (ini, legacy) = &folder_cache[folder];
            let read = read_metadata(ini, legacy.as_ref(), name)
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

/// Picasa 3's per-folder courtesy file. Fotella reads it to seed absent
/// fields once and never writes it (WI-17).
pub const PICASA_COURTESY_FILE: &str = ".picasa.ini";

/// The spelling earlier Picasa versions wrote.
pub const PICASA_OLDER_FILE: &str = "Picasa.ini";

/// The exact names probed for `name`, in order.
pub fn legacy_names(name: &str) -> Vec<&str> {
    if name == PICASA_COURTESY_FILE {
        vec![PICASA_COURTESY_FILE, PICASA_OLDER_FILE]
    } else {
        vec![name]
    }
}

/// The legacy file beside `folder` for the configured `name`: the first
/// exact name that is a file, else a case-insensitive match of any name,
/// ranked by the same order. `None` when there is none.
pub fn legacy_path(folder: &Path, name: &str) -> Option<PathBuf> {
    let names = legacy_names(name);
    if let Some(p) = names.iter().map(|n| folder.join(n)).find(|p| p.is_file()) {
        return Some(p);
    }
    let rank = |p: &Path| {
        let f = p.file_name()?.to_str()?;
        names.iter().position(|n| f.eq_ignore_ascii_case(n))
    };
    let mut hits: Vec<(usize, PathBuf)> = std::fs::read_dir(folder)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .filter_map(|p| rank(&p).map(|r| (r, p)))
        .collect();
    hits.sort();
    hits.into_iter().next().map(|(_, p)| p)
}

/// Case-insensitive string equality with a zero-allocation ASCII fast path and
/// full Unicode fallback when either string contains non-ASCII bytes.
fn eq_ignore_case(candidate: &str, target: &str, target_lower: &mut Option<String>) -> bool {
    if candidate.is_ascii() && target.is_ascii() {
        return candidate.eq_ignore_ascii_case(target);
    }
    let lowered = target_lower.get_or_insert_with(|| target.to_lowercase());
    candidate.to_lowercase() == *lowered
}

/// Case-insensitive substring check with a zero-allocation ASCII fast path and
/// full Unicode fallback when either string contains non-ASCII bytes.
fn contains_ignore_case(haystack: &str, needle: &str, needle_lower: &mut Option<String>) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let nb = needle.as_bytes();
        return haystack
            .as_bytes()
            .windows(nb.len())
            .any(|w| w.eq_ignore_ascii_case(nb));
    }
    let lowered = needle_lower.get_or_insert_with(|| needle.to_lowercase());
    haystack.to_lowercase().contains(lowered.as_str())
}

#[cfg(test)]
mod case_folding_tests {
    use super::*;

    #[test]
    fn eq_ignore_case_handles_ascii_and_unicode() {
        let mut cache = None;
        assert!(eq_ignore_case("IMG_001.JPG", "img_001.jpg", &mut cache));
        assert!(cache.is_none(), "ASCII fast path must not allocate cache");
        assert!(!eq_ignore_case("IMG_001.JPG", "img_002.jpg", &mut cache));
        assert!(eq_ignore_case(
            "Caf\u{00e9}.jpg",
            "CAF\u{00c9}.JPG",
            &mut cache
        ));
        assert!(cache.is_some());

        let mut kelvin_cache = None;
        assert!(eq_ignore_case("\u{212a}.jpg", "k.jpg", &mut kelvin_cache));
    }

    #[test]
    fn contains_ignore_case_handles_ascii_and_unicode() {
        let mut cache = None;
        assert!(contains_ignore_case("Summer Trip 2026", "trip", &mut cache));
        assert!(!contains_ignore_case("Summer", "Summer Trip", &mut cache));
        assert!(cache.is_none(), "ASCII fast path must not allocate cache");
        assert!(contains_ignore_case(
            "Montr\u{00e9}al 2026",
            "MONTR\u{00c9}AL",
            &mut cache
        ));
        assert!(cache.is_some());
    }
}
