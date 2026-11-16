//! The Phase 3 import engine (contract
//! `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`,
//! sections 1 to 3, 7, 11 to 14).
//!
//! [`Importer::run`] copies a shoot of source files into a library folder
//! through the journal: every intent is durable before the first byte of any
//! entry is copied, and every journal append follows the filesystem work it
//! records (contract section 2). [`Importer::erase`] unlinks the sources of an
//! eligible shoot, and [`Importer::recover`] finishes or stops every entry
//! from its latest journal state (contract section 3).
//!
//! Scope of P3-I1:
//!
//! - Duplicate detection (WI-16) runs at `intent`: a source whose bytes match a
//!   library file records `intent -> duplicate` and is never copied. The
//!   `staged -> duplicate` edge stays unused. A duplicate entry is
//!   erase-eligible but erase never touches its card copy.
//! - Library root persistence is P3-I3, so library membership is committed as
//!   the index row being present for the destination, its path under the
//!   plan's root directory, and its content hash recorded. Recovery has no
//!   plan, so it checks the row and the hash only.
//!
//! P3-I2 adds the fault hook: every step the engine takes is fronted by its
//! own [`Checkpoint`], at which a [`FaultHook`] can observe, crash, inject an
//! I/O error or raise the cancel flag. A checkpoint fires before its step, so
//! a crash there means the step did not happen. A crash returns through `?`
//! as [`ImportError::Crashed`] with no further write and no cleanup.
//!
//! The engine owns two connections to the catalog database, as `main.rs`
//! does: a [`CatalogIndex`] for the upsert and `record_hash`, and the
//! [`SidecarMetadata`] store for the sidecar publish and the projection.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_catalog::import::{
    staging_name, FailReason, ImportState, MtimeGranularity, ShootId, SourceIdentity, SourceMatch,
    StateDetail,
};
use fotella_catalog::{
    hash_file, hash_reader, CatalogError, CatalogIndex, ImportJournal, Library, RootId, RootStatus,
    ScannedPhoto, StoreError,
};
use fotella_catalog::{ContentHash, DurableMetadata};
use fotella_core::durable::{self, SourceStat, UncachedRead, VerifyRead};
use fotella_core::fs_ops::rename_no_replace;

use crate::metadata::SidecarMetadata;

/// One import request.
#[derive(Debug, Clone)]
pub struct ImportPlan {
    /// The source files, in entry order.
    pub sources: Vec<PathBuf>,
    /// The library root directory the destination folder lives under.
    pub root_dir: PathBuf,
    /// The library root's identity (contract section 8).
    pub root: RootId,
    /// The destination folder; must be under `root_dir`.
    pub dest_dir: PathBuf,
    /// Whether the user asked for the card copies to be erased.
    pub erase_requested: bool,
}

/// One step of the engine. A checkpoint fires before the step it fronts, so a
/// crash at it means the step did not happen. Each call site has its own
/// variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkpoint {
    /// `begin_shoot`: the shoot file and its `ShootOpened` record.
    ShootOpenAppend,
    /// `stat_source` that builds an entry's intent.
    SourceStatForIntent { entry: u32 },
    /// `add_intent`.
    IntentAppend { entry: u32 },
    /// `seal`.
    SealAppend,
    /// Recovery of `intent`: removal of a leftover staging file.
    StaleStagingRemove { entry: u32 },
    /// Recovery of `staged`: uncached read of the staging file.
    StagingRecheck { entry: u32 },
    /// Recovery of `staged`: uncached read of the destination.
    DestinationRecheck { entry: u32 },
    /// Recovery of `staged`: removal of a mismatched staging file.
    MismatchStagingRemove { entry: u32 },
    /// `stat_source` before the source is opened for the copy.
    SourceStatBeforeCopy { entry: u32 },
    /// `File::open` of the source.
    SourceOpen { entry: u32 },
    /// `create_new` of the staging file.
    StagingCreate { entry: u32 },
    /// The stream of the source into the staging file.
    StagingWrite { entry: u32 },
    /// `flush_file` of the staging file.
    StagingFlush { entry: u32 },
    /// Removal of the staging file after a failed write or flush.
    StagingDiscardAfterCopyFailure { entry: u32 },
    /// Removal of the staging file after the copy differed from what was recorded.
    StagingDiscardAfterChange { entry: u32 },
    /// `advance(staged)`.
    StagedAppend { entry: u32 },
    /// `rename_no_replace` of the staging file onto the destination.
    Rename { entry: u32 },
    /// Removal of the staging file after a failed rename.
    StagingDiscardAfterRenameFailure { entry: u32 },
    /// `sync_parent` of the destination before `published`.
    DestParentSync { entry: u32 },
    /// `file_key` of the destination for the `published` record.
    DestFileKey { entry: u32 },
    /// `advance(published)`.
    PublishedAppend { entry: u32 },
    /// Recovery of `published`: `sync_parent` of the destination.
    RecoveryParentSync { entry: u32 },
    /// The uncached read of the destination through the seam.
    VerifyRead { entry: u32 },
    /// `file_key` of a mismatched destination.
    MismatchKeyRead { entry: u32 },
    /// Removal of a mismatched destination proven ours.
    MismatchDestRemove { entry: u32 },
    /// `sync_parent` after a mismatched destination was removed.
    MismatchParentSync { entry: u32 },
    /// `stat_source` of the verify step.
    SourceRestat { entry: u32 },
    /// `hash_file` of the source on `NeedsContentCheck` at the verify step.
    SourceContentCheck { entry: u32 },
    /// `advance(verified)`.
    VerifiedAppend { entry: u32 },
    /// `SidecarMetadata::write`.
    SidecarWrite { entry: u32 },
    /// `CatalogIndex::upsert`.
    IndexUpsert { entry: u32 },
    /// `hash_file` of the destination.
    Rehash { entry: u32 },
    /// `CatalogIndex::record_hash`.
    RecordHash { entry: u32 },
    /// `SidecarMetadata::project_all`.
    Projection { entry: u32 },
    /// The library membership step.
    MembershipWrite { entry: u32 },
    /// `advance(cataloged)`.
    CatalogedAppend { entry: u32 },
    /// Settled: after the cataloged append; fronts nothing in this entry.
    EntryCataloged { entry: u32 },
    /// `fail`.
    FailedAppend { entry: u32 },
    /// Cancel: removal of an entry's staging file, only when one is present.
    CancelStagingRemove { entry: u32 },
    /// `cancel`.
    CancelAppend,
    /// Erase: `metadata` of the resolved destination.
    EraseDestinationStat { entry: u32 },
    /// Erase: `hash_file` of the resolved destination.
    EraseDestinationContentCheck { entry: u32 },
    /// Erase: `stat_source` of the source immediately before its unlink.
    EraseSourceRestat { entry: u32 },
    /// Erase: `hash_file` of the source on `NeedsContentCheck`.
    EraseContentCheck { entry: u32 },
    /// Erase: `rename_no_replace` of the source into quarantine.
    SourceQuarantine { entry: u32 },
    /// Erase: `stat_source` of the quarantined source.
    QuarantineSourceRestat { entry: u32 },
    /// Erase: `hash_file` of the quarantined source.
    QuarantineContentCheck { entry: u32 },
    /// Erase: `remove_file` of the quarantined source.
    SourceUnlink { entry: u32 },
    /// Erase: `sync_parent` of the source.
    SourceParentSync { entry: u32 },
    /// `advance(erased)`.
    ErasedAppend { entry: u32 },
    /// Settled: after the erased append; fronts nothing in this entry.
    EntryErased { entry: u32 },
    /// Recovery: `retire` of a shoot file with zero complete records.
    ZeroRecordRetire,
}

/// The fieldless kind of a [`Checkpoint`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub enum CheckpointKind {
    /// See [`Checkpoint::ShootOpenAppend`].
    ShootOpenAppend,
    /// See [`Checkpoint::SourceStatForIntent`].
    SourceStatForIntent,
    /// See [`Checkpoint::IntentAppend`].
    IntentAppend,
    /// See [`Checkpoint::SealAppend`].
    SealAppend,
    /// See [`Checkpoint::StaleStagingRemove`].
    StaleStagingRemove,
    /// See [`Checkpoint::StagingRecheck`].
    StagingRecheck,
    /// See [`Checkpoint::DestinationRecheck`].
    DestinationRecheck,
    /// See [`Checkpoint::MismatchStagingRemove`].
    MismatchStagingRemove,
    /// See [`Checkpoint::SourceStatBeforeCopy`].
    SourceStatBeforeCopy,
    /// See [`Checkpoint::SourceOpen`].
    SourceOpen,
    /// See [`Checkpoint::StagingCreate`].
    StagingCreate,
    /// See [`Checkpoint::StagingWrite`].
    StagingWrite,
    /// See [`Checkpoint::StagingFlush`].
    StagingFlush,
    /// See [`Checkpoint::StagingDiscardAfterCopyFailure`].
    StagingDiscardAfterCopyFailure,
    /// See [`Checkpoint::StagingDiscardAfterChange`].
    StagingDiscardAfterChange,
    /// See [`Checkpoint::StagedAppend`].
    StagedAppend,
    /// See [`Checkpoint::Rename`].
    Rename,
    /// See [`Checkpoint::StagingDiscardAfterRenameFailure`].
    StagingDiscardAfterRenameFailure,
    /// See [`Checkpoint::DestParentSync`].
    DestParentSync,
    /// See [`Checkpoint::DestFileKey`].
    DestFileKey,
    /// See [`Checkpoint::PublishedAppend`].
    PublishedAppend,
    /// See [`Checkpoint::RecoveryParentSync`].
    RecoveryParentSync,
    /// See [`Checkpoint::VerifyRead`].
    VerifyRead,
    /// See [`Checkpoint::MismatchKeyRead`].
    MismatchKeyRead,
    /// See [`Checkpoint::MismatchDestRemove`].
    MismatchDestRemove,
    /// See [`Checkpoint::MismatchParentSync`].
    MismatchParentSync,
    /// See [`Checkpoint::SourceRestat`].
    SourceRestat,
    /// See [`Checkpoint::SourceContentCheck`].
    SourceContentCheck,
    /// See [`Checkpoint::VerifiedAppend`].
    VerifiedAppend,
    /// See [`Checkpoint::SidecarWrite`].
    SidecarWrite,
    /// See [`Checkpoint::IndexUpsert`].
    IndexUpsert,
    /// See [`Checkpoint::Rehash`].
    Rehash,
    /// See [`Checkpoint::RecordHash`].
    RecordHash,
    /// See [`Checkpoint::Projection`].
    Projection,
    /// See [`Checkpoint::MembershipWrite`].
    MembershipWrite,
    /// See [`Checkpoint::CatalogedAppend`].
    CatalogedAppend,
    /// See [`Checkpoint::EntryCataloged`].
    EntryCataloged,
    /// See [`Checkpoint::FailedAppend`].
    FailedAppend,
    /// See [`Checkpoint::CancelStagingRemove`].
    CancelStagingRemove,
    /// See [`Checkpoint::CancelAppend`].
    CancelAppend,
    /// See [`Checkpoint::EraseDestinationStat`].
    EraseDestinationStat,
    /// See [`Checkpoint::EraseDestinationContentCheck`].
    EraseDestinationContentCheck,
    /// See [`Checkpoint::EraseSourceRestat`].
    EraseSourceRestat,
    /// See [`Checkpoint::EraseContentCheck`].
    EraseContentCheck,
    /// See [`Checkpoint::SourceQuarantine`].
    SourceQuarantine,
    /// See [`Checkpoint::QuarantineSourceRestat`].
    QuarantineSourceRestat,
    /// See [`Checkpoint::QuarantineContentCheck`].
    QuarantineContentCheck,
    /// See [`Checkpoint::SourceUnlink`].
    SourceUnlink,
    /// See [`Checkpoint::SourceParentSync`].
    SourceParentSync,
    /// See [`Checkpoint::ErasedAppend`].
    ErasedAppend,
    /// See [`Checkpoint::EntryErased`].
    EntryErased,
    /// See [`Checkpoint::ZeroRecordRetire`].
    ZeroRecordRetire,
}

