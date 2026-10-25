//! The lightbox's [`EditStore`], backed by the folder's `.picasa.ini`.
//!
//! A photo's edit stack and its undo journal go through
//! `fotella_edit::{read_stack, write_stack}` into the `.picasa.ini` beside
//! the photo, keyed by the photo's file name. That file may be the user's real
//! Picasa sidecar, so it is read as UTF-8 and never guessed at, and a save
//! writes a temporary file in the same folder and renames it over, so a crash
//! mid-save leaves the old sidecar whole rather than half written.
//!
//! The grid loads a stack per thumbnail, so each sidecar's parse is cached per
//! folder and trusted only while the file's mtime and length both match the
//! stat taken before it was read. A save writes through: the store keeps the
//! ini it just renamed into place. An outside write that changes neither
//! length nor mtime tick goes unseen until the next change.
//!
//! Export decodes the original at full resolution, applies the stack and
//! writes `<stem>-fotella.<ext>` into the album's marked export directory,
//! `<album>/fotella-exports/`, or `<stem>-fotella-2.<ext>` and so on when
//! that name is taken. Never beside the original: the scanner prunes the
//! marked directory, so an export is never indexed, or exported again, as a
//! photo. The exporter refuses to overwrite, so a race with another writer
//! costs a number, never a photo.
//!
//! A RAW photo exports from the shared worker decode its thumbnail and
//! preview used (src/raw.rs), developed through `RawTileSource` and rendered
//! by the governed version 2 executor; an unedited RAW runs an empty version 2
//! record, and a version 1 stack on a RAW is refused with its reason. A RAW
//! export with [`MetadataChoice::Keep`] is refused before any decode with
//! [`RawExportRefusal::KeepMetadata`]; only Strip exports a RAW today.
//!
//! A version 1 record exports through the frozen byte renderer, unchanged.
//! A version 2 record exports through the memory governor the whole
//! application shares: the original is decoded under a lease, the job is
//! planned from its peak-live lease schedule, and the accepted plan is
//! executed, which on a frame too large for the budget means evicting the
//! resident thumbnails, serializing decode and render, rendering on spilled
//! tiles and streaming the export.
//!
//! [`MetadataChoice::Keep`] carries the original's EXIF, XMP, IPTC and ICC
//! profile through `MetadataPolicy::CarryFrom`; [`MetadataChoice::Strip`]
//! drops EXIF, XMP and IPTC through `MetadataPolicy::Strip` but still carries
//! the ICC profile, because a stripped export must not shift colour. If the
//! metadata cannot be carried the export fails with that reason. It is never
//! retried stripped, because that would silently drop what the user asked to
//! keep.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use fotella_catalog::{is_export_directory, PicasaIni};
use fotella_core::backend::{BackendRecord, NodeStage};
use fotella_core::{ComputeBackend, MemoryGovernor};
use fotella_edit::{EditStack, StackRecord};
use fotella_export::{
    ensure_export_directory, export_rgba_with_metadata, ExportError, ExportFormat, MetadataPolicy,
    EXPORT_DIR_NAME, EXPORT_MARKER_NAME,
};
use fotella_ui::edit::{EditStore, MetadataChoice};

use crate::raw::{is_raw, RawSources};
use crate::thumbs::decode;

const SIDECAR: &str = ".picasa.ini";
/// Export names tried before giving up, `-fotella` through `-fotella-999`.
const EXPORT_NAMES: u32 = 999;

/// The store over every folder's `.picasa.ini`. It keeps each sidecar it has
/// parsed, so a grid of N thumbnails in one folder parses that file once, not
/// N times. See the module docs for when an entry is trusted.
pub struct SidecarEdits {
    /// One slot per sidecar path. The map lock is held only to fetch or insert
    /// a slot; the slot lock is held across stat, read and parse, so racing
    /// cold misses on one folder parse once.
    slots: Mutex<HashMap<PathBuf, Slot>>,
    parses: AtomicU64,
    /// The application's one memory governor.
    governor: MemoryGovernor,
    /// The backend the settings request.
    backend: Mutex<ComputeBackend>,
    /// The nodes of the last export, as its executor recorded them.
    last: Mutex<Option<BackendRecord>>,
    /// The RAW route, whose shared decodes a RAW export develops from.
    raw: Option<Arc<RawSources>>,
}

type Slot = Arc<Mutex<Option<Entry>>>;

/// A parsed sidecar and the stat it is valid for.
struct Entry {
    ini: Arc<PicasaIni>,
    mtime: SystemTime,
    len: u64,
}

impl SidecarEdits {
    /// A store whose full-resolution work leases from `governor`, the one
    /// the rest of the application uses.
    pub fn with_governor(governor: MemoryGovernor) -> SidecarEdits {
        SidecarEdits {
            slots: Mutex::default(),
            parses: AtomicU64::new(0),
            governor,
            backend: Mutex::new(ComputeBackend::Cpu),
            last: Mutex::default(),
            raw: None,
        }
    }

    /// Export RAW photos from `raw`'s shared decodes.
    pub fn with_raw(mut self, raw: Arc<RawSources>) -> SidecarEdits {
        self.raw = Some(raw);
        self
    }

    /// Export a RAW photo through the governed version 2 executor, from the
    /// shared worker decode its thumbnail and preview used. The develop
    /// recipe is the record's stored one when it carries one, else the
    /// shared decode's as-shot plan. The source colour is recorded as the
    /// camera matrix: no profile is read from a RAW, and none is assumed.
    fn export_raw(
        &self,
        photo: &Path,
        record: &StackRecord,
        metadata: MetadataChoice,
    ) -> Result<PathBuf, String> {
        use fotella_image::tiled::TileSource;
        if metadata == MetadataChoice::Keep {
            return Err(format!("{}: {}", photo.display(), RawExportRefusal::KeepMetadata));
        }
        let raw = self.raw.as_ref().ok_or_else(|| {
            format!(
                "{}: a RAW export needs the isolated RAW worker, which this store was not given",
                photo.display()
            )
        })?;
        let request = self.request();
        let shared = raw.shared(photo)?;
        let frame = shared
            .source
            .raw_frame()
            .ok_or_else(|| format!("{}: the worker returned no RAW frame", photo.display()))?;
        let stored = match record {
            StackRecord::V2(stack) => stack.raw_develop(),
            StackRecord::V1(_) => None,
        };
        let recipe = match stored {
            Some(r) => r,
            None => shared
                .recipe
                .as_ref()
                .map_err(|e| format!("{}: {e}", photo.display()))?,
        };
        let recipe_from = if stored.is_some() { "the record's stored recipe" } else { "the as-shot recipe" };
        let note = shared.note(&format!(
            "rendered at full resolution for export by the version 2 executor from {recipe_from}"
        ));
        let mut nodes = BackendRecord::default();
        nodes.push(note.node(request));
        let source_id = fotella_edit::source_fingerprint(photo).unwrap_or(0);
        let measured = fotella_core::free_disk_bytes(&std::env::temp_dir());
        let backends = fotella_edit::Backends {
            request,
            gpu: Err("export runs the canonical CPU kernels"),
            cost: fotella_edit::backend::NO_COST_MODEL,
        };
        let written = write_export(photo, |out, format, policy| {
            let failed = |e: fotella_edit::EditError| match e {
                fotella_edit::EditError::ExportDestinationExists { .. } => Attempt::Exists,
                other => Attempt::Failed(other.to_string()),
            };
            let mut source = fotella_image::RawTileSource::new(frame, recipe)
                .map_err(|e| Attempt::Failed(e.to_string()))?;
            let camera = fotella_image::SourceColour::CameraMatrix;
            let target = fotella_edit::ExportTarget {
                format,
                path: out,
                source_colour: &camera,
                metadata: policy,
            };
            let plan = {
                let work = fotella_edit::FloatWork {
                    record,
                    source: &source as &dyn TileSource,
                    retained_bytes: shared.source.leased_bytes(),
                    interactive: false,
                    export: Some(target.shape().map_err(failed)?),
                    available_temporary_bytes: measured.unwrap_or(0),
                };
                fotella_edit::plan_float_work(&work, &self.governor)
                    .map_err(|e| match e {
                        fotella_edit::EditError::Memory(m) => {
                            fotella_edit::EditError::Memory(fotella_core::disk_refusal(measured, m))
                        }
                        other => other,
                    })
                    .map_err(failed)?
            };
            let done = fotella_edit::execute_plan_with(
                record,
                &plan,
                &mut source,
                source_id,
                &self.governor,
                Some(target),
                &backends,
            )
            .map_err(failed)?;
            nodes.nodes.truncate(1);
            nodes.run = done.nodes.run;
            nodes.nodes.extend(done.nodes.nodes);
            Ok(())
        }, metadata)?;
        self.keep(nodes);
        Ok(written)
    }

