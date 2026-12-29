//! Cloud drive discovery and Windows/macOS placeholder hydration protection (`fotella-cloud`).
//!
//! Discovers iCloud Drive, OneDrive, Dropbox, and Google Drive folders and classifies
//! unhydrated cloud-only placeholders without reading full file bytes, preventing
//! folder scans or thumbnail passes from triggering involuntary network hydration storms.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Win32 `FILE_ATTRIBUTE_OFFLINE`.
pub const WIN_FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
/// Win32 `FILE_ATTRIBUTE_REPARSE_POINT`.
pub const WIN_FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_OPEN`.
pub const WIN_FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` (OneDrive Files On-Demand).
pub const WIN_FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
/// Win32 `FILE_ATTRIBUTE_PINNED` (Always keep on this device).
pub const WIN_FILE_ATTRIBUTE_PINNED: u32 = 0x0008_0000;
/// Win32 `FILE_ATTRIBUTE_UNPINNED` (Free up space).
pub const WIN_FILE_ATTRIBUTE_UNPINNED: u32 = 0x0010_0000;

/// macOS `SF_DATALESS` `st_flags` bit marking an evicted FileProvider / iCloud file.
pub const MACOS_SF_DATALESS: u32 = 0x4000_0000;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CloudError {
    #[error("cloud file `{path}` is not hydrated locally; open or export it to download")]
    Unhydrated { path: PathBuf },
    #[error("could not hydrate `{path}`: {reason}")]
    HydrationFailed { path: PathBuf, reason: String },
}

/// Supported desktop cloud drive providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CloudProvider {
    ICloudDrive,
    OneDrive,
    Dropbox,
    GoogleDrive,
}

impl CloudProvider {
    pub fn label(self) -> &'static str {
        match self {
            Self::ICloudDrive => "iCloud Drive",
            Self::OneDrive => "OneDrive",
            Self::Dropbox => "Dropbox",
            Self::GoogleDrive => "Google Drive",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::ICloudDrive => "iCloud",
            Self::OneDrive => "OneDrive",
            Self::Dropbox => "Dropbox",
            Self::GoogleDrive => "GDrive",
        }
    }
}

/// A discovered cloud drive mount or sync root on the local machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudDriveRoot {
    pub provider: CloudProvider,
    pub path: PathBuf,
    pub display_name: String,
}

/// Local hydration state of a file inside a library or cloud drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HydrationStatus {
    /// Ordinary local file outside known cloud placeholder states.
    Local,
    /// Resident in a synced cloud folder and hydrated on disk.
    Hydrated(CloudProvider),
    /// Cloud-only placeholder whose data bytes are not yet present locally.
    Placeholder(CloudProvider),
}

impl HydrationStatus {
    /// True when reading file bytes would trigger a cloud download.
    pub fn is_unhydrated(self) -> bool {
        matches!(self, Self::Placeholder(_))
    }

    /// Short badge text for the thumbnail grid when the file is an unhydrated cloud placeholder.
    pub fn grid_badge(self) -> Option<&'static str> {
        match self {
            Self::Placeholder(p) => Some(p.badge()),
            Self::Local | Self::Hydrated(_) => None,
        }
    }
}