impl CheckpointKind {
    /// Every kind.
    pub const ALL: &'static [CheckpointKind] = &[
        CheckpointKind::ShootOpenAppend,
        CheckpointKind::SourceStatForIntent,
        CheckpointKind::IntentAppend,
        CheckpointKind::SealAppend,
        CheckpointKind::StaleStagingRemove,
        CheckpointKind::StagingRecheck,
        CheckpointKind::DestinationRecheck,
        CheckpointKind::MismatchStagingRemove,
        CheckpointKind::SourceStatBeforeCopy,
        CheckpointKind::SourceOpen,
        CheckpointKind::StagingCreate,
        CheckpointKind::StagingWrite,
        CheckpointKind::StagingFlush,
        CheckpointKind::StagingDiscardAfterCopyFailure,
        CheckpointKind::StagingDiscardAfterChange,
        CheckpointKind::StagedAppend,
        CheckpointKind::Rename,
        CheckpointKind::StagingDiscardAfterRenameFailure,
        CheckpointKind::DestParentSync,
        CheckpointKind::DestFileKey,
        CheckpointKind::PublishedAppend,
        CheckpointKind::RecoveryParentSync,
        CheckpointKind::VerifyRead,
        CheckpointKind::MismatchKeyRead,
        CheckpointKind::MismatchDestRemove,
        CheckpointKind::MismatchParentSync,
        CheckpointKind::SourceRestat,
        CheckpointKind::SourceContentCheck,
        CheckpointKind::VerifiedAppend,
        CheckpointKind::SidecarWrite,
        CheckpointKind::IndexUpsert,
        CheckpointKind::Rehash,
        CheckpointKind::RecordHash,
        CheckpointKind::Projection,
        CheckpointKind::MembershipWrite,
        CheckpointKind::CatalogedAppend,
        CheckpointKind::EntryCataloged,
        CheckpointKind::FailedAppend,
        CheckpointKind::CancelStagingRemove,
        CheckpointKind::CancelAppend,
        CheckpointKind::EraseDestinationStat,
        CheckpointKind::EraseDestinationContentCheck,
        CheckpointKind::EraseSourceRestat,
        CheckpointKind::EraseContentCheck,
        CheckpointKind::SourceQuarantine,
        CheckpointKind::QuarantineSourceRestat,
        CheckpointKind::QuarantineContentCheck,
        CheckpointKind::SourceUnlink,
        CheckpointKind::SourceParentSync,
        CheckpointKind::ErasedAppend,
        CheckpointKind::EntryErased,
        CheckpointKind::ZeroRecordRetire,
    ];
}

impl Checkpoint {
    /// This checkpoint's kind.
    pub fn kind(&self) -> CheckpointKind {
        match self {
            Checkpoint::ShootOpenAppend => CheckpointKind::ShootOpenAppend,
            Checkpoint::SourceStatForIntent { .. } => CheckpointKind::SourceStatForIntent,
            Checkpoint::IntentAppend { .. } => CheckpointKind::IntentAppend,
            Checkpoint::SealAppend => CheckpointKind::SealAppend,
            Checkpoint::StaleStagingRemove { .. } => CheckpointKind::StaleStagingRemove,
            Checkpoint::StagingRecheck { .. } => CheckpointKind::StagingRecheck,
            Checkpoint::DestinationRecheck { .. } => CheckpointKind::DestinationRecheck,
            Checkpoint::MismatchStagingRemove { .. } => CheckpointKind::MismatchStagingRemove,
            Checkpoint::SourceStatBeforeCopy { .. } => CheckpointKind::SourceStatBeforeCopy,
            Checkpoint::SourceOpen { .. } => CheckpointKind::SourceOpen,
            Checkpoint::StagingCreate { .. } => CheckpointKind::StagingCreate,
            Checkpoint::StagingWrite { .. } => CheckpointKind::StagingWrite,
            Checkpoint::StagingFlush { .. } => CheckpointKind::StagingFlush,
            Checkpoint::StagingDiscardAfterCopyFailure { .. } => {
                CheckpointKind::StagingDiscardAfterCopyFailure
            }
            Checkpoint::StagingDiscardAfterChange { .. } => {
                CheckpointKind::StagingDiscardAfterChange
            }
            Checkpoint::StagedAppend { .. } => CheckpointKind::StagedAppend,
            Checkpoint::Rename { .. } => CheckpointKind::Rename,
            Checkpoint::StagingDiscardAfterRenameFailure { .. } => {
                CheckpointKind::StagingDiscardAfterRenameFailure
            }
            Checkpoint::DestParentSync { .. } => CheckpointKind::DestParentSync,
            Checkpoint::DestFileKey { .. } => CheckpointKind::DestFileKey,
            Checkpoint::PublishedAppend { .. } => CheckpointKind::PublishedAppend,
            Checkpoint::RecoveryParentSync { .. } => CheckpointKind::RecoveryParentSync,
            Checkpoint::VerifyRead { .. } => CheckpointKind::VerifyRead,
            Checkpoint::MismatchKeyRead { .. } => CheckpointKind::MismatchKeyRead,
            Checkpoint::MismatchDestRemove { .. } => CheckpointKind::MismatchDestRemove,
            Checkpoint::MismatchParentSync { .. } => CheckpointKind::MismatchParentSync,
            Checkpoint::SourceRestat { .. } => CheckpointKind::SourceRestat,
            Checkpoint::SourceContentCheck { .. } => CheckpointKind::SourceContentCheck,
            Checkpoint::VerifiedAppend { .. } => CheckpointKind::VerifiedAppend,
            Checkpoint::SidecarWrite { .. } => CheckpointKind::SidecarWrite,
            Checkpoint::IndexUpsert { .. } => CheckpointKind::IndexUpsert,
            Checkpoint::Rehash { .. } => CheckpointKind::Rehash,
            Checkpoint::RecordHash { .. } => CheckpointKind::RecordHash,
            Checkpoint::Projection { .. } => CheckpointKind::Projection,
            Checkpoint::MembershipWrite { .. } => CheckpointKind::MembershipWrite,
            Checkpoint::CatalogedAppend { .. } => CheckpointKind::CatalogedAppend,
            Checkpoint::EntryCataloged { .. } => CheckpointKind::EntryCataloged,
            Checkpoint::FailedAppend { .. } => CheckpointKind::FailedAppend,
            Checkpoint::CancelStagingRemove { .. } => CheckpointKind::CancelStagingRemove,
            Checkpoint::CancelAppend => CheckpointKind::CancelAppend,
            Checkpoint::EraseDestinationStat { .. } => CheckpointKind::EraseDestinationStat,
            Checkpoint::EraseDestinationContentCheck { .. } => {
                CheckpointKind::EraseDestinationContentCheck
            }
            Checkpoint::EraseSourceRestat { .. } => CheckpointKind::EraseSourceRestat,
            Checkpoint::EraseContentCheck { .. } => CheckpointKind::EraseContentCheck,
            Checkpoint::SourceQuarantine { .. } => CheckpointKind::SourceQuarantine,
            Checkpoint::QuarantineSourceRestat { .. } => CheckpointKind::QuarantineSourceRestat,
            Checkpoint::QuarantineContentCheck { .. } => CheckpointKind::QuarantineContentCheck,
            Checkpoint::SourceUnlink { .. } => CheckpointKind::SourceUnlink,
            Checkpoint::SourceParentSync { .. } => CheckpointKind::SourceParentSync,
            Checkpoint::ErasedAppend { .. } => CheckpointKind::ErasedAppend,
            Checkpoint::EntryErased { .. } => CheckpointKind::EntryErased,
            Checkpoint::ZeroRecordRetire => CheckpointKind::ZeroRecordRetire,
        }
    }

