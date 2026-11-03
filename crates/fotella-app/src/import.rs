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
//! - Duplicate detection (`intent -> duplicate`, `staged -> duplicate`) is
//!   deferred: this engine never records `duplicate`.
//! - Library root persistence is P3-I3, so library membership is committed as
//!   the index row being present for the destination, its path under the
//!   plan's root directory, and its content hash recorded. Recovery has no
//!   plan, so it checks the row and the hash only.
//! - The observer passed to [`Importer::with_observer`] is an observation
//!   seam. It returns `()` and cannot inject a fault; crash injection and the
//!   fault matrix are P3-I2.
//!
//! The engine owns two connections to the catalog database, as `main.rs`
//! does: a [`CatalogIndex`] for the upsert and `record_hash`, and the
//! [`SidecarMetadata`] store for the sidecar publish and the projection.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_catalog::import::{
    staging_name, FailReason, ImportState, MtimeGranularity, ShootId, SourceIdentity, SourceMatch,
    StateDetail,
};
use fotella_catalog::{hash_file, hash_reader, CatalogIndex, ImportJournal, RootId, ScannedPhoto};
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

/// One observable step of the engine, emitted after the work it names is
/// done. A `...Durable` step is emitted after the journal append that records
/// it was synced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The entry's `Intent` record is durable.
    IntentDurable {
        /// The entry.
        entry: u32,
    },
    /// The `Sealed` record is durable.
    Sealed,
    /// The staging file was flushed with `flush_file` and then the `staged`
    /// record was appended and synced (emitted after both).
    StagingFlushed {
        /// The entry.
        entry: u32,
    },
    /// `rename_no_replace(staging, destination)` succeeded.
    Renamed {
        /// The entry.
        entry: u32,
    },
    /// The destination's parent directory was synced.
    ParentSynced {
        /// The entry.
        entry: u32,
    },
    /// The `published` record is durable.
    PublishedDurable {
        /// The entry.
        entry: u32,
    },
    /// The verification read through the [`VerifyRead`] seam returned.
    VerifyRead {
        /// The entry.
        entry: u32,
    },
    /// The `verified` record is durable.
    VerifiedDurable {
        /// The entry.
        entry: u32,
    },
    /// The destination folder's sidecar was published.
    SidecarPublished {
        /// The entry.
        entry: u32,
    },
    /// The index row and its content hash were committed and projected.
    IndexCommitted {
        /// The entry.
        entry: u32,
    },
    /// Library membership was checked as committed.
    MembershipCommitted {
        /// The entry.
        entry: u32,
    },
    /// The `cataloged` record is durable.
    CatalogedDurable {
        /// The entry.
        entry: u32,
    },
    /// The source file was unlinked.
    SourceUnlinked {
        /// The entry.
        entry: u32,
    },
    /// The source's parent directory was synced after the unlink.
    SourceParentSynced {
        /// The entry.
        entry: u32,
    },
    /// The `erased` record is durable.
    ErasedDurable {
        /// The entry.
        entry: u32,
    },
    /// A destination proven ours by its file key was removed and its parent
    /// synced.
    DestinationRemoved {
        /// The entry.
        entry: u32,
    },
    /// The `failed` record is durable.
    FailedDurable {
        /// The entry.
        entry: u32,
        /// Why.
        reason: FailReason,
    },
}

/// What [`Importer::erase`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EraseReport {
    /// `Some(reason)` when the erase was refused; nothing was unlinked or
    /// appended.
    pub blocked: Option<String>,
    /// Entries recorded `erased` by this call.
    pub erased: Vec<u32>,
    /// Entries whose unlink or parent sync failed; they stay `cataloged`.
    pub failed: Vec<(u32, String)>,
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
}

type Observer = Box<dyn FnMut(Step) + Send>;

/// The import engine.
pub struct Importer {
    journal: ImportJournal,
    metadata: SidecarMetadata,
    index: CatalogIndex,
    verify: Box<dyn VerifyRead>,
    observer: Option<Observer>,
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

/// The outcome of one engine step: proceed to the next, or the entry stopped
/// (failed, or left for a later call).
type Flow = Result<bool, String>;

impl Importer {
    /// An engine over `journal`, the sidecar store `metadata` and a second
    /// connection `index` to the same catalog database. Verification uses
    /// [`UncachedRead`].
    pub fn new(journal: ImportJournal, metadata: SidecarMetadata, index: CatalogIndex) -> Self {
        Importer {
            journal,
            metadata,
            index,
            verify: Box::new(UncachedRead),
            observer: None,
        }
    }