/// Discover configured cloud drive roots under a user home directory and optional
/// environment overrides (`OneDrive`, `OneDriveConsumer`, `OneDriveCommercial`).
pub fn discover_cloud_drives_in(home: &Path, env_vars: &[(&str, &Path)]) -> Vec<CloudDriveRoot> {
    let mut roots: Vec<CloudDriveRoot> = Vec::new();
    let mut add = |provider: CloudProvider, path: PathBuf, display_name: String| {
        if path.is_dir() && !roots.iter().any(|r| r.path == path) {
            roots.push(CloudDriveRoot {
                provider,
                path,
                display_name,
            });
        }
    };

    for (key, val) in env_vars {
        if matches!(*key, "OneDrive" | "OneDriveConsumer" | "OneDriveCommercial") {
            add(
                CloudProvider::OneDrive,
                val.to_path_buf(),
                "OneDrive".into(),
            );
        }
    }

    // macOS iCloud Drive & CloudStorage locations
    let icloud_mac = home.join("Library/Mobile Documents/com~apple~CloudDocs");
    add(
        CloudProvider::ICloudDrive,
        icloud_mac,
        "iCloud Drive".into(),
    );
    add(
        CloudProvider::ICloudDrive,
        home.join("iCloudDrive"),
        "iCloud Drive".into(),
    );
    add(
        CloudProvider::ICloudDrive,
        home.join("iCloud Photos"),
        "iCloud Photos".into(),
    );

    let cloud_storage = home.join("Library/CloudStorage");
    if let Ok(entries) = fs::read_dir(&cloud_storage) {
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            let Some(name) = dir.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                continue;
            };
            if name.starts_with("OneDrive") {
                add(CloudProvider::OneDrive, dir, name);
            } else if name.starts_with("GoogleDrive") {
                add(CloudProvider::GoogleDrive, dir, name);
            } else if name.starts_with("Dropbox") {
                add(CloudProvider::Dropbox, dir, name);
            } else if name.starts_with("iCloud") {
                add(CloudProvider::ICloudDrive, dir, name);
            }
        }
    }

    // Standard cross-platform home-directory cloud folders
    add(
        CloudProvider::OneDrive,
        home.join("OneDrive"),
        "OneDrive".into(),
    );
    add(
        CloudProvider::Dropbox,
        home.join("Dropbox"),
        "Dropbox".into(),
    );
    add(
        CloudProvider::GoogleDrive,
        home.join("Google Drive"),
        "Google Drive".into(),
    );
    add(
        CloudProvider::GoogleDrive,
        home.join("My Drive"),
        "Google Drive".into(),
    );
    roots
}

/// Discover cloud drives on the current host using standard environment variables.
pub fn discover_host_cloud_drives() -> Vec<CloudDriveRoot> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let Some(home) = home else {
        return Vec::new();
    };
    let mut envs = Vec::new();
    for key in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(val) = std::env::var_os(key) {
            envs.push((key, PathBuf::from(val)));
        }
    }
    let refs: Vec<(&str, &Path)> = envs.iter().map(|(k, p)| (*k, p.as_path())).collect();
    discover_cloud_drives_in(&home, &refs)
}

/// If `path` is a macOS iCloud placeholder (`.<filename>.icloud`), return the logical
/// photo path (`<parent>/<filename>`) that it stands in for.
pub fn unwrap_icloud_placeholder_name(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let inner = name.strip_prefix('.')?.strip_suffix(".icloud")?;
    if inner.is_empty() {
        return None;
    }
    Some(path.with_file_name(inner))
}

/// Return the companion `.icloud` placeholder path for a logical file path.
pub fn icloud_placeholder_for(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if name.starts_with('.') && name.ends_with(".icloud") {
        return Some(path.to_path_buf());
    }
    Some(path.with_file_name(format!(".{name}.icloud")))
}