    /// The entry this checkpoint fronts, or `None` for a shoot-level one.
    pub fn entry(&self) -> Option<u32> {
        match self {
            Checkpoint::ShootOpenAppend
            | Checkpoint::SealAppend
            | Checkpoint::CancelAppend
            | Checkpoint::ZeroRecordRetire => None,
            Checkpoint::SourceStatForIntent { entry }
            | Checkpoint::IntentAppend { entry }
            | Checkpoint::StaleStagingRemove { entry }
            | Checkpoint::StagingRecheck { entry }
            | Checkpoint::DestinationRecheck { entry }
            | Checkpoint::MismatchStagingRemove { entry }
            | Checkpoint::SourceStatBeforeCopy { entry }
            | Checkpoint::SourceOpen { entry }
            | Checkpoint::StagingCreate { entry }
            | Checkpoint::StagingWrite { entry }
            | Checkpoint::StagingFlush { entry }
            | Checkpoint::StagingDiscardAfterCopyFailure { entry }
            | Checkpoint::StagingDiscardAfterChange { entry }
            | Checkpoint::StagedAppend { entry }
            | Checkpoint::Rename { entry }
            | Checkpoint::StagingDiscardAfterRenameFailure { entry }
            | Checkpoint::DestParentSync { entry }
            | Checkpoint::DestFileKey { entry }
            | Checkpoint::PublishedAppend { entry }
            | Checkpoint::RecoveryParentSync { entry }
            | Checkpoint::VerifyRead { entry }
            | Checkpoint::MismatchKeyRead { entry }
            | Checkpoint::MismatchDestRemove { entry }
            | Checkpoint::MismatchParentSync { entry }
            | Checkpoint::SourceRestat { entry }
            | Checkpoint::SourceContentCheck { entry }
            | Checkpoint::VerifiedAppend { entry }
            | Checkpoint::SidecarWrite { entry }
            | Checkpoint::IndexUpsert { entry }
            | Checkpoint::Rehash { entry }
            | Checkpoint::RecordHash { entry }
            | Checkpoint::Projection { entry }
            | Checkpoint::MembershipWrite { entry }
            | Checkpoint::CatalogedAppend { entry }
            | Checkpoint::EntryCataloged { entry }
            | Checkpoint::FailedAppend { entry }
            | Checkpoint::CancelStagingRemove { entry }
            | Checkpoint::EraseDestinationStat { entry }
            | Checkpoint::EraseDestinationContentCheck { entry }
            | Checkpoint::EraseSourceRestat { entry }
            | Checkpoint::EraseContentCheck { entry }
            | Checkpoint::SourceQuarantine { entry }
            | Checkpoint::QuarantineSourceRestat { entry }
            | Checkpoint::QuarantineContentCheck { entry }
            | Checkpoint::SourceUnlink { entry }
            | Checkpoint::SourceParentSync { entry }
            | Checkpoint::ErasedAppend { entry }
            | Checkpoint::EntryErased { entry } => Some(*entry),
        }
    }
}

/// What a [`FaultHook`] does at a checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The process dies here: the step does not happen and nothing runs after.
    Crash,
    /// The step returns this error instead of doing its work.
    Io(io::ErrorKind),
    /// Honored only at [`Checkpoint::StagingWrite`]: half of the source is
    /// written and then the write returns this error. Ignored elsewhere.
    PartialWrite(io::ErrorKind),
    /// Raise [`Importer::cancel_flag`]; the step then runs normally.
    Cancel,
}

/// Whether a simulated process is alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookState {
    /// No crash has fired.
    Running,
    /// A crash fired; every later hit crashes again and observes nothing.
    Crashed,
}

enum Trigger {
    At(Checkpoint),
    Nth(usize),
}

struct Arm {
    trigger: Trigger,
    fault: Option<Fault>,
}

/// The observer type of [`FaultHook::observe`].
pub type HitObserver = Box<dyn FnMut(&Checkpoint) + Send>;

/// The fault script of one [`Importer`].
///
/// When two arms match the same hit, the one armed first fires and the other
/// stays armed: an [`FaultHook::arm`] can fire at a later match, while an
/// [`FaultHook::arm_nth`] that lost its one hit never fires.
pub struct FaultHook {
    state: HookState,
    arms: Vec<Arm>,
    hits: usize,
    observers: Vec<HitObserver>,
    trace: Arc<Mutex<Vec<Checkpoint>>>,
}

impl Default for FaultHook {
    fn default() -> Self {
        FaultHook::new()
    }
}

impl FaultHook {
    /// A hook with nothing armed.
    pub fn new() -> FaultHook {
        FaultHook {
            state: HookState::Running,
            arms: Vec::new(),
            hits: 0,
            observers: Vec::new(),
            trace: Arc::default(),
        }
    }

    /// Fire `fault` once, at the first hit equal to `at`.
    pub fn arm(mut self, at: Checkpoint, fault: Fault) -> FaultHook {
        self.arms.push(Arm {
            trigger: Trigger::At(at),
            fault: Some(fault),
        });
        self
    }

    /// Fire `fault` once, at the `n`th hit (0-based) across all checkpoints.
    pub fn arm_nth(mut self, n: usize, fault: Fault) -> FaultHook {
        self.arms.push(Arm {
            trigger: Trigger::Nth(n),
            fault: Some(fault),
        });
        self
    }

    /// Call `f` on every hit, before any armed fault is evaluated.
    pub fn observe(mut self, f: HitObserver) -> FaultHook {
        self.observers.push(f);
        self
    }

    /// Every checkpoint hit while running, in order, shared with the holder.
    pub fn trace(&self) -> Arc<Mutex<Vec<Checkpoint>>> {
        self.trace.clone()
    }

    /// The hook's state.
    pub fn state(&self) -> HookState {
        self.state
    }

    fn hit(&mut self, cp: &Checkpoint) -> Option<Fault> {
        if self.state == HookState::Crashed {
            return Some(Fault::Crash);
        }
        self.trace
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(cp.clone());
        for f in &mut self.observers {
            f(cp);
        }
        let n = self.hits;
        self.hits += 1;
        let fired = self
            .arms
            .iter_mut()
            .find(|a| {
                a.fault.is_some()
                    && match &a.trigger {
                        Trigger::At(at) => at == cp,
                        Trigger::Nth(k) => *k == n,
                    }
            })
            .and_then(|a| a.fault.take());
        if fired == Some(Fault::Crash) {
            self.state = HookState::Crashed;
        }
        fired
    }
}

/// Why an engine call returned early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// A simulated process death at this checkpoint. Nothing ran after it.
    Crashed(Checkpoint),
    /// A journal store failure, or a run that could not start.
    Store(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Crashed(cp) => write!(f, "crashed at {cp:?}"),
            ImportError::Store(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<StoreError> for ImportError {
    fn from(e: StoreError) -> Self {
        ImportError::Store(e.to_string())
    }
}

/// What [`Importer::erase`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EraseReport {
    /// `Some(reason)` when the erase was refused; nothing was unlinked or
    /// appended.
    pub blocked: Option<String>,
    /// Entries recorded `erased` by this call.
    pub erased: Vec<u32>,
    /// Entries whose re-stat, content read, unlink or parent sync failed; they
    /// stay `cataloged`.
    pub failed: Vec<(u32, String)>,
    /// Entries whose source no longer matches its recorded identity; recorded
    /// `failed(erase_source_changed)`, not unlinked.
    pub refused: Vec<u32>,
}

/// Why a source file stayed on the device after an erase pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EraseNoticeKind {
    /// Fotella could not establish or complete a safe erase.
    CouldNotConfirm,
    /// The bytes were proved different from the imported bytes.
    SourceChanged,
}

/// One user-facing erase outcome. The interface increment can render this
/// without interpreting journal states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraseNotice {
    /// The manifest entry.
    pub entry: u32,
    /// The reason class.
    pub kind: EraseNoticeKind,
    /// The complete message for the interface.
    pub message: String,
}

impl EraseReport {
    /// Every entry that stayed on the source, split between an unconfirmed
    /// erase and bytes proved different from the imported copy.
    pub fn notices(&self) -> Vec<EraseNotice> {
        let mut notices = Vec::with_capacity(self.failed.len() + self.refused.len());
        notices.extend(self.failed.iter().map(|(entry, reason)| EraseNotice {
            entry: *entry,
            kind: EraseNoticeKind::CouldNotConfirm,
            message: format!(
                "entry {entry} was left on the source because its erase could not be confirmed: {reason}"
            ),
        }));
        notices.extend(self.refused.iter().map(|entry| EraseNotice {
            entry: *entry,
            kind: EraseNoticeKind::SourceChanged,
            message: format!(
                "entry {entry} differs from what was imported and was left on the source"
            ),
        }));
        notices.sort_by_key(|notice| notice.entry);
        notices
    }
}

/// What [`Importer::recover`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RecoverReport {
    /// Entries whose latest state was not settled when recovery reached them
    /// and which recovery drove forward or stopped.
    pub resumed: Vec<(ShootId, u32)>,
    /// `cataloged` entries whose source is gone on a shoot that may not
    /// erase; reported, nothing appended (contract section 3).
    pub source_missing: Vec<(ShootId, u32)>,
    /// Erase reports for shoots recovery erased.
    pub erased: Vec<(ShootId, EraseReport)>,
    /// Shoots with zero complete records: they never opened, and recovery
    /// retired their files.
    pub retired: Vec<ShootId>,
    /// Shoots recovery cancelled because the cancel flag was set.
    pub cancelled: Vec<ShootId>,
}

/// The import engine.
pub struct Importer {
    journal: ImportJournal,
    metadata: SidecarMetadata,
    index: CatalogIndex,
    library_db: PathBuf,
    verify: Box<dyn VerifyRead>,
    hook: Option<FaultHook>,
    cancel: Arc<AtomicBool>,
    detect_duplicates: bool,
}

/// The library photo whose bytes equal `source`, as `(photo id, path)`.
///
/// WI-16 duplicate check, the one the engine runs before it copies. It reads
/// no file unless the index has a row of the same size. A library row with no
/// recorded hash is hashed on demand and the hash is kept. The guided import
/// panel calls this to grey and uncheck the duplicates of a card.
pub fn find_duplicate(
    index: &CatalogIndex,
    source: &Path,
) -> Result<Option<(i64, PathBuf)>, String> {
    let size = fs::metadata(source)
        .map_err(|e| format!("{}: {e}", source.display()))?
        .len();
    if !index.has_rows_with_size(size).map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let hash = hash_file(source).map_err(|e| format!("{}: {e}", source.display()))?;
    index
        .find_duplicate_of(size, &hash)
        .map_err(|e| e.to_string())
}

