//! Persisted performance settings and honest compute-backend selection.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The compute backend requested by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeBackend {
    /// Use the best backend that has implemented operations.
    Auto,
    /// Run image decode and thumbnail scaling on the CPU.
    Cpu,
    /// Prefer GPU implementations, falling back to CPU when unavailable.
    Gpu,
}

/// Settings that control thumbnail memory and decode concurrency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerformanceSettings {
    pub backend: ComputeBackend,
    pub memory_budget_mb: u64,
    pub worker_threads: usize,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            backend: ComputeBackend::Auto,
            memory_budget_mb: default_memory_budget_mb(),
            worker_threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
        }
    }
}

impl PerformanceSettings {
    /// The single resident-pixel ceiling in bytes.
    pub fn memory_budget_bytes(&self) -> Result<u64, crate::MemoryError> {
        self.memory_budget_mb.checked_mul(crate::MIB).ok_or(
            crate::MemoryError::ArithmeticOverflow {
                context: "memory_budget_mb to bytes",
            },
        )
    }

    /// The thumbnail cache's declared share of the one resident-pixel budget.
    pub fn thumbnail_budget_bytes(&self) -> Result<u64, crate::MemoryError> {
        Ok(self.memory_budget_bytes()? / crate::THUMBNAIL_SHARE_DIVISOR)
    }

    /// Construct the shared governor described by this settings record.
    pub fn memory_governor(&self) -> Result<crate::MemoryGovernor, crate::MemoryError> {
        crate::MemoryGovernor::new(self.memory_budget_bytes()?)
    }

    /// Save pretty JSON, creating the parent directory when one is present.
    /// The temporary-file rename prevents a short write from replacing a good
    /// settings file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        self.validate().map_err(std::io::Error::other)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)
    }

    /// Resolve the requested backend to an implementation available today.
    pub fn backend_selection(&self) -> BackendSelection {
        resolve_backend(self.backend)
    }

    fn validate(&self) -> Result<(), String> {
        if self.memory_budget_mb == 0 {
            return Err("memory_budget_mb must be greater than zero".into());
        }
        if self.memory_budget_bytes().is_err() {
            return Err("memory_budget_mb is too large to convert to bytes".into());
        }
        if self.worker_threads == 0 {
            return Err("worker_threads must be greater than zero".into());
        }
        Ok(())
    }
}

/// The UI layout and chrome style. Classic Picasa stays the default for fresh
/// installs and existing users without the field; Darkroom Gallery is the
/// opt-in modernized workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiStyle {
    /// Cleaned-up Google Picasa layout and visual identity (default).
    #[default]
    ClassicPicasa,
    /// Opt-in Darkroom Gallery modernized workspace.
    DarkroomGallery,
}

/// The palette the user chose. The default is Classic Light, so an upgrade
/// does not change the app's look; the other palettes are opt-in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    /// Follow the system appearance: Dark when it is dark, else Classic Light.
    Auto,
    #[default]
    ClassicLight,
    Dark,
    /// Pro 18 percent grey.
    Pro,
    /// OLED Black.
    Oled,
}

/// Whether to reduce motion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionChoice {
    /// Follow the system's accessibility setting.
    #[default]
    Auto,
    /// Always reduce motion.
    On,
    /// Never reduce motion.
    Off,
}