    /// Replace the verification read (contract section 14 R2, ruling 7).
    pub fn with_verify(mut self, v: Box<dyn VerifyRead>) -> Self {
        self.verify = v;
        self
    }

    /// Observe every [`Step`]. Observation only: the callback returns `()`.
    pub fn with_observer(mut self, f: Box<dyn FnMut(Step) + Send>) -> Self {
        self.observer = Some(f);
        self
    }

    /// The journal store.
    pub fn journal(&self) -> &ImportJournal {
        &self.journal
    }

    /// The sidecar metadata store.
    pub fn metadata(&self) -> &SidecarMetadata {
        &self.metadata
    }

    fn emit(&mut self, step: Step) {
        if let Some(f) = self.observer.as_mut() {
            f(step);
        }
    }

    fn fail(
        &mut self,
        shoot: ShootId,
        entry: u32,
        reason: FailReason,
        text: Option<String>,
    ) -> Flow {
        self.journal
            .fail(shoot, entry, reason, text)
            .map_err(|e| e.to_string())?;
        self.emit(Step::FailedDurable { entry, reason });
        Ok(false)
    }

    fn fail_io(&mut self, shoot: ShootId, entry: u32, what: &str, e: &io::Error) -> Flow {
        let reason = classify(e);
        self.fail(shoot, entry, reason, Some(format!("{what}: {e}")))
    }

    fn intent_of(&self, shoot: ShootId, entry: u32) -> Result<(SourceIdentity, PathBuf), String> {
        self.journal
            .intent(shoot, entry)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("shoot {shoot} entry {entry} has no intent"))
    }

