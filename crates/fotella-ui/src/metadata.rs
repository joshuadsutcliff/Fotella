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
}
