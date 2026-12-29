//! Shared application policy that has no UI dependency.

#![forbid(unsafe_code)]

pub mod backend;
pub mod cancel;
pub mod durable;
pub mod file_types;
pub mod fs_ops;
pub mod journal;
mod memory;
pub mod output;
pub mod panic_log;
mod performance;
pub mod platform_capability;
pub mod screenshot;
pub mod state;

pub use cancel::CancelToken;
pub use file_types::{
    active_file_types, detect_duplicates_active, set_active_file_types,
    set_detect_duplicates_active, FileKind, FileTypes, ImportPrefs,
};
pub use fs_ops::{rename_no_replace, rename_no_replace_with};
pub use memory::{
    disk_refusal, free_disk_bytes, plan_image_work, trim_process_working_set, MemoryError,
    MemoryEstimate, MemoryEstimateKind, MemoryGovernor, MemoryKind, MemoryLease, MemoryReport,
    MemorySnapshot, PixelPath, PressureDecision, PressureRelief, PressureStep, TiledCost, WorkCost,
    WorkRequest, MIB, THUMBNAIL_SHARE_DIVISOR,
};
pub use performance::{
    default_path, load, recommended_setup_answers, resolve_backend, try_load, BackendSelection,
    CaptionMode, ComputeBackend, EmailPrefs, ExportPrefs, ExportQualityType, FolderSort,
    FolderViewPrefs, MotionChoice, PerformanceSettings, PresentationSettings, SessionSettings,
    SessionView, Settings, SettingsLoadError, SetupAnswers, SlideshowPrefs, ThemeChoice, UiStyle,
    WindowFrame, CURRENT_SETUP_VERSION, GPU_CHOICE_FACE, GPU_NOT_IN_BUILD_REASON,
    GPU_UNAVAILABLE_REASON, SETTINGS_SCHEMA_VERSION, USING_CPU,
};
pub use platform_capability::{
    AdapterClass, Capability, CapabilityReport, CapabilityStatus, CiFields, GpuAdapter,
    Unavailable, UnavailableReason,
};
pub use state::{migrate_state_file, state_dir, Migration, MigrationStep};
