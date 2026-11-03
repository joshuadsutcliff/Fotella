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

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fotella_catalog::{CatalogIndex, DurableMetadata, HiddenFilter, LosslessIni, PhotoRow, Query};
use fotella_edit::{edit_section, read_metadata, seed_metadata_from_legacy, write_metadata};
use fotella_ui::metadata::{MetaField, MetaFilter, MetadataStore, PhotoMeta};

use crate::sidecar::{publish, read_optional, FOTELLA_SIDECAR};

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

/// The sidecar-backed metadata store over a catalog index.
pub struct SidecarMetadata {
    index: Mutex<CatalogIndex>,
    legacy_file: Option<String>,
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
        }
    }

    /// Give the index back, for a restart.
    #[allow(dead_code)] // used by the library test seam, not the binary
    pub fn into_index(self) -> CatalogIndex {
        self.index.into_inner().unwrap_or_else(|e| e.into_inner())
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
        self.lock()
            .project_metadata(photo, &read.metadata, None, None, has_edits)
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
            let mut ini = match load_sidecar(folder) {
                Ok(ini) => ini,
                Err(reason) => {
                    report.refused.push((folder.to_path_buf(), reason));
                    continue;
                }
            };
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
                    match publish(&folder.join(FOTELLA_SIDECAR), &ini.to_string_lossless()) {
                        Ok(()) => report.seeded_folders += 1,
                        Err(reason) => {
                            report.refused.push((folder.to_path_buf(), reason));
                            continue;
                        }
                    }
                }
            }
            for photo in members {
                let outcome = folder_and_name(photo)
                    .and_then(|(_, name)| self.project_one(photo, &ini, legacy.as_ref(), name));
                match outcome {
                    Ok(true) => report.projected += 1,
                    Ok(false) => {}
                    Err(reason) => report.refused.push((photo.to_path_buf(), reason)),
                }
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
    pub fn write(&self, photo: &Path, change: &DurableMetadata) -> Result<(), String> {
        let (folder, name) = folder_and_name(photo)?;
        let mut ini = load_sidecar(folder)?;
        write_metadata(&mut ini, name, change);
        publish(&folder.join(FOTELLA_SIDECAR), &ini.to_string_lossless())?;
        let legacy = self.load_legacy(folder);
        self.project_one(photo, &ini, legacy.as_ref(), name)?;
        Ok(())
    }

    /// Rows matching `q`.
    pub fn query(&self, q: &Query) -> Result<Vec<PhotoRow>, String> {
        self.lock()
            .query(q)
            .map_err(|e| format!("query failed: {e}"))
    }

    /// The projected row for `photo`, if indexed.
    #[allow(dead_code)] // used by the library test seam, not the binary
    pub fn photo(&self, photo: &Path) -> Result<Option<PhotoRow>, String> {
        self.lock()
            .photo(photo)
            .map_err(|e| format!("{}: {e}", photo.display()))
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
        })
    }

    fn save(&self, photo: &Path, field: MetaField, meta: &PhotoMeta) -> Result<(), String> {
        let mut change = DurableMetadata::default();
        match field {
            MetaField::Star => change.star = Some(meta.star),
            MetaField::Caption => change.caption = Some(meta.caption.clone()),
            MetaField::Keywords => change.keywords = Some(meta.keywords.clone()),
            MetaField::Hidden => change.hidden = Some(meta.hidden),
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
}