/// Presentation preferences: the toolbar settings menu's toggles and the
/// settings panel's theme and motion choices.
///
/// These used to live in their own `key=value` file in the ui crate. They are
/// here, beside the performance settings, because the toolbar settings menu is
/// one place and a user expects one file behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PresentationSettings {
    /// Show a text label beside every icon button.
    pub button_labels: bool,
    /// Show a file-name caption under every grid thumbnail.
    pub filename_captions: bool,
    /// View > Thumbnail Caption. `None` in a file written before the five
    /// modes existed; it then reads from `filename_captions`.
    pub caption_mode: Option<CaptionMode>,
    /// An unrecognised value reads as the default and keeps the rest of the file.
    #[serde(deserialize_with = "lenient")]
    pub ui_style: UiStyle,
    /// An unrecognised value reads as the default and keeps the rest of the file.
    #[serde(deserialize_with = "lenient")]
    pub theme: ThemeChoice,
    /// An unrecognised value reads as the default and keeps the rest of the file.
    #[serde(deserialize_with = "lenient")]
    pub reduced_motion: MotionChoice,
    /// View > Use Color Management. On by default. It has an effect only on
    /// a surface a retained compositor observation proves.
    pub color_management: bool,
}

impl Default for PresentationSettings {
    fn default() -> Self {
        Self {
            button_labels: false,
            filename_captions: false,
            caption_mode: None,
            ui_style: UiStyle::default(),
            theme: ThemeChoice::default(),
            reduced_motion: MotionChoice::default(),
            color_management: true,
        }
    }
}

/// The window's last windowed frame: top left and size in logical points.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WindowFrame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Which screen the window showed when it closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionView {
    #[default]
    Library,
    /// The Edit screen, on [`SessionSettings::photo`].
    Edit,
}

/// What the gallery restores on the next launch: the window, full screen,
/// the folder selected in the left panel, and the view. Every field is
/// optional; one the gallery cannot honour falls back to its default.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SessionSettings {
    pub window: Option<WindowFrame>,
    pub fullscreen: bool,
    /// The selected folder's path.
    pub folder: Option<PathBuf>,
    pub view: SessionView,
    /// The photo the Edit screen showed.
    pub photo: Option<PathBuf>,
    /// The library's thumbnail cell size, logical points.
    pub thumbnail_size: Option<f32>,
    /// Guided Import's destination folder, remembered from the last import
    /// (WI-16). `None` means the first library root.
    pub import_destination: Option<PathBuf>,
    /// Guided Import's dated folder pattern, remembered from the last import
    /// (WI-16). `None` means the default `{YYYY}/{YYYY-MM-DD}`.
    pub import_pattern: Option<String>,
    /// The library rail shows folders as a tree, not the flat list (WI-23).
    pub folder_view_tree: bool,
    /// The tree's expanded folders, by path (WI-23). A folder missing on
    /// load is dropped.
    pub expanded_folders: Vec<PathBuf>,
    /// The Export dialog's remembered choices.
    pub export: ExportPrefs,
    /// The library rail's folder sort, reverse flag and simplified tree.
    pub folder_view: FolderViewPrefs,
    /// The E-mail command's remembered choices.
    pub email: EmailPrefs,
    /// The slideshow's remembered choices.
    pub slideshow: SlideshowPrefs,
    /// Tools > Options > File Types: which optional types the library admits.
    pub file_types: crate::file_types::FileTypes,
    /// Tools > Options > General > Detect duplicates while importing.
    pub import: crate::file_types::ImportPrefs,
}

/// What the grid writes under each thumbnail (Picasa View > Thumbnail
/// Caption, registry `captionmode`: 0 None, 1 Filename, 2 Caption,
/// 3 Resolution, 4 Tags). None is the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptionMode {
    #[default]
    None,
    Filename,
    Caption,
    Resolution,
    Tags,
}

impl CaptionMode {
    /// The five modes in Picasa's menu order.
    pub const ALL: [CaptionMode; 5] = [
        CaptionMode::None,
        CaptionMode::Filename,
        CaptionMode::Caption,
        CaptionMode::Resolution,
        CaptionMode::Tags,
    ];

    /// Picasa's `captionmode` registry value.
    pub fn picasa_value(self) -> u8 {
        self as u8
    }
}

