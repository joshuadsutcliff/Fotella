//! The durable per-photo metadata the library edits: the star, the caption,
//! the keywords, the hidden state and the capture date, behind the
//! [`MetadataStore`] seam. The app implements the store over the folder
//! sidecar and the catalog index, and owns every date format and parse;
//! [`NoMetadata`] stands in where nothing is stored.

use std::path::{Path, PathBuf};

/// Where a photo's effective capture date came from. One to one with the index's capture_date_source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureSource {
    Exif,
    Fotella,
    Mtime,
}

impl CaptureSource {
    /// The index's spelling: "exif", "fotella", "mtime".
    pub fn name(self) -> &'static str {
        match self {
            CaptureSource::Exif => "exif",
            CaptureSource::Fotella => "fotella",
            CaptureSource::Mtime => "mtime",
        }
    }

    /// The index spelling back to the variant; None for anything else.
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "exif" => Some(CaptureSource::Exif),
            "fotella" => Some(CaptureSource::Fotella),
            "mtime" => Some(CaptureSource::Mtime),
            _ => None,
        }
    }

    /// What Properties shows: "camera (EXIF)", "adjusted in Fotella", "file modified time (UTC)".
    pub fn label(self) -> &'static str {
        match self {
            CaptureSource::Exif => "camera (EXIF)",
            CaptureSource::Fotella => "adjusted in Fotella",
            CaptureSource::Mtime => "file modified time (UTC)",
        }
    }
}

/// A photo's effective capture date. `value` is always canonical `YYYY-MM-DDTHH:MM:SS`; the UI never formats or parses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureDate {
    pub value: String,
    pub source: CaptureSource,
}

/// The durable fields the library edits for one photo. Absent in the sidecar
/// reads as the default. `capture` comes from the index row, `None` when the
/// photo has no row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhotoMeta {
    pub star: bool,
    pub caption: String,
    pub keywords: Vec<String>,
    pub hidden: bool,
    pub capture: Option<CaptureDate>,
}

/// Which field a save writes. A save writes only that one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaField {
    Star,
    Caption,
    Keywords,
    Hidden,
    CaptureDate,
}

impl MetaField {
    /// The field's name as the status line writes it.
    pub fn name(self) -> &'static str {
        match self {
            MetaField::Star => "star",
            MetaField::Caption => "caption",
            MetaField::Keywords => "keywords",
            MetaField::Hidden => "hidden state",
            MetaField::CaptureDate => "capture date",
        }
    }
}

/// The library filter. Default: every photo that is not hidden.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetaFilter {
    pub starred_only: bool,
    pub show_hidden: bool,
}

impl MetaFilter {
    /// Whether this filter admits a photo with `meta`.
    pub fn admits(self, meta: &PhotoMeta) -> bool {
        (self.show_hidden || !meta.hidden) && (!self.starred_only || meta.star)
    }
}

/// A Fotella album as the seam sees it. `token` is the opaque membership token stored per photo; `title` is the record's title, or the token itself when the album has no record; `members` is the indexed member count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumInfo {
    pub token: String,
    pub title: String,
    pub description: String,
    pub members: usize,
}

/// One search over caption, keywords, file name and album title, narrowed to one album's members when `album` is set, and by the star/hidden filter. Empty `text` (after trim) means no text condition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub album: Option<String>,
    pub filter: MetaFilter,
}

/// Why Delete Album is refused by a store that does not support album deletion.
pub const ALBUM_DELETE_OFF: &str = "Deleting albums is not supported by this metadata store";

