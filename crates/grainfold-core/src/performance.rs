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
    /// Save pretty JSON, creating the parent directory when one is present.
    /// The temporary-file rename prevents a short write from replacing a good
    /// settings file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        self.validate().map_err(std::io::Error::other)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)?;
        #[cfg(target_os = "windows")]
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        std::fs::rename(tmp, path)
    }

    /// Resolve the requested backend to an implementation available today.
    pub fn backend_selection(&self) -> BackendSelection {
        resolve_backend(self.backend)
    }

    fn validate(&self) -> Result<(), String> {
        if self.memory_budget_mb == 0 {
            return Err("memory_budget_mb must be greater than zero".into());
        }
        if self.worker_threads == 0 {
            return Err("worker_threads must be greater than zero".into());
        }
        Ok(())
    }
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
        return PathBuf::from(root)
            .join("Grainfold")
            .join("performance.json");
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Grainfold")
            .join("performance.json");
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(root) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(root)
                .join("grainfold")
                .join("performance.json");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("grainfold")
                .join("performance.json");
        }
    }

    PathBuf::from("grainfold-performance.json")
}

/// The exact explanation returned for an explicit GPU request today.
pub const GPU_UNAVAILABLE_REASON: &str = "no GPU-accelerated operations are implemented yet";

/// Requested and active compute backends, plus a user-presentable fallback
/// reason when the request cannot be honoured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendSelection {
    pub requested: ComputeBackend,
    pub active: ComputeBackend,
    pub fallback_reason: Option<&'static str>,
}

/// Select an implemented backend. JPEG/PNG decode and Lanczos3 thumbnail
/// scaling are CPU-only today, so Auto selects CPU and Gpu reports a fallback.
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
            "grainfold-performance-{tag}-{}-{}.json",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ))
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
}