/// How the library rail orders its folders (Picasa Folder > Sort by).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderSort {
    /// The order the library lists the folders in (the default).
    #[default]
    Library,
    /// Earliest photo date in the folder, newest first.
    CreationDate,
    /// Latest modification time of the folder or its photos, newest first.
    RecentChanges,
    /// Total bytes of the folder's photos, largest first.
    Size,
    /// Folder name, A to Z, ignoring case.
    Name,
}

/// What the library rail remembers about its folder view: the sort, the
/// Reverse Sort toggle and the Simplified Tree View toggle (Picasa
/// `SimplifiedHierarchy`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FolderViewPrefs {
    pub sort: FolderSort,
    pub reverse: bool,
    pub simplified: bool,
}

/// How the Export dialog picks the JPEG quality.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportQualityType {
    /// Fotella's fixed automatic quality (90). Picasa's own Automatic value
    /// is unknown.
    #[default]
    Automatic,
    /// The numeric value in [`ExportPrefs::quality`].
    Custom,
}

/// What File > Export Picture to Folder remembers between runs, the three
/// values Picasa keeps in its registry plus the number behind a custom
/// quality. The folder name, numbering and watermark are asked every time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ExportPrefs {
    /// The export location (Picasa `DefaultExportPath`). `None` means the
    /// default, a `Fotella Exports` folder in the user's pictures folder.
    pub location: Option<PathBuf>,
    /// The long edge to resize to in pixels (Picasa `FileExportSize`), or 0
    /// for "Use original size".
    pub size: u32,
    /// Automatic or a numeric quality (Picasa `FileExportQualityType`).
    pub quality_type: ExportQualityType,
    /// The numeric quality, `1..=100`, used when `quality_type` is Custom.
    pub quality: u8,
}

impl Default for ExportPrefs {
    fn default() -> Self {
        ExportPrefs {
            location: None,
            size: 0,
            quality_type: ExportQualityType::Automatic,
            quality: 90,
        }
    }
}

/// What File > E-mail remembers between runs: the long edge the photos are
/// shrunk to (Picasa `EmailExportSize`, default 480) and whether the Select
/// Email dialog is skipped (Picasa `DoNotPromptForEmailPref`). Fotella offers
/// the native mail client only, so there is no dialog to skip yet; the choice
/// is kept so the setting is in place when one is added.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EmailPrefs {
    /// The long edge in pixels, or 0 for "Original" (no resize).
    pub size: u32,
    /// "Do not ask again" (Picasa `DoNotPromptForEmailPref`).
    pub do_not_prompt: bool,
}

impl EmailPrefs {
    /// The size presets the settings panel offers; 0 is Original.
    pub const SIZES: [u32; 6] = [320, 480, 640, 800, 1024, 0];

    /// The resize for the export, `None` when the photos keep their size.
    pub fn long_edge(&self) -> Option<u32> {
        (self.size != 0).then_some(self.size)
    }
}

impl Default for EmailPrefs {
    fn default() -> Self {
        EmailPrefs {
            size: 480,
            do_not_prompt: false,
        }
    }
}

/// The slideshow's remembered choices. Picasa keeps them in the registry as
/// `LoopSlideshow`; its `PlayMP3Tracks` and `MP3SlideshowPath` (music) are
/// not built, because Fotella has no audio playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SlideshowPrefs {
    /// Wrap from the last photo to the first. On by default, which is how the
    /// show behaved before the choice existed. Off: the show ends after the
    /// last photo, and a step key stops there.
    #[serde(rename = "loop")]
    pub loop_show: bool,
}

impl Default for SlideshowPrefs {
    fn default() -> Self {
        SlideshowPrefs { loop_show: true }
    }
}

/// Current schema version written to `settings.json`.
pub const SETTINGS_SCHEMA_VERSION: u32 = 2;

fn default_schema_version() -> u32 {
    SETTINGS_SCHEMA_VERSION
}