    /// A store under a 1 GiB test governor.
    #[cfg(test)]
    pub fn new() -> SidecarEdits {
        SidecarEdits::with_governor(MemoryGovernor::new(1 << 30).unwrap())
    }

    /// The stored record for `photo`, of either render version.
    fn record(&self, photo: &Path) -> Result<StackRecord, String> {
        let (sidecar, name) = locate(photo)?;
        let slot = self.slot(&sidecar);
        let ini = {
            let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
            self.current(&sidecar, &mut entry)?
        };
        fotella_edit::read_record(&ini, name).map_err(|e| format!("{}: {e}", sidecar.display()))
    }

    /// Render a version 2 record through the governor: decode under a lease,
    /// plan from the job's schedule, and execute the accepted plan.
    fn export_v2(
        &self,
        photo: &Path,
        record: &StackRecord,
        metadata: MetadataChoice,
    ) -> Result<PathBuf, String> {
        use fotella_image::tiled::TileSource;
        let request = self.request();
        let mut nodes = BackendRecord::default();
        // Every version 2 export decodes through the still decoder contract:
        // JPEG, PNG and TIFF at native depth with their declared colour, so a
        // 16-bit PNG or TIFF reaches the executor as 16-bit samples and a
        // tagged file converts from its embedded profile. An untagged 8-bit
        // file gives the same working values as the RGBA8 path it replaced.
        // Bump rule: no version 2 record has shipped and there are no
        // version 2 goldens (`fotella_edit::version`), so no saved stack can
        // reach the change and it lands inside render version 2.
        let decoded = fotella_image::decode_source_file_governed(photo, &self.governor)
            .map_err(|e| e.to_string())?;
        nodes.push(fotella_edit::source_decode_node(
            decoded.metadata.family.decode_node_name(),
            request,
        ));
        let raster = decoded
            .raster()
            .ok_or_else(|| format!("{}: not an encoded raster", photo.display()))?;
        let source_id = fotella_edit::source_fingerprint(photo).unwrap_or(0);
        // Spill files go to the process temporary directory. Where free space
        // cannot be read (Windows today) the planner sees none, so a job that
        // must spill is refused with `TemporaryDiskUnmeasured` instead of
        // filling the disk; a job that fits without spilling runs.
        let measured = fotella_core::free_disk_bytes(&std::env::temp_dir());
        let backends = fotella_edit::Backends {
            request,
            gpu: Err("export runs the canonical CPU kernels"),
            cost: fotella_edit::backend::NO_COST_MODEL,
        };
        let written = write_export(photo, |out, format, policy| {
            let failed = |e: fotella_edit::EditError| match e {
                fotella_edit::EditError::ExportDestinationExists { .. } => Attempt::Exists,
                other => Attempt::Failed(other.to_string()),
            };
            let assumed = fotella_image::SourceColour::AssumedSrgb;
            let mut source: Box<dyn TileSource + '_> =
                Box::new(raster.tile_source().map_err(|e| Attempt::Failed(e.to_string()))?);
            let source_colour = decoded.metadata.colour.source_colour().unwrap_or(&assumed);
            let retained = decoded.leased_bytes();
            let target = fotella_edit::ExportTarget {
                format,
                path: out,
                source_colour,
                metadata: policy,
            };
            let plan = {
                let work = fotella_edit::FloatWork {
                    record,
                    source: source.as_ref(),
                    retained_bytes: retained,
                    interactive: false,
                    export: Some(target.shape().map_err(failed)?),
                    available_temporary_bytes: measured.unwrap_or(0),
                };
                fotella_edit::plan_float_work(&work, &self.governor)
                    .map_err(|e| match e {
                        fotella_edit::EditError::Memory(m) => {
                            fotella_edit::EditError::Memory(fotella_core::disk_refusal(measured, m))
                        }
                        other => other,
                    })
                    .map_err(failed)?
            };
            let done = fotella_edit::execute_plan_with(
                record,
                &plan,
                source.as_mut(),
                source_id,
                &self.governor,
                Some(target),
                &backends,
            )
            .map_err(failed)?;
            nodes.nodes.truncate(1);
            nodes.nodes.extend(done.nodes.nodes);
            Ok(())
        }, metadata)?;
        self.keep(nodes);
        Ok(written)
    }

    fn request(&self) -> ComputeBackend {
        *self.backend.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn keep(&self, nodes: BackendRecord) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(nodes);
    }

    /// How many times a sidecar has been parsed from disk. A save's own write
    /// does not count: the store keeps what it wrote.
    pub fn parses(&self) -> u64 {
        self.parses.load(Ordering::Relaxed)
    }

    fn slot(&self, sidecar: &Path) -> Slot {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.entry(sidecar.to_path_buf()).or_default().clone()
    }

    /// The sidecar's current parse, from `entry` if the file still has the
    /// mtime and length it was parsed at, else read and parsed afresh. The
    /// entry is keyed by the stat taken before the read, so a write that races
    /// the read leaves an entry that misses next time rather than a stale hit.
    /// A missing file is an empty sidecar and is not cached. A failure clears
    /// the entry.
    fn current(&self, sidecar: &Path, entry: &mut Option<Entry>) -> Result<Arc<PicasaIni>, String> {
        let stat = match std::fs::metadata(sidecar) {
            Ok(m) => m,
            Err(e) => {
                *entry = None;
                return if e.kind() == std::io::ErrorKind::NotFound {
                    Ok(Arc::new(PicasaIni::default()))
                } else {
                    Err(format!("cannot read {}: {e}", sidecar.display()))
                };
            }
        };
        let mtime = stat.modified().ok();
        if let (Some(e), Some(mtime)) = (entry.as_ref(), mtime) {
            if e.mtime == mtime && e.len == stat.len() {
                return Ok(e.ini.clone());
            }
        }
        *entry = None;
        let ini = Arc::new(read_ini(sidecar)?);
        self.parses.fetch_add(1, Ordering::Relaxed);
        if let Some(mtime) = mtime {
            *entry = Some(Entry {
                ini: ini.clone(),
                mtime,
                len: stat.len(),
            });
        }
        Ok(ini)
    }
}

