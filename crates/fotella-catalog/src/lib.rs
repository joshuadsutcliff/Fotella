//! `fotella-catalog`: the library foundation for fotella.
//!
//! Three deliverables from the ratified design
//! (`Areas/Work/Projects/Fotella/Design/2026-10-15-Ratified-Design-and-Build-Plan.md`):
//!
//! 1. [`scan`]: an in-place folder scanner with an exclusion list. It never
//!    moves or copies photos; it records where they already live.
//! 2. [`index`]: a SQLite index. Per the design the index is a *rebuildable*
//!    cache, never library truth. Sidecars remain authoritative.
//! 3. [`ini`]: a lossless legacy sidecar reader and writer. This is the hard
//!    requirement: it must round-trip a real legacy app sidecar without losing
//!    unknown keys, comments, blank lines or ordering, because generic INI
//!    crates discard exactly that information.
//!
//! Phase 3 adds the typed form of the import contract
//! (`docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`):
//! [`import`] (ImportState, journal framing, erase eligibility), [`library`]
//! (root identity, the persisted set of roots and the library scan), [`watch`]
//! (the watcher engine and its events) and [`device`] (the device interface and
//! DCIM discovery).
//!
//! Core crates carry no UI dependency (design section 2); this crate holds none.

pub mod authority;
pub mod device;
pub mod error;
pub mod hash;
pub mod import;
pub mod index;
pub mod ini;
pub mod journal;
pub mod library;
pub mod scan;
pub mod timestamp;
pub mod watch;

pub use authority::{
    classify, decode_bool, decode_gps, decode_list, decode_text, encode_bool, encode_gps,
    encode_list, encode_text, meta_section, rule, seed_as_fotella, Authority, DurableMetadata,
    Field, FieldRule, Provenance, AUTHORITY_TABLE, OWNED_META_KEYS, SEEDABLE_KEYS,
};
pub use device::{
    Device, DeviceError, DeviceEvent, DeviceInterface, DeviceMonitor, DirectDevice, DirectProtocol,
    Discovery, OsVolumes, VolumeSource, DCIM_DIR_NAME, MOUNT_POLL_INTERVAL,
};
pub use error::{CatalogError, Result};
pub use hash::{hash_bytes, hash_file, hash_reader, ContentHash};
pub use import::{
    decode_journal, encode_frame, encode_header, is_staging_name, read_journal,
    shoot_erase_eligible, staging_name, Decoded, FailReason, ImportState, JournalError,
    MtimeGranularity, Record, ShootId, ShootView, SourceIdentity, SourceMatch, StateDetail,
    TornTail, JOURNAL_MAGIC, JOURNAL_VERSION, MAX_PAYLOAD,
};
pub use index::{
    integrity_check_file, probe_index, CatalogIndex, HiddenFilter, MediaFacts, PendingHash,
    PhotoRow, Query, RelinkReport, SortKey, Step, SCHEMA_VERSION,
};
pub use ini::{LosslessIni, Section};
pub use journal::{ImportJournal, StoreError};
pub use library::{
    AddOutcome, Library, LibraryError, LibraryRoot, LibraryScanReport, RootId, RootScanReport,
    RootScanResult, RootStatus, ScanHandle, ScanPhase, ScanProgress, LIBRARY_FILE_NAME,
    ROOT_MARKER_NAME, SCAN_BATCH_PHOTOS, SCAN_PROGRESS_ENTRIES,
};
pub use scan::{
    admit, is_export_directory, undecodable_reason, Admission, CancelToken, ScanEnd, ScanOptions,
    ScanStop, ScannedPhoto, Scanner, LIBRARY_SCAN_MAX_ENTRIES,
};
pub use timestamp::{
    capture_date_from_unix, normalise_capture_date, CAPTURE_SOURCE_EXIF, CAPTURE_SOURCE_FOTELLA,
    CAPTURE_SOURCE_MTIME,
};
pub use watch::{
    apply_rename, is_own_echo, is_own_write, is_watch_ignored, is_watch_ignored_path,
    note_own_write, watch_admits, RenameApplied, RootWatchState, WatchAction, WatchError,
    WatchEvent, WatchKind, WatchService, DIR_EXPAND_MAX_ENTRIES, ENGINE_TICK, OWN_WRITE_WINDOW,
    RAW_QUEUE_EVENTS, RENAME_PAIR_WINDOW, ROOT_PROBE_INTERVAL, WATCH_QUEUE_EVENTS,
};

/// File extensions fotella treats as photos during an in-place scan.
///
/// Iteration 2 moved the authoritative list to `fotella-image`, which owns
/// decode and therefore owns the question of what fotella can open. This is a
/// re-export so existing callers of `fotella_catalog::PHOTO_EXTENSIONS` keep
/// working while there is a single source of truth.
pub use fotella_image::PHOTO_EXTENSIONS;