/// The one settings file: performance, presentation and the last session.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Versioned settings schema; older files without this field migrate safely
    /// via additive serde defaults.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub performance: PerformanceSettings,
    pub presentation: PresentationSettings,
    /// A hand-edited or damaged session section reads as the defaults and
    /// leaves the rest of the file in force.
    #[serde(deserialize_with = "lenient")]
    pub session: SessionSettings,
    /// A damaged screenshot section reads as the defaults and leaves the rest
    /// of the file in force.
    #[serde(default, deserialize_with = "lenient")]
    pub screenshot: crate::screenshot::ScreenshotSettings,
    /// 0 (or missing) means the first-run setup has not been completed. Done
    /// and "Use Recommended Settings" store [`CURRENT_SETUP_VERSION`].
    #[serde(default, deserialize_with = "lenient")]
    pub setup_version: u32,
    /// Folders the user ticked in setup. They are scanned and watched at launch.
    #[serde(default, deserialize_with = "lenient")]
    pub watched_folders: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            performance: PerformanceSettings::default(),
            presentation: PresentationSettings::default(),
            session: SessionSettings::default(),
            screenshot: crate::screenshot::ScreenshotSettings::default(),
            setup_version: 0,
            watched_folders: Vec::new(),
        }
    }
}

/// The setup version this build writes when setup is finished. Raise it to
/// show the setup window again, for a later release that adds a page.
pub const CURRENT_SETUP_VERSION: u32 = 1;

/// What the first-run setup window collects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupAnswers {
    pub theme: ThemeChoice,
    pub screenshot_folder: PathBuf,
    pub hotkey_enabled: bool,
    pub hotkey: String,
    pub watched_folders: Vec<PathBuf>,
}

/// The answers "Use Recommended Settings" gives for a user whose home folder
/// is `home`: System theme, the default screenshot folder, the hotkey on with
/// its default key, and `home`/Pictures watched.
pub fn recommended_setup_answers(home: &Path) -> SetupAnswers {
    SetupAnswers {
        theme: ThemeChoice::Auto,
        screenshot_folder: crate::screenshot::default_folder(home),
        hotkey_enabled: true,
        hotkey: crate::screenshot::DEFAULT_HOTKEY.to_string(),
        watched_folders: vec![home.join("Pictures")],
    }
}

/// `T` from the value, or `T`'s default when the value does not fit.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

impl Settings {
    /// True while the first-run setup has not been completed.
    pub fn needs_first_run_setup(&self) -> bool {
        self.setup_version < CURRENT_SETUP_VERSION
    }

    /// Store every setup answer and mark setup done. Pure: the caller saves
    /// the settings afterwards and applies `watched_folders` to the roots.
    pub fn commit_setup(&mut self, answers: &SetupAnswers) {
        self.presentation.theme = answers.theme;
        self.screenshot.folder = Some(answers.screenshot_folder.clone());
        self.screenshot.hotkey_enabled = answers.hotkey_enabled;
        self.screenshot.hotkey = answers.hotkey.clone();
        self.watched_folders = answers.watched_folders.clone();
        self.setup_version = CURRENT_SETUP_VERSION;
    }

    /// Load the file, falling back to defaults for a missing or malformed one.
    pub fn load(path: &Path) -> Self {
        Self::try_load(path).unwrap_or_default()
    }

    /// Load and validate, keeping the reason on failure.
    ///
    /// A machine set up before the settings were unified has `performance.json`
    /// rather than `settings.json`; that file still parses, with presentation
    /// taking its defaults, so nothing is lost by the rename.
    pub fn try_load(path: &Path) -> Result<Self, SettingsLoadError> {
        let path = if path.exists() {
            path.to_path_buf()
        } else {
            let legacy = path.with_file_name("performance.json");
            if legacy.exists() {
                legacy
            } else {
                path.to_path_buf()
            }
        };
        let bytes = std::fs::read(&path).map_err(SettingsLoadError::Io)?;
        // A file from before the unification holds the performance fields
        // flat at the top. Read as `Settings` they would be unknown keys and
        // silently default, so the flat shape is tried first; it denies
        // unknown fields, so a unified file never matches it.
        let settings = match serde_json::from_slice::<PerformanceSettings>(&bytes) {
            Ok(performance) => Settings {
                performance,
                ..Settings::default()
            },
            Err(_) => {
                serde_json::from_slice::<Self>(&bytes).map_err(SettingsLoadError::InvalidJson)?
            }
        };
        settings
            .performance
            .validate()
            .map_err(SettingsLoadError::InvalidValue)?;
        Ok(settings)
    }