/// A destination path for `name` in `dir` that nothing occupies.
///
/// WI-16: a same-name file with different bytes never collides. The first free
/// candidate of `name`, `stem-1.ext`, `stem-2.ext` and so on wins. A path in
/// `taken` (chosen earlier for the same plan) counts as occupied. The
/// extension keeps its case.
pub fn unique_destination(dir: &Path, name: &OsStr, taken: &BTreeSet<PathBuf>) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() && !taken.contains(&first) {
        return first;
    }
    let as_path = Path::new(name);
    let stem = as_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = as_path
        .extension()
        .map(|e| e.to_string_lossy().into_owned());
    (1u32..)
        .map(|n| match &ext {
            Some(e) => dir.join(format!("{stem}-{n}.{e}")),
            None => dir.join(format!("{stem}-{n}")),
        })
        .find(|p| !p.exists() && !taken.contains(p))
        .expect("an unbounded counter finds a free name")
}

/// Expand a destination pattern for one photo's capture date.
///
/// WI-16 change 3. `pattern` is a relative folder path with the tokens
/// `{YYYY}`, `{MM}`, `{DD}`, `{YYYY-MM}` and `{YYYY-MM-DD}`. The default
/// pattern is [`DEFAULT_DEST_PATTERN`]. `date` is `YYYY-MM-DD`. A pattern that is empty,
/// absolute, holds `..` or an unknown token is refused with a message.
pub fn resolve_dest_pattern(pattern: &str, date: &str) -> Result<PathBuf, String> {
    let parts: Vec<&str> = date.split('-').collect();
    let ok = parts.len() == 3
        && parts[0].len() == 4
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()));
    if !ok {
        return Err(format!("\"{date}\" is not a date; use YYYY-MM-DD"));
    }
    let (y, m, d) = (parts[0], parts[1], parts[2]);
    let mut out = pattern.to_string();
    for (token, value) in [
        ("{YYYY-MM-DD}", format!("{y}-{m}-{d}")),
        ("{YYYY-MM}", format!("{y}-{m}")),
        ("{YYYY}", y.to_string()),
        ("{MM}", m.to_string()),
        ("{DD}", d.to_string()),
    ] {
        out = out.replace(token, &value);
    }
    if out.contains('{') || out.contains('}') {
        return Err(format!("the pattern \"{pattern}\" has an unknown token"));
    }
    let path = PathBuf::from(&out);
    let clean = !out.trim().is_empty()
        && !out.contains('\\')
        && path.is_relative()
        && path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !clean {
        return Err(format!(
            "the pattern \"{pattern}\" must be a relative folder path with no \"..\""
        ));
    }
    Ok(path)
}

/// The default destination pattern of the guided import.
pub const DEFAULT_DEST_PATTERN: &str = "{YYYY}/{YYYY-MM-DD}";

/// Group the checked photos by destination folder.
///
/// WI-16 changes 2 and 3 as plain data for the panel. `photos` pairs each
/// source file with its capture date (`YYYY-MM-DD`) and whether the user
/// checked it. Unchecked photos are dropped. Each group is one
/// [`ImportPlan`] worth of sources with the folder `root_dir/<pattern>` they
/// go to, in first-seen order. Build the plans with `erase_requested` as the
/// user chose.
pub fn group_selection_by_destination(
    photos: &[(PathBuf, String, bool)],
    root_dir: &Path,
    pattern: &str,
) -> Result<Vec<(PathBuf, Vec<PathBuf>)>, String> {
    let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for (source, date, checked) in photos {
        if !checked {
            continue;
        }
        let dir = root_dir.join(resolve_dest_pattern(pattern, date)?);
        match groups.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, list)) => list.push(source.clone()),
            None => groups.push((dir, vec![source.clone()])),
        }
    }
    Ok(groups)
}

/// A reader that copies everything it reads into `dst` and counts it.
struct Tee<'a, R: Read> {
    src: R,
    dst: &'a mut File,
    n: u64,
}

impl<R: Read> Read for Tee<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.src.read(buf)?;
        self.dst.write_all(&buf[..n])?;
        self.n += n as u64;
        Ok(n)
    }
}

/// Map an I/O error onto a failure reason (contract section 6).
fn classify(e: &io::Error) -> FailReason {
    #[cfg(unix)]
    if e.raw_os_error() == Some(28) {
        return FailReason::DiskFull;
    }
    // ERROR_HANDLE_DISK_FULL (39) and ERROR_DISK_FULL (112).
    #[cfg(windows)]
    if matches!(e.raw_os_error(), Some(39) | Some(112)) {
        return FailReason::DiskFull;
    }
    if e.kind() == io::ErrorKind::StorageFull {
        return FailReason::DiskFull;
    }
    FailReason::Io
}

/// Map an index error onto a failure reason (contract section 6). The app has
/// no `rusqlite` dependency to name `ErrorCode::DiskFull` with, so the primary
/// result code is compared: the low byte of the extended code, 13 being
/// `SQLITE_FULL`.
fn classify_catalog(e: &CatalogError) -> FailReason {
    match e {
        CatalogError::Io { source, .. } | CatalogError::IoBare(source) => classify(source),
        CatalogError::Sqlite(e) if e.sqlite_error().map(|f| f.extended_code & 0xff) == Some(13) => {
            FailReason::DiskFull
        }
        _ => FailReason::Io,
    }
}