impl EditStore for SidecarEdits {
    fn load(&self, photo: &Path) -> Result<EditStack, String> {
        let (sidecar, name) = locate(photo)?;
        let slot = self.slot(&sidecar);
        let ini = {
            let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
            self.current(&sidecar, &mut entry)?
        };
        fotella_edit::read_stack(&ini, name).map_err(|e| format!("{}: {e}", sidecar.display()))
    }

    /// Read-modify-write under the folder's slot lock. A successful write is
    /// kept as the entry, stat after the rename, so our own write never has to
    /// be noticed through its mtime; a failed one clears the entry.
    fn save(&self, photo: &Path, stack: &EditStack) -> Result<(), String> {
        let (sidecar, name) = locate(photo)?;
        let slot = self.slot(&sidecar);
        let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
        let mut ini = (*self.current(&sidecar, &mut entry)?).clone();
        fotella_edit::write_stack(&mut ini, name, stack);
        let text = ini.to_string_lossless();
        let tmp = sidecar.with_file_name(format!("{SIDECAR}.fotella-{}.tmp", std::process::id()));
        *entry = None;
        std::fs::write(&tmp, &text)
            .and_then(|()| std::fs::rename(&tmp, &sidecar))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("cannot write {}: {e}", sidecar.display())
            })?;
        // Keep the write only if the file on disk is the size we wrote; a
        // different size means someone else got in after the rename.
        if let Ok(stat) = std::fs::metadata(&sidecar) {
            if let (Ok(mtime), true) = (stat.modified(), stat.len() == text.len() as u64) {
                *entry = Some(Entry {
                    ini: Arc::new(ini),
                    mtime,
                    len: stat.len(),
                });
            }
        }
        Ok(())
    }

    fn export(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
    ) -> Result<PathBuf, String> {
        if is_raw(photo) {
            return self.export_raw(photo, &raw_record(photo, stack)?, metadata);
        }
        let request = self.request();
        let d = decode(photo, u32::MAX)?;
        let source_id = fotella_edit::source_fingerprint(photo).unwrap_or(0);
        let (width, height, rgba) =
            fotella_edit::apply(stack, d.width, d.height, &d.rgba, source_id);
        let written = write_export(
            photo,
            |out, format, policy| {
                match export_rgba_with_metadata(width, height, &rgba, format, out, policy) {
                    Ok(()) => Ok(()),
                    Err(ExportError::DestinationExists { .. }) => Err(Attempt::Exists),
                    Err(e) => Err(Attempt::Failed(explain(&e, metadata))),
                }
            },
            metadata,
        )?;
        let v1 = fotella_edit::record_v1(stack, d.width, d.height, NodeStage::Export, request);
        let mut nodes = BackendRecord {
            provenance: v1.provenance,
            ..Default::default()
        };
        nodes.push(fotella_edit::decode_node(false, request));
        nodes.nodes.extend(v1.nodes);
        self.keep(nodes);
        Ok(written)
    }

    fn load_record(&self, photo: &Path) -> Result<StackRecord, String> {
        self.record(photo)
    }

    fn set_backend(&self, request: ComputeBackend) {
        *self.backend.lock().unwrap_or_else(|e| e.into_inner()) = request;
    }

    fn last_backend_record(&self) -> Option<BackendRecord> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Dispatch on the stored render version: version 1 through the byte
    /// renderer exactly as before, version 2 through the governed plan.
    fn export_saved(&self, photo: &Path, metadata: MetadataChoice) -> Result<PathBuf, String> {
        if is_raw(photo) {
            let record = match self.record(photo)? {
                StackRecord::V1(stack) => raw_record(photo, &stack)?,
                record => record,
            };
            return self.export_raw(photo, &record, metadata);
        }
        match self.record(photo)? {
            StackRecord::V1(stack) => self.export(photo, &stack, metadata),
            record @ StackRecord::V2(_) => self.export_v2(photo, &record, metadata),
        }
    }
}

/// The record a RAW exports with when its sidecar holds a version 1 stack:
/// an empty one becomes an empty version 2 record, so the export runs the
/// governed executor over the shared decode. A non-empty one is refused: the
/// version 1 byte renderer runs on an ungoverned 8-bit full-resolution decode,
/// which a RAW does not have.
fn raw_record(photo: &Path, stack: &EditStack) -> Result<StackRecord, String> {
    if stack.is_empty() {
        Ok(StackRecord::V2(fotella_edit::FloatStack::new()))
    } else {
        Err(format!(
            "{}: version 1 edits on a RAW photo are not exported yet; only an unedited RAW or a \
             version 2 record exports",
            photo.display()
        ))
    }
}

/// Why a RAW export is refused before it decodes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawExportRefusal {
    /// `MetadataChoice::Keep` on a RAW. Carrying metadata reads the source
    /// through `image`'s container decoders (`MetadataPolicy::CarryFrom`),
    /// which know JPEG, PNG and TIFF, not camera RAW containers: a CR2 is
    /// TIFF-shaped but its EXIF and maker notes are not read or validated as
    /// such, and its orientation is already applied by the develop. Rather
    /// than carry metadata that was never checked, the export is refused.
    KeepMetadata,
}

impl std::fmt::Display for RawExportRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RawExportRefusal::KeepMetadata => f.write_str(
                "keeping metadata is not supported for RAW exports yet, because the RAW file's \
                 metadata cannot be read and carried reliably; not exported, so no metadata is lost. \
                 Mark it to strip to export it without",
            ),
        }
    }
}

/// One attempt at an export name.
enum Attempt {
    /// The name was taken; try the next.
    Exists,
    /// The export failed with this message.
    Failed(String),
}


/// Choose the export directory and the first free `<stem>-fotella<n>.<ext>`
/// name, and call `write` for each name until one is free. A failed export
/// removes the directory it created.
fn write_export(
    photo: &Path,
    mut write: impl FnMut(&Path, ExportFormat, MetadataPolicy<'_>) -> Result<(), Attempt>,
    metadata: MetadataChoice,
) -> Result<PathBuf, String> {
    let stem = photo
        .file_stem()
        .ok_or("photo has no file name")?
        .to_string_lossy();
    let album = photo.parent().ok_or("photo has no folder")?;
    // A photo already inside a marked export directory exports into that
    // directory; creating `fotella-exports` within it would nest forever.
    let (exports, created) = if is_export_directory(album) {
        (album.to_path_buf(), false)
    } else {
        let existed = album.join(EXPORT_DIR_NAME).exists();
        let dir = ensure_export_directory(album).map_err(|e| e.to_string())?;
        (dir, !existed)
    };
    // A failed export must not leave behind the directory it created.
    // `remove_dir` is non-recursive, so anything else in there keeps it.
    let discard = |exports: &Path| {
        if created {
            let _ = std::fs::remove_file(exports.join(EXPORT_MARKER_NAME));
            let _ = std::fs::remove_dir(exports);
        }
    };
    let ext = photo
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let (format, ext) = match ext.as_str() {
        "png" => (ExportFormat::Png, "png"),
        "jpeg" => (ExportFormat::Jpeg, "jpeg"),
        _ => (ExportFormat::Jpeg, "jpg"),
    };
    let policy = match metadata {
        MetadataChoice::Keep => MetadataPolicy::CarryFrom(photo),
        MetadataChoice::Strip => MetadataPolicy::Strip(photo),
    };
    for n in 1..=EXPORT_NAMES {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!("-{n}")
        };
        let out = exports.join(format!("{stem}-fotella{suffix}.{ext}"));
        match write(&out, format, policy) {
            Ok(()) => return Ok(out),
            Err(Attempt::Exists) => continue,
            Err(Attempt::Failed(message)) => {
                discard(&exports);
                return Err(message);
            }
        }
    }
    Err(format!("{EXPORT_NAMES} exports of {stem} already exist"))
}