    /// Whether the file at `path` already carries presentation preferences.
    /// A missing file, a legacy `performance.json` or one written before the
    /// unification does not, so an older preference file may still be read.
    pub fn has_presentation(path: &Path) -> bool {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .is_some_and(|v| v.get("presentation").is_some())
    }

    /// Write `performance` into the settings file at `path`, keeping the
    /// presentation preferences already in it.
    pub fn save_performance(path: &Path, performance: &PerformanceSettings) -> std::io::Result<()> {
        Settings {
            performance: performance.clone(),
            ..Settings::load(path)
        }
        .save(path)
    }

    /// Write through a temporary file, so a short write never replaces a good file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        self.performance.validate().map_err(std::io::Error::other)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(e) = fotella_platform::durable::atomic_replace(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// A typed settings-read failure. [`load`] converts every variant to defaults;
/// [`try_load`] lets a caller display the reason.
#[derive(Debug)]
pub enum SettingsLoadError {
    Io(std::io::Error),
    InvalidJson(serde_json::Error),
    InvalidValue(String),
}

impl std::fmt::Display for SettingsLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "reading performance settings: {error}"),
            Self::InvalidJson(error) => write!(f, "parsing performance settings JSON: {error}"),
            Self::InvalidValue(error) => write!(f, "invalid performance settings: {error}"),
        }
    }
}

impl std::error::Error for SettingsLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidJson(error) => Some(error),
            Self::InvalidValue(_) => None,
        }
    }
}

/// Load and validate a complete settings file.
pub fn try_load(path: &Path) -> Result<PerformanceSettings, SettingsLoadError> {
    let bytes = std::fs::read(path).map_err(SettingsLoadError::Io)?;
    let settings = serde_json::from_slice::<PerformanceSettings>(&bytes)
        .map_err(SettingsLoadError::InvalidJson)?;
    settings
        .validate()
        .map_err(SettingsLoadError::InvalidValue)?;
    Ok(settings)
}

/// Load settings, falling back to machine defaults for a missing, malformed,
/// partial, or invalid file. Call [`try_load`] when the error should be shown.
pub fn load(path: &Path) -> PerformanceSettings {
    try_load(path).unwrap_or_default()
}

/// Platform-appropriate user configuration path.
pub fn default_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Some(root) = std::env::var_os("APPDATA") {
        return PathBuf::from(root).join("Fotella").join("settings.json");
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Fotella")
            .join("settings.json");
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(root) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(root).join("fotella").join("settings.json");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("fotella")
                .join("settings.json");
        }
    }

    PathBuf::from("fotella-performance.json")
}

/// Why a GPU request leaves the thumbnail pipeline on the CPU. This selection
/// governs thumbnail decode and scaling only; render nodes report their own
/// backends through [`crate::backend::BackendRecord`].
pub const GPU_UNAVAILABLE_REASON: &str = "thumbnail decode and scaling have no GPU implementation";

/// The face of the disabled GPU choice in Settings. Fotella 1.0 builds no GPU
/// render kernels into any user path, so the choice cannot be taken.
pub const GPU_CHOICE_FACE: &str = "GPU (not available in this build)";

/// Why the GPU choice is disabled, shown under it in Settings.
pub const GPU_NOT_IN_BUILD_REASON: &str =
    "this build runs every render node, export and thumbnail on the CPU. GPU kernels are planned for a later release";

