//! The durable per-photo metadata the library edits: the star, the caption,
//! the keywords and the hidden state, behind the [`MetadataStore`] seam. The
//! app implements the store over the folder sidecar and the catalog index;
//! [`NoMetadata`] stands in where nothing is stored.

use std::path::{Path, PathBuf};

/// The four durable fields the library edits for one photo. Absent in the sidecar reads as the default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhotoMeta {
    pub star: bool,
    pub caption: String,
    pub keywords: Vec<String>,
    pub hidden: bool,
}

/// Which field a save writes. A save writes only that one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaField {
    Star,
    Caption,
    Keywords,
    Hidden,
}

impl MetaField {
    /// The field's name as the status line writes it.
    pub fn name(self) -> &'static str {
        match self {
            MetaField::Star => "star",
            MetaField::Caption => "caption",
            MetaField::Keywords => "keywords",
            MetaField::Hidden => "hidden state",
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
    /// Persist `meta`'s value for `field` only, durably, and update the index.
    fn save(&self, photo: &Path, field: MetaField, meta: &PhotoMeta) -> Result<(), String>;
    /// The photos `filter` admits, from the library index. `None` means the store has no index, so the gallery filters from what it has loaded.
    fn matching(&self, filter: MetaFilter) -> Result<Option<Vec<PathBuf>>, String>;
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