/// The message the user sees for a failed export. A metadata failure says the
/// photo was not exported, so nothing was lost, and offers stripping only where
/// stripping would help: the colour profile is kept under both choices, so an
/// ICC failure is not escaped by stripping.
fn explain(e: &ExportError, metadata: MetadataChoice) -> String {
    use ExportError::*;
    match e {
        IccRead { .. } | IccEncode { .. } => format!(
            "{e}; not exported, so no metadata is lost. The colour profile is kept even when stripping, so stripping will not help"
        ),
        MetadataRead { .. } | XmpRead { .. } | XmpEncode { .. } | IptcRead { .. } | IptcEncode { .. } => {
            match metadata {
                MetadataChoice::Keep => {
                    format!("{e}; not exported, so no metadata is lost. Mark it to strip to export it without")
                }
                MetadataChoice::Strip => format!("{e}; not exported, so no metadata is lost"),
            }
        }
        _ => e.to_string(),
    }
}

/// The sidecar beside `photo` and the section name the photo is keyed by.
fn locate(photo: &Path) -> Result<(PathBuf, &str), String> {
    let name = photo
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no UTF-8 file name", photo.display()))?;
    Ok((photo.with_file_name(SIDECAR), name))
}

/// The parsed sidecar, or an empty one if the folder has none yet.
fn read_ini(sidecar: &Path) -> Result<PicasaIni, String> {
    match std::fs::read(sidecar) {
        Ok(bytes) => std::str::from_utf8(&bytes)
            .map(PicasaIni::parse)
            .map_err(|e| {
                format!(
                    "{} is not UTF-8 ({e}); leaving it untouched",
                    sidecar.display()
                )
            }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PicasaIni::parse("")),
        Err(e) => Err(format!("cannot read {}: {e}", sidecar.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fotella_edit::Op;

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-edits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn photo(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        image::RgbImage::from_pixel(40, 20, image::Rgb([60, 60, 60]))
            .save(&p)
            .unwrap();
        p
    }

    #[test]
    fn an_edit_and_its_undo_survive_a_fresh_store_and_keep_picasa_keys() {
        let dir = tempdir("persist");
        let p = photo(&dir, "a.png");
        let picasa = "[a.png]\r\nstar=yes\r\n[.album:x]\r\nname=Trip\r\n";
        std::fs::write(dir.join(SIDECAR), picasa).unwrap();

        let mut stack = SidecarEdits::new().load(&p).unwrap();
        assert!(stack.is_empty() && stack.journal_is_empty());
        stack.set(Op::Exposure(1.5)).unwrap();
        SidecarEdits::new().save(&p, &stack).unwrap();
        drop(stack);

        // Nothing carried over but the file: a new store, a new read.
        let text = std::fs::read_to_string(dir.join(SIDECAR)).unwrap();
        assert!(
            text.starts_with(picasa),
            "Picasa's own lines are untouched:\n{text}"
        );
        let mut again = SidecarEdits::new().load(&p).unwrap();
        assert_eq!(
            again.get(fotella_edit::OpKind::Exposure),
            Some(Op::Exposure(1.5))
        );
        assert_eq!(again.journal().len(), 1);
        assert!(again.undo().unwrap().is_some());
        assert!(again.is_empty());
        SidecarEdits::new().save(&p, &again).unwrap();
        let undone = SidecarEdits::new().load(&p).unwrap();
        assert!(undone.is_empty() && undone.journal_is_empty());
        assert!(!dir.read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn exposure(v: f32) -> EditStack {
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(v)).unwrap();
        stack
    }

    fn exposure_of(stack: &EditStack) -> Option<Op> {
        stack.get(fotella_edit::OpKind::Exposure)
    }

    /// `n` photos `p0.png`.. with a Picasa key each and a stack on every one.
    fn folder_of(name: &str, n: usize) -> (PathBuf, Vec<PathBuf>) {
        let dir = tempdir(name);
        let mut ini = PicasaIni::parse("");
        let paths: Vec<PathBuf> = (0..n)
            .map(|i| {
                let file = format!("p{i}.png");
                fotella_edit::write_stack(&mut ini, &file, &exposure(0.5));
                photo(&dir, &file)
            })
            .collect();
        let mut text: String = (0..n)
            .map(|i| format!("[p{i}.png]\r\nstar=yes\r\n"))
            .collect();
        text.push_str(&ini.to_string_lossless());
        std::fs::write(dir.join(SIDECAR), text).unwrap();
        (dir, paths)
    }

    #[test]
    fn a_folder_of_photos_parses_its_sidecar_once() {
        let (dir, paths) = folder_of("parse-once", 200);
        let store = SidecarEdits::new();
        for p in &paths {
            assert_eq!(
                exposure_of(&store.load(p).unwrap()),
                Some(Op::Exposure(0.5))
            );
        }
        assert_eq!(store.parses(), 1);

        // Eight threads on a cold cache still make one parse.
        let cold = SidecarEdits::new();
        std::thread::scope(|s| {
            for t in 0..8 {
                let (cold, paths) = (&cold, &paths);
                s.spawn(move || {
                    for p in paths.iter().skip(t) {
                        assert!(!cold.load(p).unwrap().is_empty());
                    }
                });
            }
        });
        assert_eq!(cold.parses(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_writes_through_and_the_next_load_sees_it_without_a_reparse() {
        let (dir, paths) = folder_of("write-through", 3);
        let store = SidecarEdits::new();
        assert_eq!(
            exposure_of(&store.load(&paths[0]).unwrap()),
            Some(Op::Exposure(0.5))
        );
        store.save(&paths[0], &exposure(1.25)).unwrap();
        assert_eq!(
            exposure_of(&store.load(&paths[0]).unwrap()),
            Some(Op::Exposure(1.25))
        );
        assert_eq!(
            exposure_of(&store.load(&paths[1]).unwrap()),
            Some(Op::Exposure(0.5)),
            "a neighbour keeps its own stack"
        );
        assert_eq!(store.parses(), 1, "the save kept what it wrote");
        // What was kept is what is on disk.
        let fresh = SidecarEdits::new();
        assert_eq!(
            exposure_of(&fresh.load(&paths[0]).unwrap()),
            Some(Op::Exposure(1.25))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_outside_write_of_a_different_size_is_seen_by_the_next_load() {
        let (dir, paths) = folder_of("outside", 2);
        let store = SidecarEdits::new();
        assert!(!store.load(&paths[0]).unwrap().is_empty());
        std::fs::write(dir.join(SIDECAR), "[p0.png]\nstar=yes\n").unwrap();
        assert!(store.load(&paths[0]).unwrap().is_empty());
        assert_eq!(store.parses(), 2);
        std::fs::remove_file(dir.join(SIDECAR)).unwrap();
        assert!(store.load(&paths[0]).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_thumbnail_load_after_a_save_never_returns_the_old_stack() {
        let (dir, paths) = folder_of("stale", 2);
        let store = SidecarEdits::new();
        // The grid has thumbnailed both photos.
        for p in &paths {
            store.load(p).unwrap();
        }
        store.save(&paths[1], &exposure(-0.75)).unwrap();
        // The next thumbnail for that photo, and for its neighbour.
        assert_eq!(
            exposure_of(&store.load(&paths[1]).unwrap()),
            Some(Op::Exposure(-0.75))
        );
        assert_eq!(
            exposure_of(&store.load(&paths[0]).unwrap()),
            Some(Op::Exposure(0.5))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_non_utf8_sidecar_is_an_error_and_is_not_rewritten() {
        let dir = tempdir("latin1");
        let p = photo(&dir, "a.png");
        let bytes = b"[a.png]\r\ncaption=caf\xe9\r\n";
        std::fs::write(dir.join(SIDECAR), bytes).unwrap();
        assert!(SidecarEdits::new().load(&p).is_err());
        assert!(SidecarEdits::new().save(&p, &EditStack::new()).is_err());
        assert_eq!(std::fs::read(dir.join(SIDECAR)).unwrap(), bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_writes_a_brighter_new_file_and_never_overwrites() {
        let dir = tempdir("export");
        let p = photo(&dir, "a.png");
        let source = std::fs::read(&p).unwrap();
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(1.0)).unwrap();

        let first = SidecarEdits::new()
            .export(&p, &stack, MetadataChoice::Keep)
            .unwrap();
        let exports = dir.join(EXPORT_DIR_NAME);
        assert_eq!(
            first,
            exports.join("a-fotella.png"),
            "into the export directory, not beside the photo"
        );
        let second = SidecarEdits::new()
            .export(&p, &stack, MetadataChoice::Strip)
            .unwrap();
        assert_eq!(
            second,
            exports.join("a-fotella-2.png"),
            "an existing export is skipped, not replaced"
        );
        assert!(!dir.join("a-fotella.png").exists());
        assert_eq!(
            std::fs::read(&p).unwrap(),
            source,
            "the source photo is unchanged"
        );

        let out = fotella_image::decode_file(&first).unwrap();
        assert_eq!((out.width, out.height), (40, 20));
        assert!(out.rgba[0] > 60, "one stop brighter, got {}", out.rgba[0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn retouch_export_flatten_equals_reference() {
        use fotella_edit::{Patch, RetouchStack};
        use image::{ImageDecoder, ImageEncoder};
        let dir = tempdir("retouch-export");
        let p = dir.join("a.png");
        // A graded photo with a dark blemish, tagged with Fotella's own sRGB
        // profile: the pixels are already in the export encoding, so export
        // embeds that profile without converting and the bytes stay exact.
        let (w, h) = (48u32, 32u32);
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let dark = (30..=32).contains(&x) && (14..=16).contains(&y);
                let v = if dark { 10 } else { (60 + x * 2) as u8 };
                rgb.extend_from_slice(&[v, (80 + y) as u8, 140]);
            }
        }
        let icc = fotella_image::Profile::builtin(fotella_image::BuiltinProfile::Srgb)
            .icc_bytes()
            .to_vec();
        let mut file = std::fs::File::create(&p).unwrap();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut file);
        encoder.set_icc_profile(icc.clone()).unwrap();
        encoder
            .write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        drop(file);
        let source = std::fs::read(&p).unwrap();

        let patches = RetouchStack::from_patches(vec![
            Patch::new(
                [31.5 / 48.0, 15.5 / 32.0],
                [36.5 / 48.0, 15.5 / 32.0],
                0.12,
                0.5,
                1.0,
            )
            .unwrap(),
            Patch::new([0.2, 0.3], [0.4, 0.7], 0.2, 0.8, 0.7).unwrap(),
        ])
        .unwrap();
        let mut stack = EditStack::new();
        stack
            .set(Op::Crop(fotella_edit::CropRect {
                x: 0.1,
                y: 0.0,
                w: 0.9,
                h: 1.0,
            }))
            .unwrap();
        stack.set(Op::Retouch(patches)).unwrap();

        // The reference: the same stack rendered over the full decode.
        let d = decode(&p, u32::MAX).unwrap();
        let source_id = fotella_edit::source_fingerprint(&p).unwrap_or(0);
        let reference = fotella_edit::apply(&stack, d.width, d.height, &d.rgba, source_id);
        assert_ne!(
            reference,
            fotella_edit::apply(&EditStack::new(), d.width, d.height, &d.rgba, 0),
            "the patches change the render"
        );

        for choice in [MetadataChoice::Keep, MetadataChoice::Strip] {
            let out = SidecarEdits::new().export(&p, &stack, choice).unwrap();
            let png = fotella_image::decode_file(&out).unwrap();
            assert_eq!(
                (png.width, png.height, png.rgba),
                reference,
                "{choice:?}: the export bakes exactly the preview render"
            );
            let mut decoder = image::codecs::png::PngDecoder::new(std::io::BufReader::new(
                std::fs::File::open(&out).unwrap(),
            ))
            .unwrap();
            assert_eq!(
                decoder.icc_profile().unwrap(),
                Some(icc.clone()),
                "{choice:?}: ICC kept"
            );
        }
        assert_eq!(std::fs::read(&p).unwrap(), source, "the photo is untouched");
        assert!(!dir.join(SIDECAR).exists(), "export writes no sidecar");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// EXIF and XMP of an image file, read back through the decoder.
    fn metadata(path: &Path) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        use image::ImageDecoder;
        let mut d = image::ImageReader::open(path)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .into_decoder()
            .unwrap();
        (d.exif_metadata().unwrap(), d.xmp_metadata().unwrap())
    }

    #[test]
    fn album_export_strips_only_the_marked_photos_and_never_overwrites() {
        use fotella_ui::edit::export_album;
        use MetadataChoice::{Keep, Strip};
        let dir = tempdir("album");
        let names = ["a.jpg", "b.jpg", "c.jpg", "d.png"];
        let photos: Vec<PathBuf> = names
            .iter()
            .map(|n| crate::fixtures::write_photo(&dir, n).unwrap())
            .collect();
        // A taken name in the export directory is numbered past, not replaced.
        let exports = ensure_export_directory(&dir).unwrap();
        std::fs::write(exports.join("b-fotella.jpg"), b"someone else's").unwrap();
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.5)).unwrap();
        SidecarEdits::new().save(&photos[0], &stack).unwrap();

        for marks in [[false; 4], [false, true, false, true], [true; 4]] {
            let plan: Vec<_> = photos
                .iter()
                .zip(marks)
                .map(|(p, m)| (p.clone(), if m { Strip } else { Keep }))
                .collect();
            for (r, marked) in export_album(&SidecarEdits::new(), &plan).iter().zip(marks) {
                let out = r.outcome.as_ref().unwrap();
                let (exif, xmp) = metadata(out);
                if marked {
                    assert!(
                        exif.is_none() && xmp.is_none(),
                        "{} kept metadata",
                        out.display()
                    );
                } else {
                    let exif = exif.unwrap_or_else(|| panic!("{} lost its EXIF", out.display()));
                    assert!(
                        exif.windows(19).any(|w| w == crate::fixtures::DATE),
                        "the date survives"
                    );
                    assert!(
                        xmp.unwrap().windows(7).any(|w| w == b"Fotella"),
                        "the caption survives"
                    );
                }
            }
        }
        assert_eq!(
            std::fs::read(exports.join("b-fotella.jpg")).unwrap(),
            b"someone else's"
        );
        assert!(
            exports.join("b-fotella-4.jpg").is_file() && !exports.join("b-fotella-5.jpg").exists()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keeping_metadata_that_cannot_be_read_fails_and_writes_nothing() {
        let dir = tempdir("unreadable");
        // Decodes as a PNG, but its XMP is marked compressed and is not valid
        // zlib, so it cannot be carried.
        let p = photo(&dir, "a.png");
        let mut bytes = std::fs::read(&p).unwrap();
        let iend = bytes.len() - 12;
        bytes.splice(
            iend..iend,
            crate::fixtures::png_chunk(b"iTXt", b"XML:com.adobe.xmp\0\x01\0\0\0not zlib"),
        );
        std::fs::write(&p, &bytes).unwrap();

        let err = SidecarEdits::new()
            .export(&p, &EditStack::new(), MetadataChoice::Keep)
            .unwrap_err();
        assert!(err.contains("not exported"), "{err}");
        assert!(
            !dir.join(EXPORT_DIR_NAME).join("a-fotella.png").exists(),
            "no stripped copy was written instead"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A PNG whose XMP cannot be carried, so a Keep export fails.
    fn unreadable_metadata_photo(dir: &Path) -> PathBuf {
        let p = photo(dir, "a.png");
        let mut bytes = std::fs::read(&p).unwrap();
        let iend = bytes.len() - 12;
        bytes.splice(
            iend..iend,
            crate::fixtures::png_chunk(b"iTXt", b"XML:com.adobe.xmp\0\x01\0\0\0not zlib"),
        );
        std::fs::write(&p, &bytes).unwrap();
        p
    }

    #[test]
    fn exporting_from_inside_an_export_directory_does_not_nest_another() {
        let dir = tempdir("nested");
        let exports = ensure_export_directory(&dir).unwrap();
        let p = photo(&exports, "a.png");

        let out = SidecarEdits::new()
            .export(&p, &EditStack::new(), MetadataChoice::Keep)
            .unwrap();
        assert_eq!(out, exports.join("a-fotella.png"));
        assert!(
            !exports.join(EXPORT_DIR_NAME).exists(),
            "no export directory nested inside the export directory"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_keep_export_leaves_no_export_directory() {
        let dir = tempdir("failed-keep");
        let p = unreadable_metadata_photo(&dir);
        SidecarEdits::new()
            .export(&p, &EditStack::new(), MetadataChoice::Keep)
            .unwrap_err();
        assert!(
            !dir.join(EXPORT_DIR_NAME).exists(),
            "a failed export left an empty export directory behind"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_export_leaves_a_pre_existing_export_directory_untouched() {
        let dir = tempdir("failed-keep-existing");
        let exports = ensure_export_directory(&dir).unwrap();
        std::fs::write(exports.join("earlier-fotella.jpg"), b"earlier").unwrap();
        let p = unreadable_metadata_photo(&dir);
        SidecarEdits::new()
            .export(&p, &EditStack::new(), MetadataChoice::Keep)
            .unwrap_err();
        assert_eq!(
            std::fs::read(exports.join("earlier-fotella.jpg")).unwrap(),
            b"earlier"
        );
        assert!(exports.join(fotella_export::EXPORT_MARKER_NAME).is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn icc_and_iptc_failures_say_nothing_was_exported_and_offer_strip_only_where_it_helps() {
        use MetadataChoice::{Keep, Strip};
        let path = PathBuf::from("a.jpg");
        let reason = "truncated";
        let format = ExportFormat::Jpeg;
        let icc = [
            ExportError::IccRead {
                path: path.clone(),
                reason,
            },
            ExportError::IccEncode { format, reason },
        ];
        let iptc = [
            ExportError::IptcRead { path, reason },
            ExportError::IptcEncode { format, reason },
        ];
        for e in &icc {
            for choice in [Keep, Strip] {
                let msg = explain(e, choice);
                assert!(
                    msg.contains("not exported, so no metadata is lost"),
                    "{msg}"
                );
                assert!(
                    msg.contains("ICC") && msg.contains("stripping will not help"),
                    "{msg}"
                );
            }
        }
        for e in &iptc {
            let keep = explain(e, Keep);
            assert!(
                keep.contains("IPTC") && keep.contains("not exported, so no metadata is lost"),
                "{keep}"
            );
            assert!(keep.contains("Mark it to strip"), "{keep}");
            let strip = explain(e, Strip);
            assert!(
                strip.contains("not exported") && !strip.contains("Mark it to strip"),
                "{strip}"
            );
        }
    }

    /// A version 2 record exports through the plan and the executor: on the
    /// contiguous path under a roomy budget and on spilled tiles under a budget
    /// the contiguous job cannot fit. Both give the bytes of the contiguous
    /// oracle, and every lease comes back.
    #[test]
    fn version_2_records_export_through_the_governed_plan() {
        use fotella_edit::{write_record, FloatStack};
        let dir = tempdir("v2");
        let p = dir.join("v2.png");
        image::RgbImage::from_fn(700, 500, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8])
        })
        .save(&p)
        .unwrap();
        let record =
            StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.4), Op::Sharpen(0.7)]).unwrap());
        let mut ini = PicasaIni::default();
        write_record(&mut ini, "v2.png", &record);
        std::fs::write(dir.join(SIDECAR), ini.to_string_lossless()).unwrap();

        // The contiguous oracle, outside any budget.
        let decoded = fotella_image::decode_file(&p).unwrap();
        let linear =
            fotella_image::LinearImage::from_srgb8(decoded.width, decoded.height, &decoded.rgba)
                .unwrap();
        let source_id = fotella_edit::source_fingerprint(&p).unwrap_or(0);
        let rendered = fotella_edit::render_linear_diagnostic(&record, linear, source_id).unwrap();
        let oracle = dir.join("oracle.png");
        fotella_export::export_linear(
            &rendered,
            &fotella_image::SourceColour::AssumedSrgb,
            ExportFormat::Png,
            &oracle,
            MetadataPolicy::Strip(&p),
            &MemoryGovernor::new(u64::MAX).unwrap(),
        )
        .unwrap();
        let want = std::fs::read(&oracle).unwrap();

        // 700 x 500 contiguous with sharpen's scratch is over 22 MB.
        for (label, budget) in [("roomy", 1u64 << 30), ("tight", 8 << 20)] {
            let governor = MemoryGovernor::new(budget).unwrap();
            let store = SidecarEdits::with_governor(governor.clone());
            let out = store.export_saved(&p, MetadataChoice::Strip).unwrap();
            assert!(
                std::fs::read(&out).unwrap() == want,
                "{label}: the export differs from the oracle"
            );
            std::fs::remove_file(&out).unwrap();
            let s = governor.snapshot();
            println!("{label}: {s:?}");
            assert!(s.peak_bytes <= budget, "{label}: over budget");
            assert_eq!((s.active_bytes, s.active_leases), (0, 0), "{label}");
            assert_eq!(s.granted_bytes, s.returned_bytes, "{label}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The lightbox reads a saved version 2 record through `load_record`, so
    /// its preview can run the executor; `load` still refuses it, so editing
    /// stays off, and a version 1 stack loads through both as before.
    #[test]
    fn load_record_returns_a_saved_version_2_record_for_the_v2_preview() {
        use fotella_edit::{write_record, FloatStack};
        let dir = tempdir("v2-load-record");
        let p = photo(&dir, "v2.png");
        let record = StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.4)]).unwrap());
        let mut ini = PicasaIni::default();
        write_record(&mut ini, "v2.png", &record);
        std::fs::write(dir.join(SIDECAR), ini.to_string_lossless()).unwrap();
        let store = SidecarEdits::new();
        assert_eq!(store.load_record(&p).unwrap(), record);
        assert!(store.load(&p).is_err());
        let v1 = photo(&dir, "v1.png");
        store.save(&v1, &exposure(0.5)).unwrap();
        assert_eq!(store.load_record(&v1).unwrap(), StackRecord::V1(store.load(&v1).unwrap()));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The export's backend report comes from the executor that ran it: a
    /// decode row, one row per operation and the encode, all canonical CPU,
    /// and under a GPU request each says export ignores the preference.
    #[test]
    fn an_export_records_its_nodes_for_the_backend_report() {
        use fotella_core::backend::Ran;
        use fotella_edit::{write_record, FloatStack};
        let dir = tempdir("v2-report");
        let p = dir.join("v2.png");
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8, y as u8, 90]))
            .save(&p)
            .unwrap();
        let record =
            StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.4), Op::Sharpen(0.7)]).unwrap());
        let mut ini = PicasaIni::default();
        write_record(&mut ini, "v2.png", &record);
        std::fs::write(dir.join(SIDECAR), ini.to_string_lossless()).unwrap();
        let store = SidecarEdits::new();
        assert!(store.last_backend_record().is_none(), "nothing exported yet");
        store.set_backend(ComputeBackend::Gpu);
        store.export_saved(&p, MetadataChoice::Strip).unwrap();
        let nodes = store.last_backend_record().unwrap();
        for row in nodes.rows() {
            println!("{row}");
        }
        nodes.check().unwrap();
        assert_eq!(
            nodes.nodes.iter().map(|n| n.decl.name).collect::<Vec<_>>(),
            ["PNG decode", "Exposure", "Sharpen", "Export"]
        );
        assert!(nodes.nodes.iter().skip(1).all(|n| n.ran == Ran::CpuCanonical));
        assert_eq!(
            nodes.rows().last().unwrap(),
            "Export: CPU canonical (fallback: export ignores the backend preference in year one)"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A version 2 export of a 16-bit TIFF decodes through the still decoder
    /// contract: its decode row names the family, and the exported pixels
    /// are the float render of the 16-bit samples. A TIFF exports as JPEG
    /// (`write_export`), so both references go through the same quality-90
    /// JPEG encode before the comparison; the 8-bit reference must differ.
    #[test]
    fn a_tiff_export_decodes_through_the_contract_at_native_depth() {
        use fotella_edit::{write_record, FloatStack};
        let dir = tempdir("v2-tiff");
        let p = dir.join("wide.tif");
        // Samples whose 8-bit truncation and 16-bit value encode to
        // different sRGB8 codes after an exposure lift.
        let (w, h) = (64u32, 2u32);
        let img = image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(w, h, |x, y| {
            let v = 0x1000 + (x as u16) * 0x0105 + (y as u16) * 0x0080;
            image::Rgb([v, v.wrapping_add(0x00c0), v / 2])
        });
        img.save(&p).unwrap();
        let record = StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.5)]).unwrap());
        let mut ini = PicasaIni::default();
        write_record(&mut ini, "wide.tif", &record);
        std::fs::write(dir.join(SIDECAR), ini.to_string_lossless()).unwrap();
        let store = SidecarEdits::new();
        let out = store.export_saved(&p, MetadataChoice::Strip).unwrap();
        let nodes = store.last_backend_record().unwrap();
        nodes.check().unwrap();
        assert_eq!(
            nodes.nodes.iter().map(|n| n.decl.name).collect::<Vec<_>>(),
            ["TIFF decode", "Exposure", "Export"]
        );
        assert_eq!(
            nodes.rows()[0],
            "TIFF decode: CPU",
            "under a CPU request the decode row carries no reason"
        );

        // The reference: the same exposure over the 16-bit samples, and over
        // their 8-bit truncation.
        let render = |rgba16: Vec<u16>| -> Vec<u8> {
            let lin = fotella_image::LinearImage::from_srgb16(w, h, &rgba16).unwrap();
            let rgba = fotella_edit::render_linear_diagnostic(&record, lin, 0)
                .unwrap()
                .to_srgb8();
            let rgb: Vec<u8> = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
                .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
                .unwrap();
            fotella_image::decode_bytes(&jpeg, "reference.jpg").unwrap().rgba
        };
        let rgba16: Vec<u16> = img
            .pixels()
            .flat_map(|p| [p[0], p[1], p[2], 65535])
            .collect();
        let narrowed: Vec<u16> = rgba16.iter().map(|v| (v >> 8) * 257).collect();
        let want = render(rgba16);
        let eight = render(narrowed);
        assert_ne!(want, eight, "the fixture must separate 16-bit from 8-bit");
        let got = fotella_image::decode_file(&out).unwrap();
        assert_eq!(got.rgba, want, "the export is the render of the 16-bit samples");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Export a version 2 Exposure stack of `name` (already written in
    /// `dir`) and return the exported RGBA8 and the decode row's name. A PNG
    /// exports as PNG, so the bytes compare exactly.
    fn export_png_v2(dir: &Path, name: &str, record: &StackRecord) -> (Vec<u8>, &'static str) {
        let mut ini = PicasaIni::default();
        fotella_edit::write_record(&mut ini, name, record);
        std::fs::write(dir.join(SIDECAR), ini.to_string_lossless()).unwrap();
        let store = SidecarEdits::new();
        let out = store.export_saved(&dir.join(name), MetadataChoice::Strip).unwrap();
        let nodes = store.last_backend_record().unwrap();
        nodes.check().unwrap();
        (fotella_image::decode_file(&out).unwrap().rgba, nodes.nodes[0].decl.name)
    }

    /// The reference export: render `image` with `record` and write it with
    /// `fotella_export::export_linear`, the writer the executor's contiguous
    /// path calls, in `format`. `image` stands for the working frame a decode
    /// path hands the executor, so two decode paths agree exactly when their
    /// working frames do.
    fn export_reference(
        source: &Path,
        record: &StackRecord,
        image: fotella_image::LinearImage,
        colour: &fotella_image::SourceColour,
        format: ExportFormat,
    ) -> Vec<u8> {
        let rendered = fotella_edit::render_linear_diagnostic(record, image, 0).unwrap();
        let dir = tempdir(&format!(
            "reference-{}",
            REFERENCES.fetch_add(1, Ordering::Relaxed)
        ));
        let out = dir.join(if format == ExportFormat::Png { "reference.png" } else { "reference.jpg" });
        fotella_export::export_linear(
            &rendered,
            colour,
            format,
            &out,
            MetadataPolicy::Strip(source),
            &MemoryGovernor::new(1 << 30).unwrap(),
        )
        .unwrap();
        let rgba = fotella_image::decode_file(&out).unwrap().rgba;
        std::fs::remove_dir_all(&dir).ok();
        rgba
    }

    static REFERENCES: AtomicU64 = AtomicU64::new(0);

    /// JPEG and PNG version 2 exports go through the decoder contract, as
    /// TIFF does. A 16-bit PNG renders from its 16-bit samples, not their
    /// 8-bit truncation, and a PNG tagged Display P3 converts from that
    /// profile rather than being read as sRGB. The 16-bit reference's working
    /// frame is `LinearImage::from_srgb16` of the samples, which shares no
    /// code with the contract's conversion. The tagged reference is the
    /// contract's own working decode, so that arm checks the routing, and the
    /// sRGB reading it must differ from shows the profile was applied.
    #[test]
    fn png_exports_keep_sixteen_bits_and_their_declared_profile() {
        use fotella_edit::FloatStack;
        use fotella_image::SourceColour;
        use image::{ExtendedColorType, ImageEncoder};
        let dir = tempdir("v2-png-contract");
        let record = StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.5)]).unwrap());
        let png = ExportFormat::Png;

        let (w, h) = (64u32, 2u32);
        let img = image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(w, h, |x, y| {
            let v = 0x1000 + (x as u16) * 0x0105 + (y as u16) * 0x0080;
            image::Rgb([v, v.wrapping_add(0x00c0), v / 2])
        });
        let deep = dir.join("deep.png");
        img.save(&deep).unwrap();
        let (got, decode) = export_png_v2(&dir, "deep.png", &record);
        assert_eq!(decode, "PNG decode");
        let rgba16: Vec<u16> = img.pixels().flat_map(|p| [p[0], p[1], p[2], 65535]).collect();
        let narrowed: Vec<u16> = rgba16.iter().map(|v| (v >> 8) * 257).collect();
        let srgb = SourceColour::AssumedSrgb;
        let lin16 = |s: &[u16]| fotella_image::LinearImage::from_srgb16(w, h, s).unwrap();
        let want = export_reference(&deep, &record, lin16(&rgba16), &srgb, png);
        let eight = export_reference(&deep, &record, lin16(&narrowed), &srgb, png);
        assert_ne!(want, eight, "the fixture must separate 16-bit from 8-bit");
        assert_eq!(got, want, "the export is the render of the 16-bit samples");

        let rgb: Vec<u8> = (0..w * h).flat_map(|i| [200, 100 + (i % 50) as u8, 50]).collect();
        let p3 = fotella_image::Profile::builtin(fotella_image::BuiltinProfile::DisplayP3);
        let mut encoded = Vec::new();
        let mut enc = image::codecs::png::PngEncoder::new(&mut encoded);
        enc.set_icc_profile(p3.icc_bytes().to_vec()).unwrap();
        enc.write_image(&rgb, w, h, ExtendedColorType::Rgb8).unwrap();
        let tagged = dir.join("tagged.png");
        std::fs::write(&tagged, &encoded).unwrap();
        let (got, decode) = export_png_v2(&dir, "tagged.png", &record);
        assert_eq!(decode, "PNG decode");
        let working = fotella_image::decode_working_file(&tagged).unwrap();
        assert_eq!(
            working.source,
            SourceColour::Embedded(p3.info().clone()),
            "the contract reads the declared profile"
        );
        let want = export_reference(&tagged, &record, working.image, &working.source, png);
        let rgba: Vec<u8> = rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        let lin8 = fotella_image::LinearImage::from_srgb8(w, h, &rgba).unwrap();
        let as_srgb = export_reference(&tagged, &record, lin8, &srgb, png);
        assert_ne!(want, as_srgb, "Display P3 and sRGB readings of these bytes differ");
        assert_eq!(got, want, "the export converts from the declared profile");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The regression guard for moving JPEG and PNG onto the contract: an
    /// untagged 8-bit file exports byte for byte as the RGBA8 path it
    /// replaced, whose working frame was `LinearImage::from_srgb8` of
    /// `decode_file`'s bytes (what `Srgb8TileSource` reads), written by the
    /// same `export_linear`.
    #[test]
    fn untagged_eight_bit_exports_match_the_rgba8_path() {
        use fotella_edit::FloatStack;
        let dir = tempdir("v2-untagged");
        let record = StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.4), Op::Sharpen(0.7)]).unwrap());
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 3, y as u8 * 5, 90]))
            .save(dir.join("flat.png"))
            .unwrap();
        image::RgbaImage::from_fn(40, 30, |x, y| image::Rgba([x as u8 * 6, 70, y as u8 * 8, 128 + x as u8]))
            .save(dir.join("alpha.png"))
            .unwrap();
        image::GrayImage::from_fn(33, 17, |x, y| image::Luma([(x * 7 + y * 3) as u8]))
            .save(dir.join("grey.png"))
            .unwrap();
        image::RgbImage::from_fn(48, 32, |x, y| image::Rgb([x as u8 * 5, 120, y as u8 * 7]))
            .save(dir.join("photo.jpg"))
            .unwrap();
        // Orientation 6, the usual phone tag: stored 24 x 16, displayed
        // 16 x 24. A little-endian EXIF block with the one orientation entry.
        let mut exif = vec![0x49, 0x49, 42, 0];
        exif.extend_from_slice(&8u32.to_le_bytes());
        exif.extend_from_slice(&1u16.to_le_bytes());
        exif.extend_from_slice(&0x0112u16.to_le_bytes());
        exif.extend_from_slice(&3u16.to_le_bytes());
        exif.extend_from_slice(&1u32.to_le_bytes());
        exif.extend_from_slice(&6u16.to_le_bytes());
        exif.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let stored: Vec<u8> = (0..24u32 * 16).flat_map(|i| [(i % 24) as u8 * 9, (i / 24) as u8 * 13, 60]).collect();
        let mut rotated = Vec::new();
        {
            use image::ImageEncoder;
            let mut enc = image::codecs::png::PngEncoder::new(&mut rotated);
            enc.set_exif_metadata(exif).unwrap();
            enc.write_image(&stored, 24, 16, image::ExtendedColorType::Rgb8).unwrap();
        }
        std::fs::write(dir.join("rotated.png"), &rotated).unwrap();
        assert_eq!(
            fotella_image::decode_file(dir.join("rotated.png")).unwrap().orientation,
            6,
            "the fixture carries orientation 6"
        );
        for (name, decode) in [
            ("flat.png", "PNG decode"),
            ("alpha.png", "PNG decode"),
            ("grey.png", "PNG decode"),
            ("rotated.png", "PNG decode"),
            ("photo.jpg", "JPEG decode"),
        ] {
            let file = dir.join(name);
            let old = fotella_image::decode_file(&file).unwrap();
            let lin = fotella_image::LinearImage::from_srgb8(old.width, old.height, &old.rgba).unwrap();
            let format = if name.ends_with(".png") { ExportFormat::Png } else { ExportFormat::Jpeg };
            let want = export_reference(&file, &record, lin, &fotella_image::SourceColour::AssumedSrgb, format);
            let export = tempdir(&format!("v2-untagged-{name}"));
            std::fs::copy(&file, export.join(name)).unwrap();
            let (got, row) = export_png_v2(&export, name, &record);
            assert_eq!(row, decode, "{name}");
            assert_eq!(got, want, "{name}: the contract path exports the RGBA8 path's bytes");
            std::fs::remove_dir_all(&export).ok();
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