    fn latest(&self, shoot: ShootId, entry: u32) -> Result<StateDetail, String> {
        self.journal
            .latest_detail(shoot, entry)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("shoot {shoot} entry {entry} is absent"))
    }

    /// The `staged` detail of an entry, the last one recorded.
    fn staged_of(&self, shoot: ShootId, entry: u32) -> Result<(u64, [u8; 32]), String> {
        let records = self.journal.records(shoot).map_err(|e| e.to_string())?;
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
            .ok_or_else(|| format!("shoot {shoot} entry {entry} was never staged"))
    }

    fn staging_path(&self, shoot: ShootId, entry: u32) -> Result<PathBuf, String> {
        let (_, dest) = self.intent_of(shoot, entry)?;
        let dir = dest
            .parent()
            .ok_or_else(|| format!("{} has no folder", dest.display()))?;
        Ok(dir.join(staging_name(shoot, entry)))
    }

    /// Import every source of `plan` (contract section 2).
    pub fn run(&mut self, plan: &ImportPlan) -> Result<ShootId, String> {
        if !plan.dest_dir.starts_with(&plan.root_dir) {
            return Err(format!(
                "{} is not under the library root {}",
                plan.dest_dir.display(),
                plan.root_dir.display()
            ));
        }
        let shoot = self
            .journal
            .begin_shoot(plan.root.clone(), plan.erase_requested)
            .map_err(|e| e.to_string())?;
        // Every intent is durable before the first byte of any entry.
        for (i, source) in plan.sources.iter().enumerate() {
            let entry = i as u32;
            let st = durable::stat_source(source)
                .map_err(|e| format!("cannot stat {}: {e}", source.display()))?;
            let name = source
                .file_name()
                .ok_or_else(|| format!("{} has no file name", source.display()))?;
            let destination = plan.dest_dir.join(name);
            self.journal
                .add_intent(shoot, entry, identity(&st), destination)
                .map_err(|e| e.to_string())?;
            self.emit(Step::IntentDurable { entry });
        }
        self.journal
            .seal(shoot, plan.sources.len() as u32)
            .map_err(|e| e.to_string())?;
        self.emit(Step::Sealed);
        for i in 0..plan.sources.len() {
            self.drive(shoot, i as u32, Some(&plan.root_dir))?;
        }
        Ok(shoot)
    }

    /// Drive one entry forward from its latest state (contract sections 2
    /// and 3). An `Err` is a journal store failure; filesystem failures are
    /// recorded as `failed` and return `Ok`.
    fn drive(&mut self, shoot: ShootId, entry: u32, root_dir: Option<&Path>) -> Result<(), String> {
        let (_, dest) = self.intent_of(shoot, entry)?;
        let staging = self.staging_path(shoot, entry)?;
        let proceed = match self.latest(shoot, entry)? {
            StateDetail::Intent => {
                if exists(&staging) {
                    // Provably ours by its derived name.
                    if let Err(e) = fs::remove_file(&staging) {
                        self.fail_io(shoot, entry, "cannot remove staging file", &e)?;
                        return Ok(());
                    }
                }
                if exists(&dest) {
                    // Not ours: `staged` precedes any rename.
                    self.fail(shoot, entry, FailReason::DestinationCollision, None)?;
                    return Ok(());
                }
                self.stage(shoot, entry, None)? && self.publish(shoot, entry)?
            }
            StateDetail::Staged { len, blake3 } => {
                let staging_ok = exists(&staging)
                    && matches!(self.verify.len_and_blake3(&staging), Ok(r) if r == (len, blake3));
                if staging_ok {
                    self.publish(shoot, entry)?
                } else if !exists(&staging) && exists(&dest) {
                    match self.verify.len_and_blake3(&dest) {
                        Ok(r) if r == (len, blake3) => self.adopt_published(shoot, entry)?,
                        _ => {
                            self.fail(shoot, entry, FailReason::DestinationCollision, None)?;
                            false
                        }
                    }
                } else {
                    if exists(&staging) {
                        if let Err(e) = fs::remove_file(&staging) {
                            self.fail_io(shoot, entry, "cannot remove staging file", &e)?;
                            return Ok(());
                        }
                    }
                    self.stage(shoot, entry, Some((len, blake3)))? && self.publish(shoot, entry)?
                }
            }
            StateDetail::Published { .. } => {
                if exists(&dest) {
                    match durable::sync_parent(&dest) {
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
                self.catalog(shoot, entry, root_dir)?;
                return Ok(());
            }
            _ => return Ok(()),
        };
        if proceed && self.verify_entry(shoot, entry)? {
            self.catalog(shoot, entry, root_dir)?;
        }
        Ok(())
    }

    /// Copy the source into the staging file while hashing it, flush it, and
    /// append `staged`. With `expected`, a result that differs from it is
    /// `failed(source_changed)` (contract section 3, recopy rule).
    fn stage(&mut self, shoot: ShootId, entry: u32, expected: Option<(u64, [u8; 32])>) -> Flow {
        let (source, _) = self.intent_of(shoot, entry)?;
        let staging = self.staging_path(shoot, entry)?;
        let src = match File::open(&source.path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return self.fail(shoot, entry, FailReason::SourceMissing, None);
            }
            Err(e) => return self.fail_io(shoot, entry, "cannot open source", &e),
        };
        let mut out = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging)
        {
            Ok(f) => f,
            Err(e) => return self.fail_io(shoot, entry, "cannot create staging file", &e),
        };
        let copied = {
            let mut tee = Tee {
                src,
                dst: &mut out,
                n: 0,
            };
            hash_reader(&mut tee).map(|h| (tee.n, h))
        };
        let flushed = copied.and_then(|r| durable::flush_file(&out).map(|()| r));
        drop(out);
        let (len, hash) = match flushed {
            Ok(r) => r,
            Err(e) => {
                let _ = fs::remove_file(&staging);
                return self.fail_io(shoot, entry, "cannot copy to staging file", &e);
            }
        };
        let Some(blake3) = parse_hex32(hash.as_str()) else {
            let _ = fs::remove_file(&staging);
            return self.fail(shoot, entry, FailReason::Io, Some("bad hash text".into()));
        };
        let changed = len != source.len || expected.is_some_and(|x| x != (len, blake3));
        if changed {
            let _ = fs::remove_file(&staging);
            return self.fail(shoot, entry, FailReason::SourceChanged, None);
        }
        // The flush above precedes this append; StagingFlushed follows both.
        self.journal
            .advance(shoot, entry, StateDetail::Staged { len, blake3 })
            .map_err(|e| e.to_string())?;
        self.emit(Step::StagingFlushed { entry });
        Ok(true)
    }

    /// Rename the staging file onto the destination with no overwrite, sync
    /// the parent, then append `published` (ruling 5: the file sync and the
    /// parent sync both precede the advance).
    fn publish(&mut self, shoot: ShootId, entry: u32) -> Flow {
        let (_, dest) = self.intent_of(shoot, entry)?;
        let staging = self.staging_path(shoot, entry)?;
        if let Err(e) = rename_no_replace(&staging, &dest) {
            let _ = fs::remove_file(&staging);
            if e.kind() == io::ErrorKind::AlreadyExists {
                return self.fail(shoot, entry, FailReason::DestinationCollision, None);
            }
            return self.fail_io(shoot, entry, "cannot publish", &e);
        }
        self.emit(Step::Renamed { entry });
        self.adopt_published(shoot, entry)
    }

    /// Sync the destination's parent and append `published` with its file key.
    fn adopt_published(&mut self, shoot: ShootId, entry: u32) -> Flow {
        let (_, dest) = self.intent_of(shoot, entry)?;
        if let Err(e) = durable::sync_parent(&dest) {
            return self.fail_io(shoot, entry, "cannot sync destination folder", &e);
        }
        self.emit(Step::ParentSynced { entry });
        let file_key = match durable::file_key(&dest) {
            Ok(k) => k,
            Err(e) => return self.fail_io(shoot, entry, "cannot read file key", &e),
        };
        self.journal
            .advance(shoot, entry, StateDetail::Published { file_key })
            .map_err(|e| e.to_string())?;
        self.emit(Step::PublishedDurable { entry });
        Ok(true)
    }

    /// Verify the destination through the seam and re-stat the source; append
    /// `verified`, or remove a mismatched destination by file key and fail.
    fn verify_entry(&mut self, shoot: ShootId, entry: u32) -> Flow {
        let (source, dest) = self.intent_of(shoot, entry)?;
        let (len, blake3) = self.staged_of(shoot, entry)?;
        let StateDetail::Published { file_key } = self.latest(shoot, entry)? else {
            return Err(format!("shoot {shoot} entry {entry} is not published"));
        };
        let read = self.verify.len_and_blake3(&dest);
        self.emit(Step::VerifyRead { entry });
        let read = match read {
            Ok(r) => r,
            Err(e) => return self.fail_io(shoot, entry, "cannot verify destination", &e),
        };
        if read != (len, blake3) {
            // Remove the destination only when it is provably ours.
            if matches!(durable::file_key(&dest), Ok(k) if k == file_key)
                && fs::remove_file(&dest).is_ok()
            {
                let _ = durable::sync_parent(&dest);
                self.emit(Step::DestinationRemoved { entry });
            }
            return self.fail(shoot, entry, FailReason::VerifyMismatch, None);
        }
        let st = match durable::stat_source(&source.path) {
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
                matches!(hash_file(&source.path), Ok(h) if h.as_str() == hex32(&blake3))
            }
        };
        if !same {
            return self.fail(shoot, entry, FailReason::SourceChanged, None);
        }
        self.journal
            .advance(shoot, entry, StateDetail::Verified)
            .map_err(|e| e.to_string())?;
        self.emit(Step::VerifiedDurable { entry });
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
        if let Err(e) = self.metadata.write(&dest, &DurableMetadata::default()) {
            return self.fail(shoot, entry, FailReason::Io, Some(e));
        }
        self.emit(Step::SidecarPublished { entry });

        let committed = self.commit_row(&dest, len, &blake3);
        let id = match committed {
            Ok(id) => id,
            Err(e) => return self.fail(shoot, entry, FailReason::Io, Some(e)),
        };
        match self.metadata.project_all(std::slice::from_ref(&dest)) {
            Ok(r) if r.refused.is_empty() => {}
            Ok(r) => {
                let text = format!("projection refused: {:?}", r.refused);
                return self.fail(shoot, entry, FailReason::Io, Some(text));
            }
            Err(e) => return self.fail(shoot, entry, FailReason::Io, Some(e)),
        }
        self.emit(Step::IndexCommitted { entry });

        // Membership (P3-I1 decision): the row is present, under the root,
        // with its content hash recorded.
        let member = self.index.id_for(&dest).ok().flatten() == Some(id)
            && root_dir.is_none_or(|r| dest.starts_with(r))
            && matches!(
                self.index.photo(&dest),
                Ok(Some(row)) if row.content_hash.as_deref() == Some(hex32(&blake3).as_str())
            );
        if !member {
            let text = "library membership is not committed".to_string();
            return self.fail(shoot, entry, FailReason::Io, Some(text));
        }
        self.emit(Step::MembershipCommitted { entry });
        self.journal
            .advance(shoot, entry, StateDetail::Cataloged { photo_id: id })
            .map_err(|e| e.to_string())?;
        self.emit(Step::CatalogedDurable { entry });
        Ok(true)
    }

    /// Upsert the destination's row and record its content hash, returning
    /// the row id. The hash is the module's own [`ContentHash`] of the
    /// destination, required to equal the staged BLAKE3.
    fn commit_row(&mut self, dest: &Path, len: u64, blake3: &[u8; 32]) -> Result<i64, String> {
        let meta = fs::metadata(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        let modified = meta.modified().ok();
        let extension = dest
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        self.index
            .upsert(&ScannedPhoto {
                path: dest.to_path_buf(),
                size: meta.len(),
                modified,
                extension,
            })
            .map_err(|e| e.to_string())?;
        let id = self
            .index
            .id_for(dest)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{} has no row after the upsert", dest.display()))?;
        let hash: ContentHash = hash_file(dest).map_err(|e| e.to_string())?;
        if hash.as_str() != hex32(blake3) {
            return Err(format!("{} no longer hashes as staged", dest.display()));
        }
        let wrote = self
            .index
            .record_hash(id, &hash, len, modified.and_then(unix_secs))
            .map_err(|e| e.to_string())?;
        if !wrote {
            return Err(format!("{}: the hash was not recorded", dest.display()));
        }
        Ok(id)
    }

    /// Erase the sources of a finished shoot (contract sections 2 and 12).
    /// Refused, with nothing appended or unlinked, unless erase was requested
    /// and the shoot is eligible. A source already gone counts as unlinked.
    /// A failed unlink or parent sync leaves the entry `cataloged`.
    pub fn erase(&mut self, shoot: ShootId) -> Result<EraseReport, String> {
        let view = self.journal.view(shoot).map_err(|e| e.to_string())?;
        let mut report = EraseReport::default();
        if !view.erase_requested {
            report.blocked = Some("erase was not requested for this shoot".into());
            return Ok(report);
        }
        if !self
            .journal
            .erase_eligible(shoot)
            .map_err(|e| e.to_string())?
        {
            report.blocked = Some("the shoot is not erase-eligible".into());
            return Ok(report);
        }
        for (i, state) in view.entries.iter().enumerate() {
            let entry = i as u32;
            if *state != ImportState::Cataloged {
                continue;
            }
            let (source, _) = self.intent_of(shoot, entry)?;
            match fs::remove_file(&source.path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    report.failed.push((entry, format!("cannot unlink: {e}")));
                    continue;
                }
            }
            self.emit(Step::SourceUnlinked { entry });
            if let Err(e) = durable::sync_parent(&source.path) {
                report
                    .failed
                    .push((entry, format!("cannot sync source folder: {e}")));
                continue;
            }
            self.emit(Step::SourceParentSynced { entry });
            self.journal
                .advance(shoot, entry, StateDetail::Erased)
                .map_err(|e| e.to_string())?;
            self.emit(Step::ErasedDurable { entry });
            report.erased.push(entry);
        }
        Ok(report)
    }

    /// Recover every shoot in the journal (contract section 3). Converges: a
    /// second call over its own result appends nothing and changes no file.
    pub fn recover(&mut self) -> Result<RecoverReport, String> {
        let mut report = RecoverReport::default();
        for shoot in self.journal.shoots() {
            let view = self.journal.view(shoot).map_err(|e| e.to_string())?;
            for (i, state) in view.entries.iter().enumerate() {
                let entry = i as u32;
                if matches!(
                    state,
                    ImportState::Intent
                        | ImportState::Staged
                        | ImportState::Published
                        | ImportState::Verified
                ) {
                    self.drive(shoot, entry, None)?;
                    report.resumed.push((shoot, entry));
                }
            }
            let view = self.journal.view(shoot).map_err(|e| e.to_string())?;
            let may_erase = view.erase_requested
                && self
                    .journal
                    .erase_eligible(shoot)
                    .map_err(|e| e.to_string())?;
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
                    if !exists(&source.path) {
                        report.source_missing.push((shoot, entry));
                    }
                }
            }
        }
        Ok(report)
    }
}
