//! Picasa's Tools > Options > File Types tab and its "Detect duplicates while
//! importing" option.
//!
//! Picasa stores the ten File Types checkboxes as `SupportBMP`, `SupportGIF`,
//! `SupportPNG`, `SupportTGA`, `SupportTIF`, `SupportWEBP`, `SupportPSD`,
//! `SupportRAW`, `SupportMovies` and `SupportQuicktime`, and the duplicate
//! option as `autoexclude` (dossier `06-feature-sweep-behaviour.md`, section
//! on options). JPEG has no checkbox: it is always on.
//!
//! Picasa's own defaults leave PNG, GIF and TGA off. Fotella defaults every
//! type on, because a library scanned before this setting existed already holds
//! those files and turning them off would silently unindex them.
//!
//! The saved values live in the settings file. The running values live in a
//! process-wide cell ([`active_file_types`], [`detect_duplicates_active`]) so
//! the scanner, the folder watcher and the import engine, which run on their
//! own threads and open their own library handles, all read the one answer.

use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

/// One File Types checkbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    Bmp,
    Gif,
    Png,
    Tga,
    /// `tif` and `tiff`.
    Tif,
    Webp,
    /// `psd` and `psb`.
    Psd,
    /// Every camera RAW container.
    Raw,
    /// Video containers except QuickTime (`mov`).
    Movies,
    /// `mov`.
    Quicktime,
}

impl FileKind {
    /// Every checkbox, in the order Picasa lists them.
    pub const ALL: [FileKind; 10] = [
        FileKind::Bmp,
        FileKind::Gif,
        FileKind::Png,
        FileKind::Tga,
        FileKind::Tif,
        FileKind::Webp,
        FileKind::Psd,
        FileKind::Raw,
        FileKind::Movies,
        FileKind::Quicktime,
    ];

    /// The checkbox label.
    pub const fn label(self) -> &'static str {
        match self {
            FileKind::Bmp => "BMP",
            FileKind::Gif => "GIF",
            FileKind::Png => "PNG",
            FileKind::Tga => "TGA",
            FileKind::Tif => "TIF and TIFF",
            FileKind::Webp => "WEBP",
            FileKind::Psd => "PSD",
            FileKind::Raw => "RAW formats",
            FileKind::Movies => "Movies (AVI, MPG, MP4, WMV and others)",
            FileKind::Quicktime => "QuickTime Movies (MOV)",
        }
    }

    /// The Picasa registry value this checkbox is stored under.
    pub const fn registry_name(self) -> &'static str {
        match self {
            FileKind::Bmp => "SupportBMP",
            FileKind::Gif => "SupportGIF",
            FileKind::Png => "SupportPNG",
            FileKind::Tga => "SupportTGA",
            FileKind::Tif => "SupportTIF",
            FileKind::Webp => "SupportWEBP",
            FileKind::Psd => "SupportPSD",
            FileKind::Raw => "SupportRAW",
            FileKind::Movies => "SupportMovies",
            FileKind::Quicktime => "SupportQuicktime",
        }
    }

    const fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// Which optional file types the library admits. Every field defaults to on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FileTypes {
    pub bmp: bool,
    pub gif: bool,
    pub png: bool,
    pub tga: bool,
    pub tif: bool,
    pub webp: bool,
    pub psd: bool,
    pub raw: bool,
    pub movies: bool,
    pub quicktime: bool,
}

impl Default for FileTypes {
    fn default() -> Self {
        FileTypes {
            bmp: true,
            gif: true,
            png: true,
            tga: true,
            tif: true,
            webp: true,
            psd: true,
            raw: true,
            movies: true,
            quicktime: true,
        }
    }
}

impl FileTypes {
    /// Whether `kind` is on.
    pub const fn get(&self, kind: FileKind) -> bool {
        match kind {
            FileKind::Bmp => self.bmp,
            FileKind::Gif => self.gif,
            FileKind::Png => self.png,
            FileKind::Tga => self.tga,
            FileKind::Tif => self.tif,
            FileKind::Webp => self.webp,
            FileKind::Psd => self.psd,
            FileKind::Raw => self.raw,
            FileKind::Movies => self.movies,
            FileKind::Quicktime => self.quicktime,
        }
    }