/// Where the gallery reads and writes durable metadata. The app implements it over the folder sidecar and the catalog index.
pub trait MetadataStore: Send + Sync + 'static {
    /// The photo's four fields, read from storage.
    fn load(&self, photo: &Path) -> Result<PhotoMeta, String>;
    /// Persist `meta`'s value for `field` only, durably, and update the
    /// index. A partial update: every other key is left as found. Not used
    /// for [`MetaField::CaptureDate`]; use [`MetadataStore::set_capture_date`].
    fn save(&self, photo: &Path, field: MetaField, meta: &PhotoMeta) -> Result<(), String>;
    /// The photos `filter` admits, from the library index. `None` means the store has no index, so the gallery filters from what it has loaded.
    fn matching(&self, filter: MetaFilter) -> Result<Option<Vec<PathBuf>>, String>;
    /// Set the photo's capture date override. `text` is raw user input; the
    /// store normalises it and refuses an unparseable value with the reason
    /// and zero writes. On success returns the stored date (source Fotella).
    fn set_capture_date(&self, _photo: &Path, _text: &str) -> Result<CaptureDate, String> {
        Err("metadata is not stored in this session".into())
    }
    /// Clear `field`: removes the field's sidecar key (not an empty value).
    /// For CaptureDate the date reverts to the one derived from the file.
    /// Returns the reloaded meta.
    fn clear(&self, _photo: &Path, _field: MetaField) -> Result<PhotoMeta, String> {
        Err("metadata is not stored in this session".into())
    }
    /// Paths of photos matching `query`. `None` means the store has no index, and the gallery falls back to its own file-name match.
    fn search(&self, _query: &SearchQuery) -> Result<Option<Vec<PathBuf>>, String> {
        Ok(None)
    }
    /// Every indexed photo in capture-date order (ascending, undated last, then path). `None` means the store cannot order, and the gallery keeps its order.
    fn capture_order(&self) -> Result<Option<Vec<PathBuf>>, String> {
        Ok(None)
    }
    /// Every Fotella album the index knows.
    /// Every indexed photo, hidden included, with its capture month as
    /// `YYYY-MM`, or `None` when it has no capture date. The store derives the
    /// month, so the UI parses nothing. `None` means the store keeps no dates
    /// to group by, and the timeline is off.
    #[allow(clippy::type_complexity)]
    fn capture_months(&self) -> Result<Option<Vec<(PathBuf, Option<String>)>>, String> {
        Ok(None)
    }
    /// Every indexed photo, hidden included, with its effective capture date
    /// (override, then EXIF, then file time) in the canonical
    /// `YYYY-MM-DDTHH:MM:SS` form, or `None` when it has no date (WI-24).
    /// The toolbar date filter reads only the `YYYY-MM-DD` prefix. `None`
    /// means the store keeps no dates, and the filter is off.
    ///
    /// The default asks [`MetadataStore::capture_months`] for the photos
    /// and [`MetadataStore::load`] for each dated photo's full date, so a
    /// store that keeps months gives days too. A store with an index may
    /// answer in one query.
    #[allow(clippy::type_complexity)]
    fn capture_days(&self) -> Result<Option<Vec<(PathBuf, Option<String>)>>, String> {
        let Some(months) = self.capture_months()? else {
            return Ok(None);
        };
        Ok(Some(
            months
                .into_iter()
                .map(|(photo, month)| {
                    let day = month
                        .and_then(|_| self.load(&photo).ok()?.capture)
                        .map(|c| c.value);
                    (photo, day)
                })
                .collect(),
        ))
    }

    fn albums(&self) -> Result<Vec<AlbumInfo>, String> {
        Ok(Vec::new())
    }
    /// Every album `photo` belongs to, derived from [`MetadataStore::albums`]
    /// and [`MetadataStore::search`].
    fn photo_albums(&self, photo: &Path) -> Result<Vec<AlbumInfo>, String> {
        let albums = self.albums()?;
        let mut out = Vec::new();
        for album in albums {
            let query = SearchQuery {
                text: String::new(),
                album: Some(album.token.clone()),
                filter: MetaFilter {
                    starred_only: false,
                    show_hidden: true,
                },
            };
            if let Some(paths) = self.search(&query)? {
                if paths.iter().any(|p| p == photo) {
                    out.push(album);
                }
            }
        }
        Ok(out)
    }
    /// Create an album with `title` and `description` and return it.
    fn create_album(&self, _title: &str, _description: &str) -> Result<AlbumInfo, String> {
        Err("albums are not stored in this session".to_string())
    }
    /// Set an album's title and description.
    fn describe_album(
        &self,
        _token: &str,
        _title: &str,
        _description: &str,
    ) -> Result<AlbumInfo, String> {
        Err("albums are not stored in this session".to_string())
    }
    /// Delete the album with `token` (WI-36): its title record, the token in
    /// every member's sidecar and the index membership rows, under the write
    /// lock. Photos are never touched. A token with no record (an "Unnamed
    /// album") is removed the same way. A second run after a crash finishes
    /// the job.
    fn delete_album(&self, _token: &str) -> Result<(), String> {
        Err(ALBUM_DELETE_OFF.to_string())
    }
    /// Add the photo to the album with `token`.
    fn add_to_album(&self, _photo: &Path, _token: &str) -> Result<(), String> {
        Err("albums are not stored in this session".to_string())
    }
    /// Remove the photo from the album with `token`.
    fn remove_from_album(&self, _photo: &Path, _token: &str) -> Result<(), String> {
        Err("albums are not stored in this session".to_string())
    }
    /// Move the photo into `folder`, keeping its file name. The store moves
    /// the file and carries every `fotella.*` section of its folder sidecar
    /// with it, and keeps its index row. A collision at the destination, the
    /// photo's own folder, or a move across volumes is refused with the reason
    /// and zero writes. Returns the photo's new path.
    fn move_photo(&self, _photo: &Path, _folder: &Path) -> Result<PathBuf, String> {
        Err("moving photos is not supported in this session".to_string())
    }
    /// Whether `folder` is marked hidden. `Err` means this store keeps no
    /// folder flags, so the gallery offers no Hide Folder.
    fn folder_hidden(&self, _folder: &Path) -> Result<bool, String> {
        Err("folder flags are not stored in this session".to_string())
    }
    /// Mark `folder` hidden or shown again, durably. Only the flag changes;
    /// no photo's own hidden state is touched.
    fn set_folder_hidden(&self, _folder: &Path, _hidden: bool) -> Result<(), String> {
        Err("folder flags are not stored in this session".to_string())
    }
    /// Whether this store can move photos between folders.
    fn can_move_photos(&self) -> bool {
        false
    }
    /// Move `photos` into `parent/name`, creating that folder when it does not
    /// exist. Each photo goes through the same journaled move as
    /// [`MetadataStore::move_photo`], so its sidecar records and edit stack
    /// travel with it. Every name is checked against the target first: if any
    /// file already holds one, nothing is created or moved. Returns the new
    /// paths of the photos that moved (a prefix of `photos`, in order) and
    /// the refusal that stopped the rest, if any.
    fn move_to_new_folder(
        &self,
        _photos: &[PathBuf],
        _parent: &Path,
        _name: &str,
    ) -> (Vec<PathBuf>, Option<String>) {
        (
            Vec::new(),
            Some("moving photos is not supported in this session".to_string()),
        )
    }
    /// Rename the photo in its folder (WI-22). `base` is the new base name;
    /// the extension stays. The store checks the name with
    /// [`crate::gallery::check_photo_name`], refuses a name another file in
    /// the folder holds in any case, and moves the file, its sidecar records
    /// and its index row through the journaled move. Returns the new path.
    fn rename_photo(&self, _photo: &Path, _base: &str) -> Result<PathBuf, String> {
        Err("renaming photos is not supported in this session".to_string())
    }
    /// Copy the photo into `folder` under the same file name. The copy carries
    /// the photo's metadata and edit sections, not its undo and redo history,
    /// and gets its own index row. A collision at the destination or the
    /// photo's own folder is refused with the reason and zero writes. Returns
    /// the copy's path.
    fn copy_photo(&self, _photo: &Path, _folder: &Path) -> Result<PathBuf, String> {
        Err("copying photos is not supported in this session".to_string())
    }
    /// Every indexed photo that shares its exact content hash with at least
    /// one other indexed photo, grouped by hash. Each group holds two or more
    /// paths. `None` means the store has no index, so the gallery offers no
    /// duplicate filter.
    fn duplicates(&self) -> Result<Option<Vec<Vec<PathBuf>>>, String> {
        Ok(None)
    }
    /// The photos among `photos` whose sidecar classifies as a two-writer
    /// conflict (`Provenance::Conflict`). Read-only: it reports, it never
    /// resolves. The Fotella value stays authoritative.
    fn conflicts(&self, _photos: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        Ok(Vec::new())
    }
}