/// What a request runs on, as Settings says it.
pub const USING_CPU: &str = "Using CPU";

/// Requested and active compute backends, plus a user-presentable fallback
/// reason when the request cannot be honoured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendSelection {
    pub requested: ComputeBackend,
    pub active: ComputeBackend,
    pub fallback_reason: Option<&'static str>,
}

/// Select the thumbnail pipeline's backend. JPEG/PNG decode and Lanczos3
/// thumbnail scaling are CPU-only, so Auto selects CPU and Gpu reports a
/// fallback. Render nodes choose per node; see [`crate::backend`].
pub fn resolve_backend(requested: ComputeBackend) -> BackendSelection {
    match requested {
        ComputeBackend::Gpu => BackendSelection {
            requested,
            active: ComputeBackend::Cpu,
            fallback_reason: Some(GPU_UNAVAILABLE_REASON),
        },
        ComputeBackend::Auto | ComputeBackend::Cpu => BackendSelection {
            requested,
            active: ComputeBackend::Cpu,
            fallback_reason: None,
        },
    }
}

impl BackendSelection {
    /// The line Settings shows for this selection. Every request runs on the
    /// CPU in this build. A GPU request, kept from an older settings file,
    /// says so and names why.
    pub fn status_line(&self) -> String {
        match self.requested {
            ComputeBackend::Gpu => {
                format!("{USING_CPU}. {GPU_CHOICE_FACE}: {GPU_NOT_IN_BUILD_REASON}.")
            }
            ComputeBackend::Auto | ComputeBackend::Cpu => format!("{USING_CPU}."),
        }
    }
}