fn hex32(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn identity(st: &SourceStat) -> SourceIdentity {
    SourceIdentity {
        path: st.path.clone(),
        len: st.len,
        mtime_secs: st.mtime_secs,
        mtime_nanos: st.mtime_nanos,
        granularity: if st.two_second {
            MtimeGranularity::TwoSecond
        } else {
            MtimeGranularity::Fine
        },
        device: st.device,
    }
}

/// The index's mtime form (seconds since the epoch), as `CatalogIndex::upsert`
/// stores it.
fn unix_secs(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn quarantine_path(source: &Path, shoot: ShootId, entry: u32) -> Result<PathBuf, ImportError> {
    let name = source
        .file_name()
        .ok_or_else(|| ImportError::Store(format!("{} has no file name", source.display())))?;
    let mut quarantine = name.to_os_string();
    quarantine.push(format!(".fotella-erase-{shoot}-{entry}"));
    Ok(source.with_file_name(quarantine))
}

fn restore_quarantine(source: &Path, quarantine: &Path) -> io::Result<()> {
    rename_no_replace(quarantine, source)?;
    durable::sync_parent(source)
}

/// Erase has a stronger content proof available than the import-copy gate.
/// Keep the global identity comparison strict, while treating a remount's
/// device-only change as a request for that proof.
fn erase_source_match(recorded: &SourceIdentity, fresh: &SourceIdentity) -> SourceMatch {
    let compared = recorded.compare(fresh);
    if compared != SourceMatch::Changed
        || recorded.path != fresh.path
        || recorded.len != fresh.len
        || recorded.device == fresh.device
    {
        return compared;
    }
    let mut without_remount = fresh.clone();
    without_remount.device = recorded.device;
    match recorded.compare(&without_remount) {
        SourceMatch::Same | SourceMatch::NeedsContentCheck => SourceMatch::NeedsContentCheck,
        SourceMatch::Changed => SourceMatch::Changed,
    }
}

/// The outcome of one engine step: proceed to the next, or the entry stopped
/// (failed, or left for a later call).
type Flow = Result<bool, ImportError>;

enum EraseDestinationCheck {
    Verified(PathBuf),
    Refused(FailReason, String),
    Unconfirmed(String),
}

enum QuarantineCheck {
    Match,
    Changed,
    Unconfirmed(String),
}

impl Importer {
    /// An engine over `journal`, the sidecar store `metadata` and a second
    /// connection `index` to the same catalog database. Verification uses
    /// [`UncachedRead`].
    pub fn new(
        journal: ImportJournal,
        metadata: SidecarMetadata,
        index: CatalogIndex,
        library_db: impl AsRef<Path>,
    ) -> Self {
        Importer {
            journal,
            metadata,
            index,
            library_db: library_db.as_ref().to_path_buf(),
            verify: Box::new(UncachedRead),
            hook: None,
            cancel: Arc::default(),
            detect_duplicates: fotella_core::detect_duplicates_active(),
        }
    }

    /// Picasa's "Detect duplicates while importing" for this engine. On, a
    /// source whose bytes match a library photo is recorded as a duplicate and
    /// not copied. Off, it is copied under a free name. [`Importer::new`] reads
    /// the running process's choice ([`fotella_core::detect_duplicates_active`]).
    pub fn with_detect_duplicates(mut self, on: bool) -> Self {
        self.detect_duplicates = on;
        self
    }

    /// Replace the verification read (contract section 14 R2, ruling 7).
    pub fn with_verify(mut self, v: Box<dyn VerifyRead>) -> Self {
        self.verify = v;
        self
    }

    /// Share `flag` as this engine's cancel flag, so a caller that holds it
    /// (the window's Cancel button, through the library controller) can stop
    /// the shoot at the next boundary. See [`Importer::cancel_flag`].
    pub fn with_cancel_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.cancel = flag;
        self
    }

    /// Run under a fault script.
    pub fn with_fault_hook(mut self, hook: FaultHook) -> Self {
        self.hook = Some(hook);
        self
    }

    /// The one cancel path. Setting the flag cancels the shoot at the next
    /// boundary: before an entry, or before `stage`, `publish`, `verify_entry`
    /// or `catalog`. An entry whose `catalog` has begun finishes to
    /// `cataloged`, and an erase runs to its end.
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    /// The journal store.
    pub fn journal(&self) -> &ImportJournal {
        &self.journal
    }

    /// The sidecar metadata store.
    pub fn metadata(&self) -> &SidecarMetadata {
        &self.metadata
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Fire a checkpoint. A crash leaves through `Err`; a cancel raises the
    /// flag and the step runs. Anything else is handed to the call site.
    fn hit(&mut self, cp: Checkpoint) -> Result<Option<Fault>, ImportError> {
        let Some(hook) = self.hook.as_mut() else {
            return Ok(None);
        };
        match hook.hit(&cp) {
            Some(Fault::Crash) => Err(ImportError::Crashed(cp)),
            Some(Fault::Cancel) => {
                self.cancel.store(true, Ordering::SeqCst);
                Ok(None)
            }
            other => Ok(other),
        }
    }

    /// Fire a checkpoint, returning the error an `Io` fault asks the step to
    /// return in place of its work.
    fn io_at(&mut self, cp: Checkpoint) -> Result<Option<io::Error>, ImportError> {
        Ok(match self.hit(cp)? {
            Some(Fault::Io(kind)) => Some(io::Error::from(kind)),
            _ => None,
        })
    }

    /// Fire the checkpoint of a journal call: an `Io` fault is a store
    /// failure, as a real failed append would be.
    fn store_step(&mut self, cp: Checkpoint) -> Result<(), ImportError> {
        match self.io_at(cp.clone())? {
            Some(e) => Err(ImportError::Store(format!("{cp:?}: {e}"))),
            None => Ok(()),
        }
    }

    /// Best-effort removal of a staging file while the entry is failing. The
    /// entry's failure is what gets recorded, so a failed removal is ignored.
    fn discard_staging(&mut self, cp: Checkpoint, staging: &Path) -> Result<(), ImportError> {
        if self.io_at(cp)?.is_none() {
            let _ = fs::remove_file(staging);
        }
        Ok(())
    }

    fn fail(
        &mut self,
        shoot: ShootId,
        entry: u32,
        reason: FailReason,
        text: Option<String>,
    ) -> Flow {
        self.store_step(Checkpoint::FailedAppend { entry })?;
        self.journal.fail(shoot, entry, reason, text)?;
        Ok(false)
    }

    fn fail_io(&mut self, shoot: ShootId, entry: u32, what: &str, e: &io::Error) -> Flow {
        let reason = classify(e);
        self.fail(shoot, entry, reason, Some(format!("{what}: {e}")))
    }

    fn intent_of(
        &self,
        shoot: ShootId,
        entry: u32,
    ) -> Result<(SourceIdentity, PathBuf), ImportError> {
        self.journal
            .intent(shoot, entry)?
            .ok_or_else(|| ImportError::Store(format!("shoot {shoot} entry {entry} has no intent")))
    }

    fn latest(&self, shoot: ShootId, entry: u32) -> Result<StateDetail, ImportError> {
        self.journal
            .latest_detail(shoot, entry)?
            .ok_or_else(|| ImportError::Store(format!("shoot {shoot} entry {entry} is absent")))
    }

    /// The `staged` detail of an entry, the last one recorded.
    fn staged_of(&self, shoot: ShootId, entry: u32) -> Result<(u64, [u8; 32]), ImportError> {
        let records = self.journal.records(shoot)?;
        records
            .iter()
            .rev()
            .find_map(|r| match r {
                fotella_catalog::import::Record::State {
                    entry: e,
                    detail: StateDetail::Staged { len, blake3 },
                    ..
                } if *e == entry => Some((*len, *blake3)),
                _ => None,
            })
            .ok_or_else(|| {
                ImportError::Store(format!("shoot {shoot} entry {entry} was never staged"))
            })
    }

    fn staging_path(&self, shoot: ShootId, entry: u32) -> Result<PathBuf, ImportError> {
        let (_, dest) = self.intent_of(shoot, entry)?;
        let dir = dest
            .parent()
            .ok_or_else(|| ImportError::Store(format!("{} has no folder", dest.display())))?;
        Ok(dir.join(staging_name(shoot, entry)))
    }

    /// Import every source of `plan` (contract section 2). With the cancel
    /// flag set, the shoot is cancelled at the next boundary and this still
    /// returns `Ok(shoot)`.
    pub fn run(&mut self, plan: &ImportPlan) -> Result<ShootId, ImportError> {
        if !plan.dest_dir.starts_with(&plan.root_dir) {
            return Err(ImportError::Store(format!(
                "{} is not under the library root {}",
                plan.dest_dir.display(),
                plan.root_dir.display()
            )));
        }
        self.store_step(Checkpoint::ShootOpenAppend)?;
        let shoot = self
            .journal
            .begin_shoot(plan.root.clone(), plan.erase_requested)?;
        // Every intent is durable before the first byte of any entry.
        let mut chosen: BTreeSet<PathBuf> = BTreeSet::new();
        for (i, source) in plan.sources.iter().enumerate() {
            let entry = i as u32;
            let st = self
                .io_at(Checkpoint::SourceStatForIntent { entry })?
                .map_or_else(|| durable::stat_source(source), Err)
                .map_err(|e| {
                    ImportError::Store(format!("cannot stat {}: {e}", source.display()))
                })?;
            let name = source.file_name().ok_or_else(|| {
                ImportError::Store(format!("{} has no file name", source.display()))
            })?;
            let destination = unique_destination(&plan.dest_dir, name, &chosen);
            chosen.insert(destination.clone());
            self.store_step(Checkpoint::IntentAppend { entry })?;
            self.journal
                .add_intent(shoot, entry, identity(&st), destination)?;
        }
        self.store_step(Checkpoint::SealAppend)?;
        self.journal.seal(shoot, plan.sources.len() as u32)?;
        for i in 0..plan.sources.len() {
            if self.cancelled() {
                self.cancel(shoot)?;
                return Ok(shoot);
            }
            self.drive(shoot, i as u32, Some(&plan.root_dir))?;
        }
        if self.cancelled() {
            self.cancel(shoot)?;
        }
        Ok(shoot)
    }

    /// Cancel a shoot (contract section 2): remove the staging file of every
    /// entry in `intent`, `staged`, `published` or `verified`, then record
    /// `cancelled` for them. A published destination stays. A staging file
    /// that cannot be removed is a store error with nothing recorded, because
    /// a `cancelled` entry is terminal and nothing would clean it up later.
    pub fn cancel(&mut self, shoot: ShootId) -> Result<(), ImportError> {
        let view = self.journal.view(shoot)?;
        for (i, state) in view.entries.iter().enumerate() {
            let entry = i as u32;
            if !matches!(
                state,
                ImportState::Intent
                    | ImportState::Staged
                    | ImportState::Published
                    | ImportState::Verified
            ) {
                continue;
            }
            let staging = self.staging_path(shoot, entry)?;
            if exists(&staging) {
                self.io_at(Checkpoint::CancelStagingRemove { entry })?
                    .map_or_else(|| fs::remove_file(&staging), Err)
                    .map_err(|e| {
                        ImportError::Store(format!("cannot remove {}: {e}", staging.display()))
                    })?;
            }
        }
        self.store_step(Checkpoint::CancelAppend)?;
        self.journal.cancel(shoot)?;
        Ok(())
    }

    /// Drive one entry forward from its latest state (contract sections 2
    /// and 3). An `Err` is a crash or a journal store failure; filesystem
    /// failures are recorded as `failed` and return `Ok`. A raised cancel flag
    /// stops at the next boundary with nothing more done; the caller cancels.
    fn drive(
        &mut self,
        shoot: ShootId,
        entry: u32,
        root_dir: Option<&Path>,
    ) -> Result<(), ImportError> {
        let (_, dest) = self.intent_of(shoot, entry)?;
        let staging = self.staging_path(shoot, entry)?;
        let proceed = match self.latest(shoot, entry)? {
            StateDetail::Intent => {
                if exists(&staging) {
                    // Provably ours by its derived name.
                    let removed = self
                        .io_at(Checkpoint::StaleStagingRemove { entry })?
                        .map_or_else(|| fs::remove_file(&staging), Err);
                    if let Err(e) = removed {
                        self.fail_io(shoot, entry, "cannot remove staging file", &e)?;
                        return Ok(());
                    }
                }
                if !self.cancelled() && self.detect_duplicates {
                    if let Some((photo_id, _)) = self.duplicate_of_source(shoot, entry)? {
                        self.journal
                            .advance(shoot, entry, StateDetail::Duplicate { photo_id })?;
                        return Ok(());
                    }
                }
                if exists(&dest) {
                    // Not ours: `staged` precedes any rename.
                    self.fail(shoot, entry, FailReason::DestinationCollision, None)?;
                    return Ok(());
                }
                self.stage_then_publish(shoot, entry, None)?
            }
            StateDetail::Staged { len, blake3 } => {
                let staging_ok = exists(&staging) && {
                    let read = self
                        .io_at(Checkpoint::StagingRecheck { entry })?
                        .map_or_else(|| self.verify.len_and_blake3(&staging), Err);
                    matches!(read, Ok(r) if r == (len, blake3))
                };
                if staging_ok {
                    !self.cancelled() && self.publish(shoot, entry)?
                } else if !exists(&staging) && exists(&dest) {
                    let read = self
                        .io_at(Checkpoint::DestinationRecheck { entry })?
                        .map_or_else(|| self.verify.len_and_blake3(&dest), Err);
                    match read {
                        Ok(r) if r == (len, blake3) => {
                            !self.cancelled() && self.adopt_published(shoot, entry)?
                        }
                        _ => {
                            self.fail(shoot, entry, FailReason::DestinationCollision, None)?;
                            false
                        }
                    }
                } else {
                    if exists(&staging) {
                        let removed = self
                            .io_at(Checkpoint::MismatchStagingRemove { entry })?
                            .map_or_else(|| fs::remove_file(&staging), Err);
                        if let Err(e) = removed {
                            self.fail_io(shoot, entry, "cannot remove staging file", &e)?;
                            return Ok(());
                        }
                    }
                    self.stage_then_publish(shoot, entry, Some((len, blake3)))?
                }
            }
            StateDetail::Published { .. } => {
                if exists(&dest) {
                    let synced = self
                        .io_at(Checkpoint::RecoveryParentSync { entry })?
                        .map_or_else(|| durable::sync_parent(&dest), Err);
                    match synced {
                        Ok(()) => true,
                        Err(e) => {
                            self.fail_io(shoot, entry, "cannot sync destination folder", &e)?
                        }
                    }
                } else {
                    self.fail(
                        shoot,
                        entry,
                        FailReason::Io,
                        Some("the published destination is gone".into()),
                    )?
                }
            }
            StateDetail::Verified => {
                if !self.cancelled() {
                    self.catalog(shoot, entry, root_dir)?;
                }
                return Ok(());
            }
            _ => return Ok(()),
        };
        if proceed && !self.cancelled() && self.verify_entry(shoot, entry)? && !self.cancelled() {
            self.catalog(shoot, entry, root_dir)?;
        }
        Ok(())
    }

    /// The library row that already holds this entry's bytes, if any. A source
    /// that cannot be read is not a duplicate here: `stage` reports it.
    fn duplicate_of_source(
        &mut self,
        shoot: ShootId,
        entry: u32,
    ) -> Result<Option<(i64, PathBuf)>, ImportError> {
        let (source, _) = self.intent_of(shoot, entry)?;
        Ok(find_duplicate(&self.index, &source.path).unwrap_or(None))
    }

    /// The `stage` and `publish` steps with their cancel boundaries.
    fn stage_then_publish(
        &mut self,
        shoot: ShootId,
        entry: u32,
        expected: Option<(u64, [u8; 32])>,
    ) -> Flow {
        Ok(!self.cancelled()
            && self.stage(shoot, entry, expected)?
            && !self.cancelled()
            && self.publish(shoot, entry)?)
    }

    /// Check the source against its recorded identity, copy it into the
    /// staging file while hashing it, flush it, and append `staged`. A source
    /// that already differs is `failed(source_changed)` with no staging file.
    /// With `expected`, a result that differs from it is
    /// `failed(source_changed)` (contract section 3, recopy rule).
    fn stage(&mut self, shoot: ShootId, entry: u32, expected: Option<(u64, [u8; 32])>) -> Flow {
        let (source, _) = self.intent_of(shoot, entry)?;
        let staging = self.staging_path(shoot, entry)?;
        let st = self
            .io_at(Checkpoint::SourceStatBeforeCopy { entry })?
            .map_or_else(|| durable::stat_source(&source.path), Err);
        let st = match st {
            Ok(st) => st,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return self.fail(shoot, entry, FailReason::SourceMissing, None);
            }
            Err(e) => return self.fail_io(shoot, entry, "cannot stat source", &e),
        };
        // `NeedsContentCheck` proceeds: the staged hash and the verify step
        // settle it.
        if source.compare(&identity(&st)) == SourceMatch::Changed {
            return self.fail(shoot, entry, FailReason::SourceChanged, None);
        }
        let opened = self
            .io_at(Checkpoint::SourceOpen { entry })?
            .map_or_else(|| File::open(&source.path), Err);
        let mut src = match opened {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return self.fail(shoot, entry, FailReason::SourceMissing, None);
            }
            Err(e) => return self.fail_io(shoot, entry, "cannot open source", &e),
        };
        let created = self
            .io_at(Checkpoint::StagingCreate { entry })?
            .map_or_else(
                || {
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&staging)
                },
                Err,
            );
        let mut out = match created {
            Ok(f) => f,
            Err(e) => return self.fail_io(shoot, entry, "cannot create staging file", &e),
        };
        let copied = match self.hit(Checkpoint::StagingWrite { entry })? {
            Some(Fault::Io(kind)) => Err(io::Error::from(kind)),
            Some(Fault::PartialWrite(kind)) => {
                let half = source.len / 2;
                io::copy(&mut (&mut src).take(half), &mut out)
                    .and_then(|_| Err(io::Error::from(kind)))
            }
            _ => {
                let mut tee = Tee {
                    src,
                    dst: &mut out,
                    n: 0,
                };
                hash_reader(&mut tee).map(|h| (tee.n, h))
            }
        };
        let flushed = match copied {
            Ok(r) => self
                .io_at(Checkpoint::StagingFlush { entry })?
                .map_or_else(|| durable::flush_file(&out), Err)
                .map(|()| r),
            Err(e) => Err(e),
        };
        drop(out);
        let (len, hash) = match flushed {
            Ok(r) => r,
            Err(e) => {
                let discard = Checkpoint::StagingDiscardAfterCopyFailure { entry };
                self.discard_staging(discard, &staging)?;
                return self.fail_io(shoot, entry, "cannot copy to staging file", &e);
            }
        };
        // A ContentHash is always 64 hex characters.
        let blake3 = parse_hex32(hash.as_str())
            .ok_or_else(|| ImportError::Store(format!("bad hash text {}", hash.as_str())))?;
        let changed = len != source.len || expected.is_some_and(|x| x != (len, blake3));
        if changed {
            let discard = Checkpoint::StagingDiscardAfterChange { entry };
            self.discard_staging(discard, &staging)?;
            return self.fail(shoot, entry, FailReason::SourceChanged, None);
        }
        // The flush above precedes this append.
        self.store_step(Checkpoint::StagedAppend { entry })?;
        self.journal
            .advance(shoot, entry, StateDetail::Staged { len, blake3 })?;
        Ok(true)
    }

    /// Rename the staging file onto the destination with no overwrite, sync
    /// the parent, then append `published` (ruling 5: the file sync and the
    /// parent sync both precede the advance).
    fn publish(&mut self, shoot: ShootId, entry: u32) -> Flow {
        let (_, dest) = self.intent_of(shoot, entry)?;
        let staging = self.staging_path(shoot, entry)?;
        let renamed = self
            .io_at(Checkpoint::Rename { entry })?
            .map_or_else(|| rename_no_replace(&staging, &dest), Err);
        if let Err(e) = renamed {
            let discard = Checkpoint::StagingDiscardAfterRenameFailure { entry };
            self.discard_staging(discard, &staging)?;
            if e.kind() == io::ErrorKind::AlreadyExists {
                return self.fail(shoot, entry, FailReason::DestinationCollision, None);
            }
            return self.fail_io(shoot, entry, "cannot publish", &e);
        }
        self.adopt_published(shoot, entry)
    }

    /// Sync the destination's parent and append `published` with its file key.
    fn adopt_published(&mut self, shoot: ShootId, entry: u32) -> Flow {
        let (_, dest) = self.intent_of(shoot, entry)?;
        let synced = self
            .io_at(Checkpoint::DestParentSync { entry })?
            .map_or_else(|| durable::sync_parent(&dest), Err);
        if let Err(e) = synced {
            return self.fail_io(shoot, entry, "cannot sync destination folder", &e);
        }
        let key = self
            .io_at(Checkpoint::DestFileKey { entry })?
            .map_or_else(|| durable::file_key(&dest), Err);
        let file_key = match key {
            Ok(k) => k,
            Err(e) => return self.fail_io(shoot, entry, "cannot read file key", &e),
        };
        self.store_step(Checkpoint::PublishedAppend { entry })?;
        self.journal
            .advance(shoot, entry, StateDetail::Published { file_key })?;
        Ok(true)
    }

    /// Verify the destination through the seam and re-stat the source; append
    /// `verified`, or remove a mismatched destination by file key and fail.
    fn verify_entry(&mut self, shoot: ShootId, entry: u32) -> Flow {
        let (source, dest) = self.intent_of(shoot, entry)?;
        let (len, blake3) = self.staged_of(shoot, entry)?;
        let StateDetail::Published { file_key } = self.latest(shoot, entry)? else {
            return Err(ImportError::Store(format!(
                "shoot {shoot} entry {entry} is not published"
            )));
        };
        let read = self
            .io_at(Checkpoint::VerifyRead { entry })?
            .map_or_else(|| self.verify.len_and_blake3(&dest), Err);
        let read = match read {
            Ok(r) => r,
            Err(e) => return self.fail_io(shoot, entry, "cannot verify destination", &e),
        };
        if read != (len, blake3) {
            // Remove the destination only when it is provably ours. The
            // recorded reason stays `verify_mismatch` if any of this fails.
            let key = self
                .io_at(Checkpoint::MismatchKeyRead { entry })?
                .map_or_else(|| durable::file_key(&dest), Err);
            if matches!(key, Ok(k) if k == file_key) {
                let removed = self
                    .io_at(Checkpoint::MismatchDestRemove { entry })?
                    .map_or_else(|| fs::remove_file(&dest), Err);
                if removed.is_ok()
                    && self
                        .io_at(Checkpoint::MismatchParentSync { entry })?
                        .is_none()
                {
                    let _ = durable::sync_parent(&dest);
                }
            }
            return self.fail(shoot, entry, FailReason::VerifyMismatch, None);
        }
        let st = self
            .io_at(Checkpoint::SourceRestat { entry })?
            .map_or_else(|| durable::stat_source(&source.path), Err);
        let st = match st {
            Ok(st) => st,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return self.fail(shoot, entry, FailReason::SourceMissing, None);
            }
            Err(e) => return self.fail_io(shoot, entry, "cannot stat source", &e),
        };
        let same = match source.compare(&identity(&st)) {
            SourceMatch::Same => true,
            SourceMatch::Changed => false,
            SourceMatch::NeedsContentCheck => {
                let hashed = match self.io_at(Checkpoint::SourceContentCheck { entry })? {
                    Some(e) => Err(e.to_string()),
                    None => hash_file(&source.path).map_err(|e| e.to_string()),
                };
                matches!(hashed, Ok(h) if h.as_str() == hex32(&blake3))
            }
        };
        if !same {
            return self.fail(shoot, entry, FailReason::SourceChanged, None);
        }
        self.store_step(Checkpoint::VerifiedAppend { entry })?;
        self.journal.advance(shoot, entry, StateDetail::Verified)?;
        Ok(true)
    }

    /// Commit the destination to the catalog and append `cataloged`.
    ///
    /// The sidecar is published through [`SidecarMetadata::write`] with an
    /// empty [`DurableMetadata`]: that is the app's partial-update path, which
    /// re-reads the folder's `.fotella.ini` from disk, leaves every key as
    /// found and publishes it durably (temp file, fsync, rename, folder
    /// fsync), creating it when absent. It is idempotent, so recovery can
    /// repeat it. The projection onto the new row then goes through
    /// [`SidecarMetadata::project_all`], after the upsert, because `write`
    /// projects only rows that already exist.
    fn catalog(&mut self, shoot: ShootId, entry: u32, root_dir: Option<&Path>) -> Flow {
        let (_, dest) = self.intent_of(shoot, entry)?;
        let (len, blake3) = self.staged_of(shoot, entry)?;
        let sidecar = match self.io_at(Checkpoint::SidecarWrite { entry })? {
            Some(e) => Err((classify(&e), e.to_string())),
            None => self
                .metadata
                .write(&dest, &DurableMetadata::default())
                .map_err(|e| (FailReason::Io, e)),
        };
        if let Err((reason, text)) = sidecar {
            return self.fail(shoot, entry, reason, Some(text));
        }

        let id = match self.commit_row(entry, &dest, len, &blake3)? {
            Ok(id) => id,
            Err((reason, text)) => return self.fail(shoot, entry, reason, Some(text)),
        };
        let projected = match self.io_at(Checkpoint::Projection { entry })? {
            Some(e) => Err((classify(&e), e.to_string())),
            None => self
                .metadata
                .project_all(std::slice::from_ref(&dest))
                .map_err(|e| (FailReason::Io, e)),
        };
        match projected {
            Ok(r) if r.refused.is_empty() => {}
            Ok(r) => {
                let text = format!("projection refused: {:?}", r.refused);
                return self.fail(shoot, entry, FailReason::Io, Some(text));
            }
            Err((reason, text)) => return self.fail(shoot, entry, reason, Some(text)),
        }

        // Membership (contract section 17.9): the row is present under the
        // current path of an available persisted root, with its hash recorded.
        if let Some(e) = self.io_at(Checkpoint::MembershipWrite { entry })? {
            let what = "library membership is not committed";
            return self.fail_io(shoot, entry, what, &e);
        }
        let view = self.journal.view(shoot)?;
        let library = Library::beside(&self.library_db)
            .map_err(|e| ImportError::Store(format!("cannot read library membership: {e}")))?;
        let roots: Vec<_> = library
            .roots()
            .iter()
            .filter(|root| root.id == view.root)
            .collect();
        let root_available = roots.len() == 1
            && library.status(roots[0]) == RootStatus::Available
            && dest.starts_with(&roots[0].path);
        let member = root_available
            && self.index.id_for(&dest).ok().flatten() == Some(id)
            && root_dir.is_none_or(|r| dest.starts_with(r))
            && matches!(
                self.index.photo(&dest),
                Ok(Some(row)) if row.content_hash.as_deref() == Some(hex32(&blake3).as_str())
            );
        if !member {
            let text = "library membership is not committed".to_string();
            return self.fail(shoot, entry, FailReason::Io, Some(text));
        }
        self.store_step(Checkpoint::CatalogedAppend { entry })?;
        self.journal
            .advance(shoot, entry, StateDetail::Cataloged { photo_id: id })?;
        // Settled: this fronts nothing, so an `Io` fault here has nothing to
        // replace.
        self.io_at(Checkpoint::EntryCataloged { entry })?;
        Ok(true)
    }

    /// Upsert the destination's row and record its content hash, returning
    /// the row id. The hash is the module's own [`ContentHash`] of the
    /// destination, required to equal the staged BLAKE3. The outer error is a
    /// crash; the inner one is a failure of the step, with the reason and text
    /// for the entry to record.
    fn commit_row(
        &mut self,
        entry: u32,
        dest: &Path,
        len: u64,
        blake3: &[u8; 32],
    ) -> Result<Result<i64, (FailReason, String)>, ImportError> {
        let meta = match fs::metadata(dest) {
            Ok(m) => m,
            Err(e) => return Ok(Err((FailReason::Io, format!("{}: {e}", dest.display())))),
        };
        let modified = meta.modified().ok();
        let extension = dest
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if let Some(e) = self.io_at(Checkpoint::IndexUpsert { entry })? {
            return Ok(Err((classify(&e), e.to_string())));
        }
        let upserted = self.index.upsert(&ScannedPhoto {
            path: dest.to_path_buf(),
            size: meta.len(),
            modified,
            extension,
        });
        if let Err(e) = upserted {
            return Ok(Err((classify_catalog(&e), e.to_string())));
        }
        let id = match self.index.id_for(dest) {
            Ok(Some(id)) => id,
            Ok(None) => {
                return Ok(Err((
                    FailReason::Io,
                    format!("{} has no row after the upsert", dest.display()),
                )))
            }
            Err(e) => return Ok(Err((classify_catalog(&e), e.to_string()))),
        };
        // A read, so never `disk_full`.
        if let Some(e) = self.io_at(Checkpoint::Rehash { entry })? {
            return Ok(Err((FailReason::Io, e.to_string())));
        }
        let hash: ContentHash = match hash_file(dest) {
            Ok(h) => h,
            Err(e) => return Ok(Err((FailReason::Io, e.to_string()))),
        };
        if hash.as_str() != hex32(blake3) {
            return Ok(Err((
                FailReason::Io,
                format!("{} no longer hashes as staged", dest.display()),
            )));
        }
        if let Some(e) = self.io_at(Checkpoint::RecordHash { entry })? {
            return Ok(Err((classify(&e), e.to_string())));
        }
        match self
            .index
            .record_hash(id, &hash, len, modified.and_then(unix_secs))
        {
            Ok(true) => Ok(Ok(id)),
            Ok(false) => Ok(Err((
                FailReason::Io,
                format!("{}: the hash was not recorded", dest.display()),
            ))),
            Err(e) => Ok(Err((classify_catalog(&e), e.to_string()))),
        }
    }

    /// Erase the sources of a finished shoot (contract sections 2, 7 and 12).
    /// Refused, with nothing appended or unlinked, unless erase was requested
    /// and the shoot is eligible. Eligibility is checked once, here, and the
    /// pass continues over the other entries after a refusal.
    ///
    /// Each `cataloged` entry resolves and re-hashes its imported copy first.
    /// The source then moves to a deterministic same-folder quarantine name,
    /// where its identity and bytes are checked again before removal. A crash
    /// leaves the entry `cataloged`, and recovery can locate the quarantine.
    pub fn erase(&mut self, shoot: ShootId) -> Result<EraseReport, ImportError> {
        let view = self.journal.view(shoot)?;
        let mut report = EraseReport::default();
        if !view.erase_requested {
            report.blocked = Some("erase was not requested for this shoot".into());
            return Ok(report);
        }
        if !self.journal.erase_eligible(shoot)? {
            report.blocked = Some("the shoot is not erase-eligible".into());
            return Ok(report);
        }
        for (i, state) in view.entries.iter().enumerate() {
            let entry = i as u32;
            if *state != ImportState::Cataloged {
                continue;
            }
            let (source, stored_dest) = self.intent_of(shoot, entry)?;
            let quarantine = quarantine_path(&source.path, shoot, entry)?;
            match self.verify_erase_destination(shoot, entry, &stored_dest)? {
                EraseDestinationCheck::Verified(_resolved) => {}
                EraseDestinationCheck::Refused(reason, text) => {
                    if !exists(&source.path) && exists(&quarantine) {
                        if let Err(e) = restore_quarantine(&source.path, &quarantine) {
                            report.failed.push((
                                entry,
                                format!(
                                    "cannot restore {} to {}: {e}",
                                    quarantine.display(),
                                    source.path.display()
                                ),
                            ));
                            continue;
                        }
                    }
                    self.fail(shoot, entry, reason, Some(text))?;
                    report.refused.push(entry);
                    continue;
                }
                EraseDestinationCheck::Unconfirmed(text) => {
                    if !exists(&source.path) && exists(&quarantine) {
                        if let Err(e) = restore_quarantine(&source.path, &quarantine) {
                            report.failed.push((
                                entry,
                                format!(
                                    "{text}. Cannot restore {} to {}: {e}",
                                    quarantine.display(),
                                    source.path.display()
                                ),
                            ));
                            continue;
                        }
                    }
                    report.failed.push((entry, text));
                    continue;
                }
            }

            let quarantined = if exists(&quarantine) {
                true
            } else {
                let restat = self
                    .io_at(Checkpoint::EraseSourceRestat { entry })?
                    .map_or_else(|| durable::stat_source(&source.path), Err);
                match restat {
                    Ok(st) => {
                        let same = match erase_source_match(&source, &identity(&st)) {
                            SourceMatch::Same => true,
                            SourceMatch::Changed => false,
                            SourceMatch::NeedsContentCheck => {
                                match self.erase_content_matches(shoot, entry, &source.path)? {
                                    Ok(same) => same,
                                    Err(text) => {
                                        report.failed.push((entry, text));
                                        continue;
                                    }
                                }
                            }
                        };
                        if !same {
                            let text = format!(
                                "{} no longer matches its recorded identity",
                                source.path.display()
                            );
                            let reason = FailReason::EraseSourceChanged;
                            self.fail(shoot, entry, reason, Some(text))?;
                            report.refused.push(entry);
                            continue;
                        }
                        let moved = self
                            .io_at(Checkpoint::SourceQuarantine { entry })?
                            .map_or_else(|| rename_no_replace(&source.path, &quarantine), Err);
                        if let Err(e) = moved {
                            report.failed.push((
                                entry,
                                format!(
                                    "cannot quarantine {} as {}: {e}",
                                    source.path.display(),
                                    quarantine.display()
                                ),
                            ));
                            continue;
                        }
                        true
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                    Err(e) => {
                        report
                            .failed
                            .push((entry, format!("cannot stat source: {e}")));
                        continue;
                    }
                }
            };

            if quarantined {
                match self.verify_quarantined_source(shoot, entry, &source, &quarantine)? {
                    QuarantineCheck::Match => {}
                    QuarantineCheck::Changed => {
                        if let Err(e) = restore_quarantine(&source.path, &quarantine) {
                            report.failed.push((
                                entry,
                                format!(
                                    "quarantined source changed and cannot be restored from {} to {}: {e}",
                                    quarantine.display(),
                                    source.path.display()
                                ),
                            ));
                            continue;
                        }
                        let text = format!(
                            "{} no longer matches its recorded identity or staged hash",
                            source.path.display()
                        );
                        self.fail(shoot, entry, FailReason::EraseSourceChanged, Some(text))?;
                        report.refused.push(entry);
                        continue;
                    }
                    QuarantineCheck::Unconfirmed(text) => {
                        if let Err(e) = restore_quarantine(&source.path, &quarantine) {
                            report.failed.push((
                                entry,
                                format!(
                                    "{text}. Cannot restore {} to {}: {e}",
                                    quarantine.display(),
                                    source.path.display()
                                ),
                            ));
                            continue;
                        }
                        report.failed.push((entry, text));
                        continue;
                    }
                }
                let unlinked = self
                    .io_at(Checkpoint::SourceUnlink { entry })?
                    .map_or_else(|| fs::remove_file(&quarantine), Err);
                match unlinked {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        report.failed.push((
                            entry,
                            format!("cannot unlink {}: {e}", quarantine.display()),
                        ));
                        continue;
                    }
                }
            }
            let synced = self
                .io_at(Checkpoint::SourceParentSync { entry })?
                .map_or_else(|| durable::sync_parent(&source.path), Err);
            if let Err(e) = synced {
                report
                    .failed
                    .push((entry, format!("cannot sync source folder: {e}")));
                continue;
            }
            self.store_step(Checkpoint::ErasedAppend { entry })?;
            self.journal.advance(shoot, entry, StateDetail::Erased)?;
            // Settled: this fronts nothing, so an `Io` fault here has nothing
            // to replace.
            self.io_at(Checkpoint::EntryErased { entry })?;
            report.erased.push(entry);
        }
        Ok(report)
    }

    fn verify_erase_destination(
        &mut self,
        shoot: ShootId,
        entry: u32,
        stored_dest: &Path,
    ) -> Result<EraseDestinationCheck, ImportError> {
        let (recorded_len, blake3) = self.staged_of(shoot, entry)?;
        let expected = ContentHash::parse(&hex32(&blake3)).ok_or_else(|| {
            ImportError::Store(format!(
                "shoot {shoot} entry {entry} has an invalid staged hash"
            ))
        })?;
        let resolved = match self.index.has_photo_with_hash(&expected) {
            Ok(Some(path)) => path,
            Ok(None) => stored_dest.to_path_buf(),
            Err(e) => {
                return Ok(EraseDestinationCheck::Unconfirmed(format!(
                    "cannot query the catalog for the staged hash: {e}"
                )))
            }
        };
        let metadata = self
            .io_at(Checkpoint::EraseDestinationStat { entry })?
            .map_or_else(|| fs::metadata(&resolved), Err);
        let metadata = match metadata {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(EraseDestinationCheck::Refused(
                    FailReason::EraseDestinationMissing,
                    format!("{} is missing", resolved.display()),
                ))
            }
            Err(e) => {
                return Ok(EraseDestinationCheck::Unconfirmed(format!(
                    "cannot stat erase destination {}: {e}",
                    resolved.display()
                )))
            }
        };
        if !metadata.is_file() {
            return Ok(EraseDestinationCheck::Refused(
                FailReason::EraseDestinationChanged,
                format!("{} is not a regular file", resolved.display()),
            ));
        }
        if metadata.len() != recorded_len {
            return Ok(EraseDestinationCheck::Refused(
                FailReason::EraseDestinationChanged,
                format!(
                    "{} has size {}, expected {recorded_len}",
                    resolved.display(),
                    metadata.len()
                ),
            ));
        }
        let hash = match self.io_at(Checkpoint::EraseDestinationContentCheck { entry })? {
            Some(e) => Err(e.to_string()),
            None => hash_file(&resolved).map_err(|e| e.to_string()),
        };
        let hash = match hash {
            Ok(hash) => hash,
            Err(e) => {
                return Ok(EraseDestinationCheck::Unconfirmed(format!(
                    "cannot read erase destination {}: {e}",
                    resolved.display()
                )))
            }
        };
        if hash != expected {
            return Ok(EraseDestinationCheck::Refused(
                FailReason::EraseDestinationChanged,
                format!("{} does not match the staged hash", resolved.display()),
            ));
        }
        Ok(EraseDestinationCheck::Verified(resolved))
    }

    /// Whether a source's BLAKE3 equals the entry's staged hash. The outer
    /// error is a crash; the inner one is an inability to tell, with the text
    /// to report, and is never treated as a match.
    fn erase_content_matches(
        &mut self,
        shoot: ShootId,
        entry: u32,
        path: &Path,
    ) -> Result<Result<bool, String>, ImportError> {
        let Ok((_, blake3)) = self.staged_of(shoot, entry) else {
            return Ok(Err("no staged record to compare the source with".into()));
        };
        let hashed = match self.io_at(Checkpoint::EraseContentCheck { entry })? {
            Some(e) => Err(e.to_string()),
            None => hash_file(path).map_err(|e| e.to_string()),
        };
        Ok(match hashed {
            Ok(h) => Ok(h.as_str() == hex32(&blake3)),
            Err(e) => Err(format!("cannot read source: {e}")),
        })
    }

    fn verify_quarantined_source(
        &mut self,
        shoot: ShootId,
        entry: u32,
        source: &SourceIdentity,
        quarantine: &Path,
    ) -> Result<QuarantineCheck, ImportError> {
        let restat = self
            .io_at(Checkpoint::QuarantineSourceRestat { entry })?
            .map_or_else(|| durable::stat_source(quarantine), Err);
        let st = match restat {
            Ok(st) => st,
            Err(e) => {
                return Ok(QuarantineCheck::Unconfirmed(format!(
                    "cannot stat quarantined source {}: {e}",
                    quarantine.display()
                )))
            }
        };
        let mut fresh = identity(&st);
        fresh.path = source.path.clone();
        let identity_matches = erase_source_match(source, &fresh) != SourceMatch::Changed;
        let (_, blake3) = self.staged_of(shoot, entry)?;
        let hashed = match self.io_at(Checkpoint::QuarantineContentCheck { entry })? {
            Some(e) => Err(e.to_string()),
            None => hash_file(quarantine).map_err(|e| e.to_string()),
        };
        match hashed {
            Ok(hash) if identity_matches && hash.as_str() == hex32(&blake3) => {
                Ok(QuarantineCheck::Match)
            }
            Ok(_) => Ok(QuarantineCheck::Changed),
            Err(e) => Ok(QuarantineCheck::Unconfirmed(format!(
                "cannot read quarantined source {}: {e}",
                quarantine.display()
            ))),
        }
    }

    /// Recover every shoot in the journal (contract section 3). Converges: a
    /// second call over its own result appends nothing and changes no file.
    ///
    /// A shoot file with zero complete records never opened, so it is retired.
    /// With the cancel flag set, each shoot with an unsettled entry is
    /// cancelled and the flag stays set, and no erase is started.
    pub fn recover(&mut self) -> Result<RecoverReport, ImportError> {
        let mut report = RecoverReport::default();
        for shoot in self.journal.shoots() {
            if self.journal.records(shoot)?.is_empty() {
                self.store_step(Checkpoint::ZeroRecordRetire)?;
                self.journal.retire(shoot)?;
                report.retired.push(shoot);
                continue;
            }
            let view = self.journal.view(shoot)?;
            let mut cancelled = false;
            for (i, state) in view.entries.iter().enumerate() {
                let entry = i as u32;
                if matches!(
                    state,
                    ImportState::Intent
                        | ImportState::Staged
                        | ImportState::Published
                        | ImportState::Verified
                ) {
                    if self.cancelled() {
                        cancelled = true;
                        break;
                    }
                    self.drive(shoot, entry, None)?;
                    report.resumed.push((shoot, entry));
                }
            }
            // A boundary inside the last `drive` may have stopped its entry.
            let pending = self.journal.view(shoot)?.entries.iter().any(|s| {
                matches!(
                    s,
                    ImportState::Intent
                        | ImportState::Staged
                        | ImportState::Published
                        | ImportState::Verified
                )
            });
            if cancelled || (self.cancelled() && pending) {
                self.cancel(shoot)?;
                report.cancelled.push(shoot);
                continue;
            }
            let view = self.journal.view(shoot)?;
            let may_erase =
                view.erase_requested && !self.cancelled() && self.journal.erase_eligible(shoot)?;
            let any_cataloged = view.entries.contains(&ImportState::Cataloged);
            if may_erase && any_cataloged {
                let r = self.erase(shoot)?;
                report.erased.push((shoot, r));
            } else if any_cataloged {
                for (i, state) in view.entries.iter().enumerate() {
                    let entry = i as u32;
                    if *state != ImportState::Cataloged {
                        continue;
                    }
                    let (source, _) = self.intent_of(shoot, entry)?;
                    let quarantine = quarantine_path(&source.path, shoot, entry)?;
                    if !exists(&source.path) && exists(&quarantine) {
                        restore_quarantine(&source.path, &quarantine).map_err(|e| {
                            ImportError::Store(format!(
                                "cannot restore {} to {}: {e}",
                                quarantine.display(),
                                source.path.display()
                            ))
                        })?;
                    }
                    if !exists(&source.path) {
                        report.source_missing.push((shoot, entry));
                    }
                }
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod wi16_tests {
    use super::*;

    #[test]
    fn dest_pattern_expands_tokens_and_refuses_bad_ones() {
        let ok = resolve_dest_pattern(DEFAULT_DEST_PATTERN, "2026-11-03").unwrap();
        assert_eq!(ok, PathBuf::from("2026/2026-11-03"));
        let mixed = resolve_dest_pattern("{YYYY}/{MM}/{DD} trip", "2026-01-09").unwrap();
        assert_eq!(mixed, PathBuf::from("2026/01/09 trip"));
        for bad in ["", "/abs/{YYYY}", "../{YYYY}", "{YEAR}", "a\\b"] {
            assert!(resolve_dest_pattern(bad, "2026-11-03").is_err(), "{bad}");
        }
        assert!(resolve_dest_pattern("{YYYY}", "03/11/2026").is_err());
    }

    #[test]
    fn selection_groups_checked_photos_by_folder() {
        let photos = vec![
            (PathBuf::from("/c/a.jpg"), "2026-11-03".to_string(), true),
            (PathBuf::from("/c/b.jpg"), "2026-11-03".to_string(), false),
            (PathBuf::from("/c/c.jpg"), "2026-11-04".to_string(), true),
            (PathBuf::from("/c/d.jpg"), "2026-11-03".to_string(), true),
        ];
        let groups =
            group_selection_by_destination(&photos, Path::new("/lib"), "{YYYY-MM-DD}").unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, PathBuf::from("/lib/2026-11-03"));
        assert_eq!(groups[0].1.len(), 2);
        assert_eq!(groups[1].1, vec![PathBuf::from("/c/c.jpg")]);
    }

    #[test]
    fn unique_destination_counts_up_and_honours_taken() {
        let dir = std::env::temp_dir().join(format!("fotella-uniq-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.JPG"), b"x").unwrap();
        let mut taken = BTreeSet::new();
        let one = unique_destination(&dir, OsStr::new("a.JPG"), &taken);
        assert_eq!(one, dir.join("a-1.JPG"));
        taken.insert(one);
        assert_eq!(
            unique_destination(&dir, OsStr::new("a.JPG"), &taken),
            dir.join("a-2.JPG")
        );
        assert_eq!(
            unique_destination(&dir, OsStr::new("new.jpg"), &taken),
            dir.join("new.jpg")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
