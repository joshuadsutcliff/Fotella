//! Shared application policy that has no UI dependency.

pub mod backend;
pub mod panic_log;
mod memory;
mod performance;

pub use memory::{
    disk_refusal, free_disk_bytes, plan_image_work, MemoryError, MemoryEstimate, MemoryEstimateKind, MemoryGovernor, MemoryKind,
    MemoryLease, MemoryReport, MemorySnapshot, PixelPath, PressureDecision, PressureRelief,
    PressureStep, TiledCost, WorkCost, WorkRequest, MIB, THUMBNAIL_SHARE_DIVISOR,
};
pub use performance::{
    default_path, load, resolve_backend, try_load, BackendSelection, ComputeBackend,
    PerformanceSettings, PresentationSettings, SessionSettings, SessionView, Settings, SettingsLoadError,
    WindowFrame, GPU_UNAVAILABLE_REASON,
};