/// Classify Windows `dwFileAttributes` flags for OneDrive / Cloud Files API placeholders
/// without opening the file.
pub fn is_windows_attribute_unhydrated(file_attributes: u32) -> bool {
    let recall_mask = WIN_FILE_ATTRIBUTE_OFFLINE
        | WIN_FILE_ATTRIBUTE_RECALL_ON_OPEN
        | WIN_FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    if (file_attributes & recall_mask) != 0 {
        return true;
    }
    (file_attributes & WIN_FILE_ATTRIBUTE_UNPINNED) != 0
        && (file_attributes & WIN_FILE_ATTRIBUTE_PINNED) == 0
        && (file_attributes & WIN_FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

/// Classify macOS `st_flags` for dataless FileProvider / iCloud placeholders.
pub fn is_macos_flags_dataless(st_flags: u32) -> bool {
    (st_flags & MACOS_SF_DATALESS) != 0
}

/// Identify which discovered cloud root (if any) contains `path`.
pub fn provider_for_path(path: &Path, roots: &[CloudDriveRoot]) -> Option<CloudProvider> {
    roots
        .iter()
        .find(|r| path.starts_with(&r.path))
        .map(|r| r.provider)
}

/// Inspect `path`'s hydration status using only directory/metadata attributes (never reading
/// file data bytes).
pub fn classify_path_hydration(path: &Path, roots: &[CloudDriveRoot]) -> HydrationStatus {
    let provider = provider_for_path(path, roots);
    if unwrap_icloud_placeholder_name(path).is_some() {
        return HydrationStatus::Placeholder(provider.unwrap_or(CloudProvider::ICloudDrive));
    }
    if let Some(placeholder) = icloud_placeholder_for(path) {
        if placeholder != path && fs::symlink_metadata(&placeholder).is_ok() {
            return HydrationStatus::Placeholder(provider.unwrap_or(CloudProvider::ICloudDrive));
        }
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if is_windows_attribute_unhydrated(meta.file_attributes()) {
                return HydrationStatus::Placeholder(provider.unwrap_or(CloudProvider::OneDrive));
            }
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::macos::fs::MetadataExt;
            if is_macos_flags_dataless(meta.st_flags()) {
                return HydrationStatus::Placeholder(
                    provider.unwrap_or(CloudProvider::ICloudDrive),
                );
            }
        }
        let _ = meta;
    }
    match provider {
        Some(p) => HydrationStatus::Hydrated(p),
        None => HydrationStatus::Local,
    }
}

/// Explicitly hydrate a cloud file on user demand (Open in Lightbox/Viewer or Export).
/// Passive scans and background thumbnail workers must never call this function.
pub fn hydrate_on_demand(path: &Path) -> Result<PathBuf, CloudError> {
    let target = unwrap_icloud_placeholder_name(path).unwrap_or_else(|| path.to_path_buf());
    #[cfg(target_os = "macos")]
    {
        if !target.is_file() {
            let _ = std::process::Command::new("/usr/bin/brctl")
                .arg("download")
                .arg(&target)
                .status();
        }
    }
    let mut file = fs::File::open(&target).map_err(|e| CloudError::HydrationFailed {
        path: target.clone(),
        reason: e.to_string(),
    })?;
    let mut probe = [0u8; 1];
    use std::io::Read as _;
    let _ = file
        .read(&mut probe)
        .map_err(|e| CloudError::HydrationFailed {
            path: target.clone(),
            reason: e.to_string(),
        })?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fotella-cloud-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unwraps_macos_icloud_placeholder_filenames() {
        let p = Path::new("/Users/josh/Pictures/.IMG_1234.HEIC.icloud");
        assert_eq!(
            unwrap_icloud_placeholder_name(p),
            Some(PathBuf::from("/Users/josh/Pictures/IMG_1234.HEIC"))
        );
        assert_eq!(
            unwrap_icloud_placeholder_name(Path::new("/Users/josh/Pictures/IMG_1234.HEIC")),
            None
        );
        assert_eq!(
            unwrap_icloud_placeholder_name(Path::new("/Users/josh/Pictures/.icloud")),
            None
        );
    }

    #[test]
    fn constructs_companion_icloud_placeholder_path() {
        let p = Path::new("/photos/trip/sunset.jpg");
        assert_eq!(
            icloud_placeholder_for(p),
            Some(PathBuf::from("/photos/trip/.sunset.jpg.icloud"))
        );
    }

    #[test]
    fn classifies_windows_recall_and_offline_attributes() {
        assert!(!is_windows_attribute_unhydrated(0x0000_0020)); // FILE_ATTRIBUTE_ARCHIVE
        assert!(is_windows_attribute_unhydrated(
            WIN_FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        ));
        assert!(is_windows_attribute_unhydrated(WIN_FILE_ATTRIBUTE_OFFLINE));
        assert!(is_windows_attribute_unhydrated(
            WIN_FILE_ATTRIBUTE_RECALL_ON_OPEN
        ));
    }

    #[test]
    fn classifies_windows_unpinned_reparse_points() {
        let unpinned_reparse = WIN_FILE_ATTRIBUTE_UNPINNED | WIN_FILE_ATTRIBUTE_REPARSE_POINT;
        assert!(is_windows_attribute_unhydrated(unpinned_reparse));
        let pinned_reparse = WIN_FILE_ATTRIBUTE_PINNED
            | WIN_FILE_ATTRIBUTE_UNPINNED
            | WIN_FILE_ATTRIBUTE_REPARSE_POINT;
        assert!(!is_windows_attribute_unhydrated(pinned_reparse));
    }

    #[test]
    fn classifies_macos_dataless_flag() {
        assert!(!is_macos_flags_dataless(0));
        assert!(is_macos_flags_dataless(MACOS_SF_DATALESS));
    }

    #[test]
    fn discovers_all_four_cloud_providers_under_home() {
        let home = tempdir("discover");
        let icloud = home.join("Library/Mobile Documents/com~apple~CloudDocs");
        let onedrive = home.join("Library/CloudStorage/OneDrive-Personal");
        let gdrive = home.join("Library/CloudStorage/GoogleDrive-user@example.com");
        let dropbox = home.join("Dropbox");
        for d in [&icloud, &onedrive, &gdrive, &dropbox] {
            fs::create_dir_all(d).unwrap();
        }
        let found = discover_cloud_drives_in(&home, &[]);
        let providers: Vec<CloudProvider> = found.iter().map(|r| r.provider).collect();
        assert!(providers.contains(&CloudProvider::ICloudDrive));
        assert!(providers.contains(&CloudProvider::OneDrive));
        assert!(providers.contains(&CloudProvider::GoogleDrive));
        assert!(providers.contains(&CloudProvider::Dropbox));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn discovers_onedrive_from_environment_variable() {
        let home = tempdir("env-onedrive");
        let custom_od = home.join("CustomOneDrive");
        fs::create_dir_all(&custom_od).unwrap();
        let found = discover_cloud_drives_in(&home, &[("OneDrive", &custom_od)]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].provider, CloudProvider::OneDrive);
        assert_eq!(found[0].path, custom_od);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn detects_companion_icloud_placeholder_on_disk_without_reading_file() {
        let dir = tempdir("companion");
        let icloud_root = dir.join("iCloudDrive");
        fs::create_dir_all(&icloud_root).unwrap();
        let placeholder = icloud_root.join(".IMG_0001.JPG.icloud");
        fs::write(&placeholder, b"bplist00...").unwrap();
        let logical = icloud_root.join("IMG_0001.JPG");
        let roots = vec![CloudDriveRoot {
            provider: CloudProvider::ICloudDrive,
            path: icloud_root.clone(),
            display_name: "iCloud Drive".into(),
        }];
        assert_eq!(
            classify_path_hydration(&placeholder, &roots),
            HydrationStatus::Placeholder(CloudProvider::ICloudDrive)
        );
        assert_eq!(
            classify_path_hydration(&logical, &roots),
            HydrationStatus::Placeholder(CloudProvider::ICloudDrive)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_hydrated_and_local_files_distinctly() {
        let dir = tempdir("hydrated");
        let dropbox = dir.join("Dropbox");
        fs::create_dir_all(&dropbox).unwrap();
        let synced = dropbox.join("a.jpg");
        fs::write(&synced, b"jpeg").unwrap();
        let local = dir.join("local.jpg");
        fs::write(&local, b"jpeg").unwrap();
        let roots = vec![CloudDriveRoot {
            provider: CloudProvider::Dropbox,
            path: dropbox,
            display_name: "Dropbox".into(),
        }];
        assert_eq!(
            classify_path_hydration(&synced, &roots),
            HydrationStatus::Hydrated(CloudProvider::Dropbox)
        );
        assert_eq!(
            classify_path_hydration(&local, &roots),
            HydrationStatus::Local
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hydration_status_badges_only_placeholders() {
        assert_eq!(HydrationStatus::Local.grid_badge(), None);
        assert_eq!(
            HydrationStatus::Hydrated(CloudProvider::OneDrive).grid_badge(),
            None
        );
        assert_eq!(
            HydrationStatus::Placeholder(CloudProvider::OneDrive).grid_badge(),
            Some("OneDrive")
        );
        assert_eq!(
            HydrationStatus::Placeholder(CloudProvider::ICloudDrive).grid_badge(),
            Some("iCloud")
        );
    }

    #[test]
    fn provider_labels_and_hydration_flags_are_consistent() {
        assert_eq!(CloudProvider::ICloudDrive.label(), "iCloud Drive");
        assert_eq!(CloudProvider::OneDrive.label(), "OneDrive");
        assert_eq!(CloudProvider::Dropbox.label(), "Dropbox");
        assert_eq!(CloudProvider::GoogleDrive.label(), "Google Drive");
        assert!(HydrationStatus::Placeholder(CloudProvider::Dropbox).is_unhydrated());
        assert!(!HydrationStatus::Hydrated(CloudProvider::Dropbox).is_unhydrated());
    }

    #[test]
    fn hydrate_on_demand_reads_resident_file_and_errors_on_missing() {
        let dir = tempdir("on-demand");
        let photo = dir.join("photo.jpg");
        fs::write(&photo, b"1234").unwrap();
        assert_eq!(hydrate_on_demand(&photo).unwrap(), photo);
        assert!(hydrate_on_demand(&dir.join("absent.jpg")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