/// What a Picasa library import writes, or wrote (WI-17). A preview and the
/// apply that follows it report the same counts when nothing changed between
/// them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PicasaImportReport {
    /// The `db3` folder the import reads.
    pub db3: PathBuf,
    /// Photos in the Picasa library that match a library photo by path.
    pub matched: usize,
    /// Photos in the Picasa library that match no library photo.
    pub unmatched: usize,
    /// Stars to fill.
    pub stars: usize,
    /// Captions to fill.
    pub captions: usize,
    /// Keyword lists to fill.
    pub keywords: usize,
    /// Album memberships to add.
    pub memberships: usize,
    /// Titles of the albums the import adds photos to, sorted.
    pub albums: Vec<String>,
    /// Of those albums, how many the import creates.
    pub new_albums: usize,
    /// Fields left alone because Fotella already holds a value.
    pub kept: usize,
    /// Face tags in the library. People is not in 1.0, so none are imported.
    pub face_tags: usize,
}

impl PicasaImportReport {
    /// Every field and membership the import writes.
    pub fn writes(&self) -> usize {
        self.stars + self.captions + self.keywords + self.memberships
    }

    /// The lines the preview and the result show, in order.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("Picasa database: {}", self.db3.display()),
            format!(
                "{} photos matched by path, {} not found in this library",
                self.matched, self.unmatched
            ),
            format!("{} stars", self.stars),
            format!("{} captions", self.captions),
            format!("{} keyword lists", self.keywords),
            format!(
                "{} album memberships in {} albums ({} new)",
                self.memberships,
                self.albums.len(),
                self.new_albums
            ),
        ];
        if !self.albums.is_empty() {
            lines.push(format!("Albums: {}", self.albums.join(", ")));
        }
        lines.push(format!(
            "{} fields kept because Fotella already has a value",
            self.kept
        ));
        lines.push(format!("{} face tags not imported", self.face_tags));
        lines
    }
}