fn default_memory_budget_mb() -> u64 {
    const FALLBACK_MB: u64 = 2_048;
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios"
    ))]
    {
        // One eighth leaves headroom for source decode buffers, the UI, and
        // other applications. Bounds avoid unusably tiny and excessive values.
        system_memory::Snapshot::get()
            .ok()
            .map(|snapshot| snapshot.total / (8 * 1024 * 1024))
            .filter(|mb| *mb > 0)
            .unwrap_or(FALLBACK_MB)
            .clamp(256, 4_096)
    }

    #[cfg(not(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios"
    )))]
    FALLBACK_MB
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn path(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "fotella-performance-{tag}-{}-{}.json",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn both_halves_of_the_one_file_survive_each_others_saves() {
        let p = path("halves");
        let perf = PerformanceSettings {
            backend: ComputeBackend::Cpu,
            memory_budget_mb: 3000,
            worker_threads: 5,
        };
        // A pre-unification file: the performance fields flat at the top.
        perf.save(&p).unwrap();
        let read = Settings::try_load(&p).unwrap();
        assert_eq!(read.performance, perf, "a flat file is not defaulted");
        assert!(!Settings::has_presentation(&p));

        // A presentation save keeps the performance half...
        let mut s = read;
        s.presentation.button_labels = true;
        s.save(&p).unwrap();
        // ...and a performance save keeps the presentation half.
        let faster = PerformanceSettings {
            worker_threads: 7,
            ..perf
        };
        Settings::save_performance(&p, &faster).unwrap();
        let after = Settings::try_load(&p).unwrap();
        assert_eq!(after.performance, faster);
        assert!(after.presentation.button_labels);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn theme_and_motion_default_when_absent_and_round_trip() {
        let p = path("theme-absent");
        std::fs::write(
            &p,
            br#"{"presentation":{"button_labels":true,"filename_captions":true}}"#,
        )
        .unwrap();
        let read = Settings::try_load(&p).unwrap();
        assert!(read.presentation.button_labels && read.presentation.filename_captions);
        assert_eq!(read.presentation.theme, ThemeChoice::ClassicLight);
        assert_eq!(read.presentation.reduced_motion, MotionChoice::Auto);

        let mut s = read;
        s.presentation.theme = ThemeChoice::Oled;
        s.presentation.reduced_motion = MotionChoice::On;
        s.save(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains(r#""theme": "oled""#), "{text}");
        assert!(text.contains(r#""reduced_motion": "on""#), "{text}");
        let after = Settings::try_load(&p).unwrap();
        assert_eq!(after.presentation.theme, ThemeChoice::Oled);
        assert_eq!(after.presentation.reduced_motion, MotionChoice::On);
        let _ = std::fs::remove_file(&p);
    }

    /// An unknown value for either field costs only that field, as a damaged
    /// session section does.
    #[test]
    fn an_unrecognised_theme_or_motion_keeps_the_rest_of_the_file() {
        let p = path("theme-junk");
        for junk in [
            r#""theme":"neon","reduced_motion":"sometimes""#,
            r#""theme":7,"reduced_motion":null"#,
            r#""theme":{"a":1},"reduced_motion":[true]"#,
        ] {
            let file = format!(
                r#"{{"performance":{{"backend":"cpu","memory_budget_mb":777,"worker_threads":2}},
                "presentation":{{"button_labels":true,{junk}}},
                "session":{{"fullscreen":true}}}}"#
            );
            std::fs::write(&p, file).unwrap();
            let s = Settings::try_load(&p).unwrap();
            assert_eq!(s.performance.memory_budget_mb, 777, "{junk}");
            assert!(s.presentation.button_labels, "{junk}");
            assert!(s.session.fullscreen, "{junk}");
            assert_eq!(s.presentation.theme, ThemeChoice::ClassicLight, "{junk}");
            assert_eq!(s.presentation.reduced_motion, MotionChoice::Auto, "{junk}");
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn defaults_are_machine_sized_and_valid() {
        let settings = PerformanceSettings::default();
        assert_eq!(settings.backend, ComputeBackend::Auto);
        assert!(settings.memory_budget_mb >= 256);
        assert_eq!(
            settings.worker_threads,
            std::thread::available_parallelism().map_or(1, |n| n.get())
        );
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = path("round-trip");
        let expected = PerformanceSettings {
            backend: ComputeBackend::Cpu,
            memory_budget_mb: 768,
            worker_threads: 3,
        };
        expected.save(&path).unwrap();
        assert_eq!(try_load(&path).unwrap(), expected);
        assert_eq!(load(&path), expected);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn malformed_and_partial_files_fall_back_with_typed_errors() {
        let malformed = path("malformed");
        std::fs::write(&malformed, b"{not-json").unwrap();
        assert!(matches!(
            try_load(&malformed),
            Err(SettingsLoadError::InvalidJson(_))
        ));
        assert_eq!(load(&malformed), PerformanceSettings::default());

        let partial = path("partial");
        std::fs::write(&partial, br#"{"backend":"cpu"}"#).unwrap();
        assert!(matches!(
            try_load(&partial),
            Err(SettingsLoadError::InvalidJson(_))
        ));
        assert_eq!(load(&partial), PerformanceSettings::default());

        std::fs::remove_file(malformed).ok();
        std::fs::remove_file(partial).ok();
    }

    #[test]
    fn missing_file_falls_back_and_remains_reportable() {
        let missing = path("missing");
        assert!(matches!(try_load(&missing), Err(SettingsLoadError::Io(_))));
        assert_eq!(load(&missing), PerformanceSettings::default());
    }

    #[test]
    fn zero_values_are_rejected() {
        let path = path("zero");
        std::fs::write(
            &path,
            br#"{"backend":"auto","memory_budget_mb":0,"worker_threads":0}"#,
        )
        .unwrap();
        assert!(matches!(
            try_load(&path),
            Err(SettingsLoadError::InvalidValue(_))
        ));
        assert_eq!(load(&path), PerformanceSettings::default());
        std::fs::remove_file(path).ok();
    }

    /// The Settings gate, `cargo test -p fotella-core settings`, matches this
    /// module's path.
    mod settings {
        use super::*;

        #[test]
        fn persisted_gpu_setting_loads_without_error() {
            let p = path("persisted-gpu");
            std::fs::write(
                &p,
                br#"{"performance":{"backend":"gpu","memory_budget_mb":512,"worker_threads":2}}"#,
            )
            .unwrap();
            let read = Settings::try_load(&p).expect("a saved GPU choice loads");
            assert_eq!(
                read.performance.backend,
                ComputeBackend::Gpu,
                "the value is kept"
            );
            let sel = read.performance.backend_selection();
            assert_eq!(sel.active, ComputeBackend::Cpu);
            assert!(
                sel.status_line().starts_with(USING_CPU),
                "{}",
                sel.status_line()
            );
            assert!(sel.status_line().contains(GPU_CHOICE_FACE));
            let _ = std::fs::remove_file(&p);
        }

        #[test]
        fn every_choice_says_using_cpu() {
            for b in [
                ComputeBackend::Auto,
                ComputeBackend::Cpu,
                ComputeBackend::Gpu,
            ] {
                let sel = resolve_backend(b);
                assert_eq!(sel.active, ComputeBackend::Cpu);
                assert!(sel.status_line().starts_with(USING_CPU));
            }
        }
    }

    #[test]
    fn gpu_request_reports_cpu_fallback() {
        assert_eq!(
            resolve_backend(ComputeBackend::Gpu),
            BackendSelection {
                requested: ComputeBackend::Gpu,
                active: ComputeBackend::Cpu,
                fallback_reason: Some(GPU_UNAVAILABLE_REASON),
            }
        );
        assert_eq!(
            resolve_backend(ComputeBackend::Auto).active,
            ComputeBackend::Cpu
        );
    }

    #[test]
    fn ui_style_defaults_to_classic_picasa_and_round_trips_darkroom_gallery() {
        let p = path("ui-style-roundtrip");
        // Missing ui_style in an older settings file boots into ClassicPicasa.
        std::fs::write(
            &p,
            r#"{"performance":{"backend":"auto","memory_budget_mb":512,"worker_threads":2},
                "presentation":{"button_labels":false,"captions":false,"theme":"dark","reduced_motion":"auto"}}"#,
        )
        .unwrap();
        let legacy = Settings::try_load(&p).unwrap();
        assert_eq!(legacy.presentation.ui_style, UiStyle::ClassicPicasa);
        assert_eq!(legacy.schema_version, SETTINGS_SCHEMA_VERSION);

        // Saving DarkroomGallery persists schema_version and round-trips cleanly.
        let mut modern = legacy.clone();
        modern.presentation.ui_style = UiStyle::DarkroomGallery;
        modern.save(&p).unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(raw.contains("\"schema_version\""));
        assert!(raw.contains("\"darkroom_gallery\""));
        let loaded = Settings::try_load(&p).unwrap();
        assert_eq!(loaded.presentation.ui_style, UiStyle::DarkroomGallery);
        assert_eq!(loaded.schema_version, SETTINGS_SCHEMA_VERSION);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn unrecognised_ui_style_falls_back_to_classic_picasa() {
        let p = path("ui-style-junk");
        std::fs::write(
            &p,
            r#"{"performance":{"backend":"cpu","memory_budget_mb":512,"worker_threads":2},
                "presentation":{"button_labels":true,"ui_style":"future_chrome","theme":"dark"}}"#,
        )
        .unwrap();
        let loaded = Settings::try_load(&p).unwrap();
        assert_eq!(loaded.presentation.ui_style, UiStyle::ClassicPicasa);
        assert_eq!(loaded.presentation.theme, ThemeChoice::Dark);
        assert!(loaded.presentation.button_labels);
        let _ = std::fs::remove_file(&p);
    }
}
