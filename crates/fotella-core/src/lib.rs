//! Shared application policy that has no UI dependency.

mod performance;

pub use performance::{
    default_path, load, resolve_backend, try_load, BackendSelection, ComputeBackend,
    PerformanceSettings, SettingsLoadError, GPU_UNAVAILABLE_REASON,
};