    /// Set `kind` to `on`.
    pub fn set(&mut self, kind: FileKind, on: bool) {
        match kind {
            FileKind::Bmp => self.bmp = on,
            FileKind::Gif => self.gif = on,
            FileKind::Png => self.png = on,
            FileKind::Tga => self.tga = on,
            FileKind::Tif => self.tif = on,
            FileKind::Webp => self.webp = on,
            FileKind::Psd => self.psd = on,
            FileKind::Raw => self.raw = on,
            FileKind::Movies => self.movies = on,
            FileKind::Quicktime => self.quicktime = on,
        }
    }

    fn to_bits(self) -> u16 {
        FileKind::ALL
            .iter()
            .filter(|k| self.get(**k))
            .fold(0, |bits, k| bits | k.bit())
    }

    fn from_bits(bits: u16) -> Self {
        let mut types = FileTypes::default();
        for kind in FileKind::ALL {
            types.set(kind, bits & kind.bit() != 0);
        }
        types
    }
}

/// The import options Picasa keeps beside the File Types tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ImportPrefs {
    /// Picasa's "Detect duplicates while importing" (`autoexclude`). On: a
    /// source whose bytes match a library photo is not copied. Off: it is
    /// copied under a free name. On by default, as the import behaved before
    /// the choice existed.
    pub detect_duplicates: bool,
}

impl Default for ImportPrefs {
    fn default() -> Self {
        ImportPrefs {
            detect_duplicates: true,
        }
    }
}

static ACTIVE_TYPES: AtomicU16 = AtomicU16::new((1 << 10) - 1);
static ACTIVE_DETECT_DUPLICATES: AtomicBool = AtomicBool::new(true);

/// The file types the running process admits.
pub fn active_file_types() -> FileTypes {
    FileTypes::from_bits(ACTIVE_TYPES.load(Ordering::Relaxed))
}

/// Make `types` the running process's answer. A scan or a watcher event that
/// starts afterwards sees it.
pub fn set_active_file_types(types: FileTypes) {
    ACTIVE_TYPES.store(types.to_bits(), Ordering::Relaxed);
}

/// Whether the running process drops duplicate sources at import.
pub fn detect_duplicates_active() -> bool {
    ACTIVE_DETECT_DUPLICATES.load(Ordering::Relaxed)
}

/// Make `on` the running process's answer for new import engines.
pub fn set_detect_duplicates_active(on: bool) {
    ACTIVE_DETECT_DUPLICATES.store(on, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_is_on_by_default_and_each_flag_is_independent() {
        let all = FileTypes::default();
        assert!(FileKind::ALL.iter().all(|k| all.get(*k)));
        for kind in FileKind::ALL {
            let mut t = FileTypes::default();
            t.set(kind, false);
            for other in FileKind::ALL {
                assert_eq!(t.get(other), other != kind, "{kind:?} vs {other:?}");
            }
            assert_eq!(FileTypes::from_bits(t.to_bits()), t);
        }
    }

    #[test]
    fn an_old_or_partial_file_reads_unnamed_types_as_on() {
        let t: FileTypes = serde_json::from_str(r#"{"png":false}"#).unwrap();
        assert!(!t.png);
        assert!(t.gif && t.bmp && t.raw && t.quicktime);
        let p: ImportPrefs = serde_json::from_str("{}").unwrap();
        assert!(p.detect_duplicates);
    }

    #[test]
    fn registry_names_are_picasas_and_distinct() {
        let names: std::collections::BTreeSet<_> =
            FileKind::ALL.iter().map(|k| k.registry_name()).collect();
        assert_eq!(names.len(), 10);
        assert!(names.contains("SupportQuicktime") && names.contains("SupportTIF"));
    }
}