/// No storage: loads defaults, refuses saves with a reason, and has no index.
pub struct NoMetadata;

impl MetadataStore for NoMetadata {
    fn load(&self, _photo: &Path) -> Result<PhotoMeta, String> {
        Ok(PhotoMeta::default())
    }

    fn save(&self, _photo: &Path, _field: MetaField, _meta: &PhotoMeta) -> Result<(), String> {
        Err("metadata is not stored in this session".into())
    }

    fn matching(&self, _filter: MetaFilter) -> Result<Option<Vec<PathBuf>>, String> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_source_name_round_trips() {
        for s in [
            CaptureSource::Exif,
            CaptureSource::Fotella,
            CaptureSource::Mtime,
        ] {
            assert_eq!(CaptureSource::from_name(s.name()), Some(s));
        }
        assert_eq!(CaptureSource::from_name("EXIF"), None);
        assert_eq!(CaptureSource::from_name(""), None);
        assert_eq!(CaptureSource::Mtime.label(), "file modified time (UTC)");
    }

    #[test]
    fn no_metadata_refuses_dates() {
        let p = Path::new("a.jpg");
        assert!(NoMetadata
            .set_capture_date(p, "2019-05-05T10:00:00")
            .is_err());
        assert!(NoMetadata.clear(p, MetaField::CaptureDate).is_err());
    }

    #[test]
    fn no_metadata_has_no_albums_or_search() {
        let p = Path::new("a.jpg");
        assert_eq!(NoMetadata.search(&SearchQuery::default()), Ok(None));
        assert_eq!(NoMetadata.capture_order(), Ok(None));
        assert_eq!(NoMetadata.capture_months(), Ok(None));
        assert_eq!(NoMetadata.albums(), Ok(Vec::new()));
        assert!(NoMetadata.create_album("t", "d").is_err());
        assert!(NoMetadata.describe_album("tok", "t", "d").is_err());
        assert!(NoMetadata.add_to_album(p, "tok").is_err());
        assert!(NoMetadata.remove_from_album(p, "tok").is_err());
    }

    #[test]
    fn no_metadata_refuses_move_and_copy() {
        let p = Path::new("a.jpg");
        let folder = Path::new("other");
        assert!(NoMetadata.move_photo(p, folder).is_err());
        assert!(NoMetadata.copy_photo(p, folder).is_err());
    }
}
