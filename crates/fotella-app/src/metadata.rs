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
use std::sync::Mutex;

use fotella_catalog::authority::{
    KEY_CAPTION, KEY_CAPTURE_DATE, KEY_HIDDEN, KEY_KEYWORDS, KEY_STAR,
};
use fotella_catalog::{
    normalise_capture_date, CatalogIndex, DurableMetadata, HiddenFilter, LosslessIni, PhotoRow,
    Query, SortKey,
};
use fotella_edit::{
    clear_metadata, edit_section, read_metadata, seed_metadata_from_legacy, write_metadata,
};
use fotella_ui::metadata::{
    AlbumInfo, CaptureDate, CaptureSource, MetaField, MetaFilter, MetadataStore, PhotoMeta,
    SearchQuery,
};

use crate::albums::{checked_title, AlbumBook};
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
    albums: Option<AlbumBook>,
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
        write_metadata(&mut ini, name, change)
            .map_err(|e| format!("{}: refused, nothing written: {e}", photo.display()))?;
        publish(&folder.join(FOTELLA_SIDECAR), &ini.to_string_lossless())?;
        let legacy = self.load_legacy(folder);
        self.project_one(photo, &ini, legacy.as_ref(), name)?;
        Ok(())
    }

    /// Remove `keys` from the photo's sidecar section, then reproject the row.
    /// When none of the keys is present nothing is published (contract
    /// section 3).
    pub fn clear(&self, photo: &Path, keys: &[&str]) -> Result<(), String> {
        let (folder, name) = folder_and_name(photo)?;
        let mut ini = load_sidecar(folder)?;
        if clear_metadata(&mut ini, name, keys).is_empty() {
            return Ok(());
        }
        publish(&folder.join(FOTELLA_SIDECAR), &ini.to_string_lossless())?;
        let legacy = self.load_legacy(folder);
        self.project_one(photo, &ini, legacy.as_ref(), name)?;
        Ok(())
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
        let mut list = self.read(photo)?.albums.unwrap_or_default();
        let present = list.iter().any(|t| t == token);
        if add == present {
            return Ok(());
        }
        if add {
            list.push(token.to_string());
        } else {
            list.retain(|t| t != token);
        }
        self.write(
            photo,
            &DurableMetadata {
                albums: Some(list),
                ..DurableMetadata::default()
            },
        )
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
}
