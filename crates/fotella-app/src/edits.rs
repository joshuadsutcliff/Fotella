//! The lightbox's [`EditStore`], backed by the folder's `.fotella.ini`.
//!
//! A photo's edit stack and its undo journal go through
//! `fotella_edit::{read_record, write_record}` into the `.fotella.ini` beside
//! the photo, keyed by the photo's file name. Records are read and written
//! only in `.fotella.ini` (src/sidecar.rs); Fotella creates and modifies no
//! other file in the folder except its lock file `.fotella.ini.lock`, which
//! stays after the first write, and a
//! folder with no `.fotella.ini` has an empty
//! store. Every write is the durable publish: a same-folder temp file,
//! fsynced, renamed over, and the folder fsynced.
//!
//! The grid loads a stack per thumbnail, so each sidecar's parse is cached per
//! folder and trusted only while the file's bytes hash to what was parsed, so
//! an outside write of the same length and mtime is still seen. A save applies
//! its change to the bytes on disk at that moment, so an outside change to
//! another photo since the cached read is kept, and the store keeps the ini it
//! just published. The read, the change and the publish all happen under the
//! sidecar module's folder lock, which every writer of `.fotella.ini` shares
//! (stars and captions in src/metadata.rs too), in this process and, through
//! the advisory lock file `.fotella.ini.lock`, in other Fotella processes;
//! so no writer's change is lost between another's read and rename. On a
//! file system without advisory locks only the in-process half applies.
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
//! by the governed version 2 executor; an unedited RAW runs an empty version 3
//! record, and a version 1 stack on a RAW is refused with its reason. A RAW
//! export with [`MetadataChoice::Keep`], the default, exports as Strip does:
//! the sRGB profile is embedded and no camera EXIF is carried (WI-14b, first
//! step). The status line says so (`fotella_ui::gallery::RAW_EXIF_NOT_CARRIED`).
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
use std::time::{Duration, Instant};

use fotella_catalog::{is_export_directory, LosslessIni};
use fotella_core::backend::{BackendRecord, NodeStage};
use fotella_core::cancel::{AdmissionError, AdmissionMode, AdmissionRequest};
use fotella_core::durable::Durability;
use fotella_core::{CancelToken, ComputeBackend, MemoryGovernor, PressureStep};
use fotella_edit::{EditStack, FinalCropStack, RenderVersion, StackRecord};
use fotella_export::{
    ensure_export_directory, export_rgba_with_options, ExportError, ExportFormat, ExportOptions,
    MetadataPolicy, EXPORT_DIR_NAME, EXPORT_MARKER_NAME,
};
use fotella_ui::edit::{
    EditStore, ExportRequest, ExportedFile, HtmlExportRequest, HtmlExported, MetadataChoice,
};

mod savefile;

use crate::raw::{is_raw, RawSources};
use crate::sidecar::{self, FaultHook, Stage, FOTELLA_SIDECAR};
#[cfg(test)]
use crate::thumbs::decode;

/// Export names tried before giving up, `-fotella` through `-fotella-999`.
const EXPORT_NAMES: u32 = 999;

/// The store over every folder's `.fotella.ini`. It keeps each sidecar it has parsed, so a grid of N
/// thumbnails in one folder parses that file once, not N times. See the module
/// docs for when an entry is trusted.
pub struct SidecarEdits {
    /// One slot per folder. The map lock is held only to fetch or insert a
    /// slot; the slot lock is held across read and parse, so racing cold
    /// misses on one folder parse once.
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
    /// The fault hook a save's publish calls at each stage, if installed.
    fault: Option<Arc<FaultHook>>,
    /// How long an export waits for admission before it fails cleanly. The
    /// contract's five seconds; only a test shortens it.
    admission_wait: Duration,
}

type Slot = Arc<Mutex<Option<Entry>>>;

/// A parsed sidecar and the content it is valid for.
struct Entry {
    ini: Arc<LosslessIni>,
    hash: u64,
    len: usize,
}

/// A hash of a sidecar's bytes. `DefaultHasher::new` uses fixed keys, so it is
/// stable for the life of the process, which is all the cache needs.
fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut h = DefaultHasher::new();
    h.write(bytes);
    h.finish()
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
            fault: None,
            admission_wait: fotella_core::cancel::ADMISSION_TIMEOUT,
        }
    }

    /// Shorten the admission wait. For tests.
    #[cfg(test)]
    fn with_admission_wait(mut self, wait: Duration) -> SidecarEdits {
        self.admission_wait = wait;
        self
    }

    /// Take the job gate shared for a decode that runs before admission,
    /// waiting at most `admission_wait`. The decoders take the gate with an
    /// unbounded wait of their own; holding it here first makes that nested
    /// take return at once, so a second export queued behind an exclusive
    /// job ends in a clean failure instead of a hang. The guard must be
    /// dropped before admission, which may need exclusivity.
    fn bounded_shared_gate(&self) -> Result<fotella_core::cancel::SharedJob<'_>, String> {
        let deadline = Instant::now() + self.admission_wait;
        loop {
            if let Some(gate) = self.governor.try_shared_job() {
                return Ok(gate);
            }
            if Instant::now() >= deadline {
                return Err(fotella_edit::EditError::AdmissionWait {
                    reason: AdmissionError::TimedOut.to_string(),
                }
                .to_string());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Admit and run one full-resolution export plan on the admitted path.
    ///
    /// The permit is taken before any pixel work, bounded by
    /// `admission_wait`: a wait that outlasts it is a clean failure with a
    /// readable message, never a hang. A plan that serializes decode and
    /// render takes an exclusive permit. The legacy path evicted previews and
    /// thumbnails on that pressure step before admitting; this keeps that
    /// relief here. An export has no user cancel today, so the token is fresh
    /// and never set.
    fn run_admitted(
        &self,
        record: &StackRecord,
        plan: &fotella_core::PressureDecision,
        source: &mut dyn fotella_image::tiled::TileSource,
        source_id: u64,
        target: fotella_edit::ExportTarget<'_>,
        backends: &fotella_edit::Backends<'_>,
    ) -> Result<fotella_edit::Execution, fotella_edit::EditError> {
        use fotella_edit::execute::AdmittedError;
        use fotella_edit::EditError;
        let relieved = if plan
            .steps
            .contains(&PressureStep::EvictDecodedPreviewsAndResidentThumbnails)
        {
            self.governor.relieve_pressure()
        } else {
            0
        };
        let mode = if plan.steps.contains(&PressureStep::SerializeDecodeAndRender) {
            AdmissionMode::Exclusive
        } else {
            AdmissionMode::Shared
        };
        let cancel = CancelToken::new();
        let waited = |error: AdmissionError| match error {
            AdmissionError::Refused(error) => EditError::Memory(error),
            other => EditError::AdmissionWait {
                reason: other.to_string(),
            },
        };
        let permit = self
            .governor
            .admit_with_deadline(
                AdmissionRequest {
                    peak_bytes: plan.peak_bytes,
                    mode,
                },
                &cancel,
                Instant::now() + self.admission_wait,
            )
            .map_err(waited)?;
        let mut done = fotella_edit::execute::execute_plan_admitted(
            record,
            plan,
            source,
            source_id,
            &permit,
            Some(target),
            backends,
            &cancel,
        )
        .map_err(|error| match error {
            AdmittedError::Edit(error) => error,
            AdmittedError::Admission(error) => waited(error),
        })?;
        done.relieved_bytes += relieved;
        Ok(done)
    }

    /// Export RAW photos from `raw`'s shared decodes.
    pub fn with_raw(mut self, raw: Arc<RawSources>) -> SidecarEdits {
        self.raw = Some(raw);
        self
    }

    /// Call `hook` at each stage of every save's publish. An `Err` stops the
    /// publish there as a crash would, and the save fails with that reason.
    /// For fault-injection tests.
    // [claude-code 2026-10-31] Only tests call this (the unit tests here and
    // tests/phase0_integrity_e2e.rs through lib.rs), so the binary target
    // sees it unused; cfg(test) would hide it from the integration test.
    #[allow(dead_code)]
    pub fn with_fault(mut self, hook: Arc<FaultHook>) -> SidecarEdits {
        self.fault = Some(hook);
        self
    }

    /// The version 1 byte-renderer export, to the album's `fotella-exports`
    /// or, with a `dest`, to the Export dialog's folder under `options`.
    fn export_v1(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
        dest: Option<&FolderDest>,
        options: &ExportOptions,
    ) -> Result<ExportedFile, String> {
        if is_raw(photo) {
            return self.export_raw(photo, &raw_record(photo, stack)?, metadata, dest);
        }
        let request = self.request();
        // Both leases are taken before `write_export` creates any path, and
        // are held through the encode, so a refusal leaves nothing on disk.
        let (d, _decode_lease) = {
            let _gate = self.bounded_shared_gate()?;
            fotella_image::decode_file_governed(photo, &self.governor).map_err(|e| e.to_string())?
        };
        let source_id = fotella_edit::source_fingerprint(photo).unwrap_or(0);
        let render = fotella_edit::render::apply_v1_export_governed(
            stack,
            d.width,
            d.height,
            &d.rgba,
            source_id,
            &self.governor,
        )
        .map_err(|e| e.to_string())?;
        let written = write_export(
            photo,
            |out, format, policy| match export_rgba_with_options(
                render.width,
                render.height,
                &render.rgba,
                format,
                out,
                policy,
                options,
                Some(&fotella_edit::text::paint_watermark),
            ) {
                Ok(record) => Ok(record.durability),
                Err(ExportError::DestinationExists { .. }) => Err(Attempt::Exists),
                Err(e) => Err(Attempt::Failed(explain(&e, metadata))),
            },
            metadata,
            dest,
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

    /// The Export dialog's export of a RAW photo or a version 2 or 3 record,
    /// through the streaming executor. That writer has no resize, watermark
    /// or quality setting yet, so options that change the pixels are refused
    /// rather than ignored; the defaults export normally.
    fn export_executed(
        &self,
        photo: &Path,
        open: Option<&EditStack>,
        record: StackRecord,
        metadata: MetadataChoice,
        request: &ExportRequest,
        dest: &FolderDest,
    ) -> Result<ExportedFile, String> {
        if !request.options.is_pixel_default() {
            return Err(format!(
                "{}: resize, watermark and JPEG quality are not available for RAW photos or \
                 for this edit version yet; choose original size, Automatic quality and no \
                 watermark",
                photo.display()
            ));
        }
        if is_raw(photo) {
            let record = match (open, record) {
                (Some(stack), _) => raw_record(photo, stack)?,
                (None, StackRecord::V1(stack)) => raw_record(photo, &stack)?,
                (None, record) => record,
            };
            self.export_raw(photo, &record, metadata, Some(dest))
        } else {
            self.export_v2(photo, &record, metadata, Some(dest))
        }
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
        dest: Option<&FolderDest>,
    ) -> Result<ExportedFile, String> {
        use fotella_image::tiled::TileSource;
        // WI-14b first step: `Keep` on a RAW exports as `Strip`. Carrying
        // metadata reads the source through `image`'s container decoders
        // (`MetadataPolicy::CarryFrom`), which know JPEG, PNG and TIFF, not
        // camera RAW containers, and the develop has already applied the
        // orientation. So the sRGB profile is embedded and no camera EXIF is
        // carried. The status line says so.
        let _ = metadata;
        let metadata = MetadataChoice::Strip;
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
            StackRecord::V3(stack) => stack.raw_develop(),
            StackRecord::V1(_) => None,
        };
        let recipe = match stored {
            Some(r) => r,
            None => shared
                .recipe
                .as_ref()
                .map_err(|e| format!("{}: {e}", photo.display()))?,
        };
        let recipe_from = if stored.is_some() {
            "the record's stored recipe"
        } else {
            "the as-shot recipe"
        };
        let note = shared.note(&format!(
            "rendered at full resolution for export by the version 2 executor from {recipe_from}"
        ));
        let mut nodes = BackendRecord::default();
        nodes.push(note.node(request));
        let source_id = fotella_edit::source_identity(record, photo).unwrap_or(0);
        let measured = fotella_core::free_disk_bytes(&std::env::temp_dir());
        let backends = fotella_edit::Backends {
            request,
            gpu: Err("export runs the canonical CPU kernels"),
            cost: fotella_edit::backend::NO_COST_MODEL,
        };
        let written = write_export(
            photo,
            |out, format, policy| {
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
                            fotella_edit::EditError::Memory(m) => fotella_edit::EditError::Memory(
                                fotella_core::disk_refusal(measured, m),
                            ),
                            other => other,
                        })
                        .map_err(failed)?
                };
                let done = self
                    .run_admitted(record, &plan, &mut source, source_id, target, &backends)
                    .map_err(failed)?;
                nodes.nodes.truncate(1);
                nodes.run = done.nodes.run;
                nodes.nodes.extend(done.nodes.nodes);
                exported_durability(done.output)
            },
            metadata,
            dest,
        )?;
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
        let (dir, name) = locate(photo)?;
        let slot = self.slot(&dir);
        let ini = {
            let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
            self.current(&dir, &mut entry)?
        };
        fotella_edit::read_record(&ini, name)
            .map_err(|e| format!("{}: {e}", dir.join(FOTELLA_SIDECAR).display()))
    }

    /// Render a version 2 record through the governor: decode under a lease,
    /// plan from the job's schedule, and execute the accepted plan.
    fn export_v2(
        &self,
        photo: &Path,
        record: &StackRecord,
        metadata: MetadataChoice,
        dest: Option<&FolderDest>,
    ) -> Result<ExportedFile, String> {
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
        let decoded = {
            let _gate = self.bounded_shared_gate()?;
            fotella_image::decode_source_file_governed(photo, &self.governor)
                .map_err(|e| e.to_string())?
        };
        nodes.push(fotella_edit::source_decode_node(
            decoded.metadata.family.decode_node_name(),
            request,
        ));
        let raster = decoded
            .raster()
            .ok_or_else(|| format!("{}: not an encoded raster", photo.display()))?;
        let source_id = fotella_edit::source_identity(record, photo).unwrap_or(0);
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
        let written = write_export(
            photo,
            |out, format, policy| {
                let failed = |e: fotella_edit::EditError| match e {
                    fotella_edit::EditError::ExportDestinationExists { .. } => Attempt::Exists,
                    other => Attempt::Failed(other.to_string()),
                };
                let assumed = fotella_image::SourceColour::AssumedSrgb;
                let mut source: Box<dyn TileSource + '_> = Box::new(
                    raster
                        .tile_source()
                        .map_err(|e| Attempt::Failed(e.to_string()))?,
                );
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
                            fotella_edit::EditError::Memory(m) => fotella_edit::EditError::Memory(
                                fotella_core::disk_refusal(measured, m),
                            ),
                            other => other,
                        })
                        .map_err(failed)?
                };
                let done = self
                    .run_admitted(record, &plan, source.as_mut(), source_id, target, &backends)
                    .map_err(failed)?;
                nodes.nodes.truncate(1);
                nodes.nodes.extend(done.nodes.nodes);
                exported_durability(done.output)
            },
            metadata,
            dest,
        )?;
        self.keep(nodes);
        Ok(written)
    }

    /// The photo with its saved edits, as full-size RGBA. A version 1 record
    /// renders in memory; RAW and version 2 or 3 records go through the
    /// executor into `staging`, a folder this call owns, and are read back.
    fn render_rgba(&self, photo: &Path, staging: &Path) -> Result<(u32, u32, Vec<u8>), String> {
        let raw = is_raw(photo);
        let record = self.record(photo)?;
        if let (StackRecord::V1(stack), false) = (&record, raw) {
            let (d, _decode_lease) = {
                let _gate = self.bounded_shared_gate()?;
                fotella_image::decode_file_governed(photo, &self.governor)
                    .map_err(|e| e.to_string())?
            };
            let source_id = fotella_edit::source_fingerprint(photo).unwrap_or(0);
            let render = fotella_edit::render::apply_v1_export_governed(
                stack,
                d.width,
                d.height,
                &d.rgba,
                source_id,
                &self.governor,
            )
            .map_err(|e| e.to_string())?;
            return Ok((render.width, render.height, render.rgba.to_vec()));
        }
        let dest = FolderDest {
            dir: staging.to_path_buf(),
            numbered_stem: None,
        };
        let metadata = MetadataChoice::Strip;
        let staged = if raw {
            let record = match record {
                StackRecord::V1(stack) => raw_record(photo, &stack)?,
                other => other,
            };
            self.export_raw(photo, &record, metadata, Some(&dest))?
        } else {
            self.export_v2(photo, &record, metadata, Some(&dest))?
        };
        let img = image::open(&staged.path)
            .map_err(|e| format!("{}: {e}", staged.path.display()))?
            .to_rgba8();
        let _ = std::fs::remove_file(&staged.path);
        Ok((img.width(), img.height(), img.into_raw()))
    }

    /// Folder > Export as HTML Page. Creates a new `<location>/<folder>/` (or
    /// `<folder>-2`, `-3`... when taken), renders each photo with its saved
    /// edits, writes `images/<name>.jpg` at the long edge and
    /// `thumbnails/<name>.jpg` fitted inside 154x118, then the pages. Nothing
    /// existing is touched; if the export fails, the folder it created is
    /// removed.
    fn export_html_site(
        &self,
        photos: &[(PathBuf, String)],
        request: &HtmlExportRequest,
    ) -> Result<HtmlExported, String> {
        if photos.is_empty() {
            return Err("Select the photos to export first".into());
        }
        if request.long_edge == 0 {
            return Err("The image size must be at least 1 pixel".into());
        }
        let folder = request.folder.trim();
        if folder.is_empty()
            || folder == "."
            || folder == ".."
            || folder.contains(['/', '\\', '\0'])
        {
            return Err("Type a folder name without slashes for the export".into());
        }
        std::fs::create_dir_all(&request.location)
            .map_err(|e| format!("{}: {e}", request.location.display()))?;
        // `create_dir` fails on an existing folder, so a name is never shared.
        let mut dir = None;
        for n in 1..=EXPORT_NAMES {
            let name = if n == 1 {
                folder.to_owned()
            } else {
                format!("{folder}-{n}")
            };
            let candidate = request.location.join(name);
            match std::fs::create_dir(&candidate) {
                Ok(()) => {
                    dir = Some(candidate);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("{}: {e}", candidate.display())),
            }
        }
        let dir = dir.ok_or_else(|| format!("{EXPORT_NAMES} exports of {folder} already exist"))?;
        let built = self.build_html_site(&dir, photos, request);
        match built {
            Ok(()) => Ok(HtmlExported {
                index: dir.join("index.html"),
                dir,
                photos: photos.len(),
            }),
            Err(e) => {
                // Every file in `dir` was created by this call.
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    fn build_html_site(
        &self,
        dir: &Path,
        photos: &[(PathBuf, String)],
        request: &HtmlExportRequest,
    ) -> Result<(), String> {
        use fotella_export::html;
        let images = dir.join("images");
        let thumbs = dir.join("thumbnails");
        let staging = dir.join(".staging");
        for d in [&images, &thumbs, &staging] {
            std::fs::create_dir(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let options = ExportOptions {
            resize_long_edge: Some(request.long_edge),
            ..Default::default()
        };
        let plain = ExportOptions::default();
        let mut used: Vec<String> = Vec::new();
        let mut entries = Vec::new();
        for (photo, caption) in photos {
            let stem = photo
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "photo".into());
            let mut file = format!("{stem}.jpg");
            let mut n = 1;
            while used.contains(&file.to_lowercase()) {
                n += 1;
                file = format!("{stem}-{n}.jpg");
            }
            used.push(file.to_lowercase());
            let (w, h, rgba) = self
                .render_rgba(photo, &staging)
                .map_err(|e| format!("{}: {e}", photo.display()))?;
            let policy = || MetadataPolicy::Strip(photo);
            let failed = |e: ExportError| format!("{}: {e}", photo.display());
            export_rgba_with_options(
                w,
                h,
                &rgba,
                ExportFormat::Jpeg,
                &images.join(&file),
                policy(),
                &options,
                None,
            )
            .map_err(failed)?;
            let size = fotella_export::resized_dimensions(w, h, Some(request.long_edge));
            let thumbnail = html::thumbnail_dimensions(w, h);
            let small;
            let (tw, th, pixels): (u32, u32, &[u8]) = if thumbnail == (w, h) {
                (w, h, &rgba)
            } else {
                let source = image::RgbaImage::from_raw(w, h, rgba.clone())
                    .ok_or("the render buffer has the wrong length")?;
                small = image::imageops::resize(
                    &source,
                    thumbnail.0,
                    thumbnail.1,
                    image::imageops::FilterType::Lanczos3,
                )
                .into_raw();
                (thumbnail.0, thumbnail.1, &small)
            };
            export_rgba_with_options(
                tw,
                th,
                pixels,
                ExportFormat::Jpeg,
                &thumbs.join(&file),
                policy(),
                &plain,
                None,
            )
            .map_err(failed)?;
            entries.push(html::HtmlEntry {
                file,
                caption: caption.clone(),
                size,
                thumbnail: (tw, th),
            });
        }
        std::fs::remove_dir(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
        html::write_site(dir, &request.title, request.template, &entries).map_err(|e| e.to_string())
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

    fn slot(&self, dir: &Path) -> Slot {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.entry(dir.to_path_buf()).or_default().clone()
    }

    /// The folder's current records, from its `.fotella.ini`. The file is
    /// read in full and its parse taken from `entry` only if the bytes hash to
    /// the ones parsed, so any outside change is seen. A missing `.fotella.ini`
    /// is an empty sidecar and is not cached. A failure clears the entry.
    fn current(&self, dir: &Path, entry: &mut Option<Entry>) -> Result<Arc<LosslessIni>, String> {
        let path = dir.join(FOTELLA_SIDECAR);
        match sidecar::read_optional(&path) {
            Ok(Some(bytes)) => self.parsed(&path, &bytes, entry),
            Ok(None) => {
                *entry = None;
                Ok(Arc::new(LosslessIni::default()))
            }
            Err(e) => {
                *entry = None;
                Err(e)
            }
        }
    }

    /// The parse of `bytes`, read from `path`: the cached one if it is of the
    /// same content, else a fresh parse, which is cached.
    fn parsed(
        &self,
        path: &Path,
        bytes: &[u8],
        entry: &mut Option<Entry>,
    ) -> Result<Arc<LosslessIni>, String> {
        let hash = content_hash(bytes);
        if let Some(e) = entry.as_ref() {
            if e.hash == hash && e.len == bytes.len() {
                return Ok(e.ini.clone());
            }
        }
        *entry = None;
        let ini = Arc::new(LosslessIni::parse(sidecar::utf8(path, bytes)?));
        self.parses.fetch_add(1, Ordering::Relaxed);
        *entry = Some(Entry {
            ini: ini.clone(),
            hash,
            len: bytes.len(),
        });
        Ok(ini)
    }

    /// Write `photo`'s record with `write` under the folder lock
    /// (`sidecar::with_folder_lock`) and then the folder's slot lock. A
    /// stale temp file an interrupted earlier save left is removed first. The
    /// change is applied to `.fotella.ini` as it is on disk now, so an outside
    /// change since the cached read is kept rather than replaced, then
    /// published durably and kept as the entry. A failure clears the entry.
    fn persist(
        &self,
        photo: &Path,
        write: impl FnOnce(&mut LosslessIni, &str),
    ) -> Result<(), String> {
        let (dir, name) = locate(photo)?;
        // Lock order: the folder lock (shared with every other writer of this
        // `.fotella.ini`, in this process and others), then this store's slot.
        sidecar::with_folder_lock(&dir, |guard| {
            let slot = self.slot(&dir);
            let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
            let ini = self.current(&dir, &mut entry)?;
            let mut ini = (*ini).clone();
            write(&mut ini, name);
            let text = ini.to_string_lossless();
            *entry = None;
            guard.remove_stale_temps()?;
            let hook = |stage: Stage| match &self.fault {
                Some(fault) => fault(stage),
                None => Ok(()),
            };
            guard.commit(&text, &hook)?;
            *entry = Some(Entry {
                ini: Arc::new(ini),
                hash: content_hash(text.as_bytes()),
                len: text.len(),
            });
            Ok(())
        })
    }
}

impl EditStore for SidecarEdits {
    fn record_hash(&self, photo: &Path) -> Option<u64> {
        let (dir, _) = locate(photo).ok()?;
        let slot = self.slot(&dir);
        let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
        self.current(&dir, &mut entry).ok()?;
        entry.as_ref().map(|e| e.hash)
    }

    fn load(&self, photo: &Path) -> Result<EditStack, String> {
        let (dir, name) = locate(photo)?;
        let slot = self.slot(&dir);
        let ini = {
            let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
            self.current(&dir, &mut entry)?
        };
        fotella_edit::read_stack(&ini, name)
            .map_err(|e| format!("{}: {e}", dir.join(FOTELLA_SIDECAR).display()))
    }

    /// Read-modify-write of `.fotella.ini` under the folder's slot lock,
    /// preserving outside changes made since the cached read. See `persist`.
    fn save(&self, photo: &Path, stack: &EditStack) -> Result<(), String> {
        if stack.parity() {
            // A version 4 stack writes its version keys with the edits.
            return self.save_record(photo, &StackRecord::V1(stack.clone()));
        }
        self.persist(photo, |ini, name| {
            fotella_edit::write_stack(ini, name, stack)
        })
    }

    /// As `save`, for a record of either render version.
    fn save_record(&self, photo: &Path, record: &StackRecord) -> Result<(), String> {
        self.persist(photo, |ini, name| {
            fotella_edit::write_record(ini, name, record)
        })
    }

    fn export(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
    ) -> Result<PathBuf, String> {
        self.export_reported(photo, stack, metadata).map(|f| f.path)
    }

    fn export_reported(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
    ) -> Result<ExportedFile, String> {
        self.export_v1(photo, stack, metadata, None, &ExportOptions::default())
    }

    fn export_to_folder(
        &self,
        photo: &Path,
        stack: Option<&EditStack>,
        metadata: MetadataChoice,
        request: &ExportRequest,
    ) -> Result<ExportedFile, String> {
        request.options.validate().map_err(|e| e.to_string())?;
        let dest = FolderDest::new(request)?;
        let raw = is_raw(photo);
        // The open stack (the Edit screen) when there is one and the photo is
        // not RAW; else the saved record, as the plain export chooses.
        let saved;
        let open = match stack {
            Some(stack) if !raw => Some(stack),
            _ => {
                saved = match self.record(photo)? {
                    StackRecord::V1(stack) if !raw => Some(stack),
                    other => {
                        // RAW and version 2 or 3 records: the executor.
                        return self.export_executed(photo, stack, other, metadata, request, &dest);
                    }
                };
                saved.as_ref()
            }
        };
        match open {
            Some(stack) => self.export_v1(photo, stack, metadata, Some(&dest), &request.options),
            None => unreachable!("a saved version 1 record was just read"),
        }
    }

    fn export_html(
        &self,
        photos: &[(PathBuf, String)],
        request: &HtmlExportRequest,
    ) -> Result<HtmlExported, String> {
        self.export_html_site(photos, request)
    }

    fn make_poster(
        &self,
        photo: &Path,
        settings: &fotella_export::poster::PosterSettings,
    ) -> Result<Vec<PathBuf>, String> {
        settings.validate()?;
        let dir = photo
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let staging = std::env::temp_dir().join(format!(
            "fotella-poster-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
        let made = self.render_rgba(photo, &staging).and_then(|(w, h, rgba)| {
            fotella_export::poster::write_poster(w, h, &rgba, photo, dir, settings)
        });
        let _ = std::fs::remove_dir_all(&staging);
        made
    }

    /// A RAW photo with no stored record, or only an empty version 1 stack,
    /// opens as an empty version 5 record (version 3 with the parity kernels),
    /// so it is edited as one. A version 1
    /// RAW record whose history sections are flagged is returned as stored, so
    /// a save keeps those sections byte-identical; any other non-empty version
    /// 1 RAW record is also returned as stored, not migrated.
    fn load_record(&self, photo: &Path) -> Result<StackRecord, String> {
        let record = self.record(photo)?;
        // A photo with nothing stored yet starts its edits at render version 4,
        // the classic parity twin. A stack that holds edits or history keeps the
        // version it was stored under.
        let record = match record {
            StackRecord::V1(stack)
                if !stack.parity()
                    && stack.is_empty()
                    && stack.journal_is_empty()
                    && stack.redo_is_empty()
                    && stack.history_refusal().is_none() =>
            {
                StackRecord::V1(stack.with_parity(true))
            }
            // An empty version 3 record starts at version 5, its parity twin.
            // One that holds ops, history or a RAW recipe stays version 3.
            StackRecord::V3(stack)
                if stack.render_version() == RenderVersion::V3 && stack.holds_nothing() =>
            {
                StackRecord::V3(FinalCropStack::empty_parity())
            }
            record => record,
        };
        if is_raw(photo) {
            if let StackRecord::V1(stack) = &record {
                if stack.history_refusal().is_some() {
                    return Ok(record);
                }
                if stack.is_empty() {
                    return Ok(StackRecord::V3(FinalCropStack::empty_parity()));
                }
            }
        }
        Ok(record)
    }

    fn save_copy(&self, photo: &Path) -> Result<PathBuf, String> {
        self.save_a_copy(photo)
    }

    fn save_as_dialog(&self, photo: &Path) -> Result<Option<PathBuf>, String> {
        let mut dialog = rfd::FileDialog::new().set_title("Save As");
        if let Some(folder) = photo.parent().filter(|p| !p.as_os_str().is_empty()) {
            dialog = dialog.set_directory(folder);
        }
        if let Some(stem) = photo.file_stem() {
            let ext = photo.extension().map(|e| e.to_string_lossy().into_owned());
            dialog = dialog.set_file_name(format!(
                "{}-edited.{}",
                stem.to_string_lossy(),
                ext.as_deref().unwrap_or("jpg")
            ));
        }
        Ok(dialog
            .add_filter("JPEG image", &["jpg", "jpeg"])
            .save_file())
    }

    fn save_as(&self, photo: &Path, dest: &Path, replace: bool) -> Result<PathBuf, String> {
        SidecarEdits::save_as(self, photo, dest, replace)
    }

    fn save_in_place(&self, photo: &Path) -> Result<PathBuf, String> {
        SidecarEdits::save_in_place(self, photo)
    }

    fn revert_saved(&self, photo: &Path) -> Result<PathBuf, String> {
        SidecarEdits::revert_saved(self, photo)
    }

    fn has_saved_original(&self, photo: &Path) -> bool {
        SidecarEdits::has_saved_original(self, photo)
    }

    fn set_backend(&self, request: ComputeBackend) {
        *self.backend.lock().unwrap_or_else(|e| e.into_inner()) = request;
    }

    fn last_backend_record(&self) -> Option<BackendRecord> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Dispatch on the stored render version: version 1 through the byte
    /// renderer exactly as before, versions 2 and 3 through the governed plan
    /// (the render side refuses a version 3 record there, never rewriting it).
    fn export_saved(&self, photo: &Path, metadata: MetadataChoice) -> Result<PathBuf, String> {
        self.export_saved_reported(photo, metadata).map(|f| f.path)
    }

    fn export_saved_reported(
        &self,
        photo: &Path,
        metadata: MetadataChoice,
    ) -> Result<ExportedFile, String> {
        if is_raw(photo) {
            let record = match self.record(photo)? {
                StackRecord::V1(stack) => raw_record(photo, &stack)?,
                record => record,
            };
            return self.export_raw(photo, &record, metadata, None);
        }
        match self.record(photo)? {
            StackRecord::V1(stack) => self.export_reported(photo, &stack, metadata),
            record @ (StackRecord::V2(_) | StackRecord::V3(_)) => {
                self.export_v2(photo, &record, metadata, None)
            }
        }
    }
}

/// The record a RAW exports with when its sidecar holds a version 1 stack:
/// an empty one becomes an empty version 3 record, so the export runs the
/// governed executor over the shared decode. A non-empty one is refused: the
/// version 1 byte renderer runs on an ungoverned 8-bit full-resolution decode,
/// which a RAW does not have.
fn raw_record(photo: &Path, stack: &EditStack) -> Result<StackRecord, String> {
    if stack.is_empty() {
        Ok(StackRecord::V3(FinalCropStack::default()))
    } else {
        Err(format!(
            "{}: version 1 edits on a RAW photo are not exported yet; only an unedited RAW or a \
             version 2 or 3 record exports",
            photo.display()
        ))
    }
}

/// One attempt at an export name.
enum Attempt {
    /// The name was taken; try the next.
    Exists,
    /// The export failed with this message.
    Failed(String),
}

/// Where an Export dialog export goes: `<location>/<folder>/`, and the file
/// name stem when numbering renames the files.
struct FolderDest {
    /// `<location>/<folder_name>`, created when missing.
    dir: PathBuf,
    /// `<folder>-NNN` when numbering is on; `None` keeps the photo's own stem.
    numbered_stem: Option<String>,
}

impl FolderDest {
    fn new(request: &ExportRequest) -> Result<FolderDest, String> {
        let folder = request.options.folder_name.trim();
        let clean = !folder.is_empty()
            && folder != "."
            && folder != ".."
            && !folder.contains(['/', '\\', '\0']);
        if !clean {
            return Err("Type a folder name without slashes for the export".into());
        }
        Ok(FolderDest {
            dir: request.location.join(folder),
            numbered_stem: request
                .options
                .numbering
                .then(|| fotella_export::numbered_stem(folder, request.index)),
        })
    }
}

/// Choose the export directory and the first free name, and call `write` for
/// each name until one is free. A failed export removes the directory it
/// created.
///
/// With no `dest` the directory is the album's marked `fotella-exports` and
/// the names are `<stem>-fotella<n>.<ext>`. With a `dest` they are the Export
/// dialog's `<location>/<folder>/` and `<stem>.<ext>` (or `<folder>-NNN.<ext>`
/// when numbering). Either way a taken name is never replaced: the next free
/// `-2`, `-3`... suffix is used, as the album export always did.
fn write_export(
    photo: &Path,
    mut write: impl FnMut(&Path, ExportFormat, MetadataPolicy<'_>) -> Result<Durability, Attempt>,
    metadata: MetadataChoice,
    dest: Option<&FolderDest>,
) -> Result<ExportedFile, String> {
    let stem = photo
        .file_stem()
        .ok_or("photo has no file name")?
        .to_string_lossy();
    let album = photo.parent().ok_or("photo has no folder")?;
    let (exports, created) = if let Some(dest) = dest {
        let existed = dest.dir.is_dir();
        std::fs::create_dir_all(&dest.dir).map_err(|e| format!("{}: {e}", dest.dir.display()))?;
        (dest.dir.clone(), !existed)
    } else if is_export_directory(album) {
        // A photo already inside a marked export directory exports into that
        // directory; creating `fotella-exports` within it would nest forever.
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
            if dest.is_none() {
                let _ = std::fs::remove_file(exports.join(EXPORT_MARKER_NAME));
            }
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
        let name = match dest {
            None => format!("{stem}-fotella{suffix}.{ext}"),
            Some(d) => format!(
                "{}{suffix}.{ext}",
                d.numbered_stem.as_deref().unwrap_or(&stem)
            ),
        };
        let out = exports.join(name);
        match write(&out, format, policy) {
            Ok(durability) => {
                // WI-11 change 4: the watcher must not take the export for an
                // outside change. (An export directory is never watched
                // today, so this is the backstop for a later layout.)
                fotella_catalog::note_own_write(&out);
                return Ok(ExportedFile {
                    path: out,
                    durability,
                });
            }
            Err(Attempt::Exists) => continue,
            Err(Attempt::Failed(message)) => {
                discard(&exports);
                return Err(message);
            }
        }
    }
    Err(format!("{EXPORT_NAMES} exports of {stem} already exist"))
}

/// The durability an executed export's colour record reports. A post-rename
/// sync failure is `Unconfirmed` inside an `Ok` record, so it is never routed
/// through `write_export`'s failure arm.
fn exported_durability(output: fotella_edit::Output) -> Result<Durability, Attempt> {
    match output {
        fotella_edit::Output::Exported(record) => Ok(record.durability),
        _ => Err(Attempt::Failed(
            "the executed plan wrote no export".to_string(),
        )),
    }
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

/// The folder holding `photo` and the section name the photo is keyed by.
fn locate(photo: &Path) -> Result<(PathBuf, &str), String> {
    let name = photo
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no UTF-8 file name", photo.display()))?;
    let dir = match photo.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    Ok((dir, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fotella_edit::{FloatStack, Op};
    use std::ffi::OsStr;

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

    /// Opening a photo promotes an empty stack to version 4 in memory only.
    /// Neither `load` nor `load_record` writes a sidecar.
    #[test]
    fn loading_a_photo_with_no_edits_writes_no_sidecar() {
        let dir = tempdir("load-writes-nothing");
        let p = photo(&dir, "a.png");
        let store = SidecarEdits::new();
        let stack = store.load(&p).unwrap();
        assert!(stack.is_empty());
        match store.load_record(&p).unwrap() {
            StackRecord::V1(s) => assert!(s.parity() && s.is_empty()),
            other => panic!("expected an empty version 4 stack, got {other:?}"),
        }
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("a.png")], "{names:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An empty version 3 record opens at version 5; one that holds an op
    /// stays version 3.
    #[test]
    fn an_empty_version_3_record_opens_at_version_5_and_a_non_empty_one_stays() {
        let dir = tempdir("v3-to-v5");
        let empty = photo(&dir, "empty.png");
        let held = photo(&dir, "held.png");
        let store = SidecarEdits::new();
        store
            .save_record(&empty, &StackRecord::V3(FinalCropStack::default()))
            .unwrap();
        let mut stack = FinalCropStack::default();
        stack.set(Op::Exposure(0.3)).unwrap();
        store
            .save_record(&held, &StackRecord::V3(stack.clone()))
            .unwrap();
        let fresh = SidecarEdits::new();
        match fresh.load_record(&empty).unwrap() {
            StackRecord::V3(s) => {
                assert_eq!(s.render_version(), RenderVersion::V5);
                assert!(s.is_empty());
            }
            other => panic!("{other:?}"),
        }
        match fresh.load_record(&held).unwrap() {
            StackRecord::V3(s) => {
                assert_eq!(s.render_version(), RenderVersion::V3);
                assert_eq!(s.ops(), stack.ops());
            }
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn oversized_sidecar_surfaces_library_error_and_is_untouched() {
        let dir = tempdir("oversized-sidecar");
        let p = photo(&dir, "a.png");
        let sidecar = dir.join(FOTELLA_SIDECAR);
        let f = std::fs::File::create(&sidecar).unwrap();
        f.set_len(sidecar::MAX_SIDECAR_BYTES + 1).unwrap();
        drop(f);
        let before = std::fs::read(&sidecar).unwrap();
        let err = SidecarEdits::new().load(&p).unwrap_err();
        assert!(err.contains(FOTELLA_SIDECAR), "{err}");
        assert!(err.contains("untouched"), "{err}");
        let after = std::fs::read(&sidecar).unwrap();
        assert_eq!(before.len(), after.len());
        assert!(before == after, "the oversized sidecar changed");
        assert_eq!(
            std::fs::metadata(&sidecar).unwrap().len(),
            sidecar::MAX_SIDECAR_BYTES + 1
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Marks a re-executed test binary as the child of the edit-path panic
    /// harness; its value is the mode. A child never spawns, so the harness
    /// cannot recurse. [claude-code 2026-10-31]
    const PANIC_CHILD: &str = "FOTELLA_EDIT_PANIC_TEST_CHILD";
    /// The message the positive control's child panics with.
    const PLANTED: &str = "planted edit-path panic for the positive control";

    /// The child's work: install the core panic hook (which must pick up
    /// `FOTELLA_PANIC_LOG`), render a real edit for the preview, export it
    /// through the governed v1 export path, and check the export carries the
    /// edit. In `panic` mode it then panics on purpose, after the hook is
    /// installed. [claude-code 2026-10-31]
    fn panic_child(mode: &str) {
        let log = PathBuf::from(std::env::var_os(fotella_core::panic_log::PANIC_LOG_ENV).unwrap());
        assert_eq!(
            fotella_core::panic_log::install("edit-path-test"),
            Some(log.clone())
        );
        let dir = log.parent().unwrap();
        let p = photo(dir, "input.png");
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(1.0)).unwrap();
        let decoded = fotella_image::decode_file(&p).unwrap();
        let rendered = fotella_edit::apply(&stack, decoded.width, decoded.height, &decoded.rgba, 0);
        assert!(
            rendered.2[0] > decoded.rgba[0],
            "the preview render brightened the photo"
        );
        let output = SidecarEdits::new()
            .export(&p, &stack, MetadataChoice::Strip)
            .unwrap();
        let exported = fotella_image::decode_file(&output).unwrap();
        assert_eq!(
            (exported.width, exported.height),
            (decoded.width, decoded.height)
        );
        assert!(
            exported.rgba[0] > decoded.rgba[0],
            "the export carries the edit: {output:?}"
        );
        println!("EDIT-PATH child exported {}", output.display());
        if mode == "panic" {
            panic!("{PLANTED}");
        }
    }

    /// Re-run this test binary on `test` alone with the child marker set to
    /// `mode` and the panic log pointed into a fresh directory; return the
    /// child's status, its captured stdout and stderr, and the log path. The
    /// child's output is captured so the positive control's deliberate
    /// failure never prints a libtest `FAILED` into the parent's run.
    /// [claude-code 2026-10-31]
    fn run_panic_child(test: &str, mode: &str) -> (std::process::ExitStatus, String, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("fotella-panic-edit-{mode}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("panic.log");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture", "--test-threads=1"])
            .env(PANIC_CHILD, mode)
            .env(fotella_core::panic_log::PANIC_LOG_ENV, &log)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status, text, log)
    }

    /// The acceptance run: a child renders and exports a real edit with the
    /// core panic hook writing to `FOTELLA_PANIC_LOG`, and the log holds no
    /// record afterwards. Paired with [`edit_path_panic_log_positive_control`],
    /// which proves the same harness's log is written when the child panics,
    /// so an empty log here is not vacuous. [claude-code 2026-10-31]
    #[test]
    fn edit_path_panic_log() {
        if let Some(mode) = std::env::var_os(PANIC_CHILD) {
            return panic_child(&mode.to_string_lossy());
        }
        let (status, child, log) = run_panic_child("edits::tests::edit_path_panic_log", "clean");
        let records = fotella_core::panic_log::records(&log).unwrap();
        assert!(
            status.success(),
            "child failed: {status}\n{child}\npanic log records: {records:#?}"
        );
        assert!(
            child.contains("EDIT-PATH child exported "),
            "the child did not run the edit:\n{child}"
        );
        assert!(
            child.contains("1 passed") && child.contains("filtered out"),
            "{child}"
        );
        assert!(
            fotella_core::panic_log::is_empty_log(&log).unwrap(),
            "{records:#?}"
        );
        print!("{child}");
        println!(
            "EDIT-PATH panic log {} holds {} records",
            log.display(),
            records.len()
        );
        let _ = std::fs::remove_dir_all(log.parent().unwrap());
    }

    /// Positive control for [`edit_path_panic_log`]: the same child, run the
    /// same way, panics on purpose after the edit; the parent sees it fail and
    /// finds the planted message in the panic log the hook wrote.
    /// [claude-code 2026-10-31]
    #[test]
    fn edit_path_panic_log_positive_control() {
        if let Some(mode) = std::env::var_os(PANIC_CHILD) {
            return panic_child(&mode.to_string_lossy());
        }
        let (status, child, log) = run_panic_child(
            "edits::tests::edit_path_panic_log_positive_control",
            "panic",
        );
        assert!(!status.success(), "the child was meant to panic:\n{child}");
        assert!(
            child.contains("EDIT-PATH child exported "),
            "the child did not reach the edit:\n{child}"
        );
        assert!(
            !fotella_core::panic_log::is_empty_log(&log).unwrap(),
            "the hook wrote nothing to {}",
            log.display()
        );
        let records = fotella_core::panic_log::records(&log).unwrap();
        assert!(
            records
                .iter()
                .any(|r| r.header.starts_with("edit-path-test panic: pid ")
                    && r.text.ends_with(PLANTED)),
            "{records:#?}"
        );
        println!(
            "EDIT-PATH positive control: {} record(s), last: {}",
            records.len(),
            records.last().unwrap().text
        );
        let _ = std::fs::remove_dir_all(log.parent().unwrap());
    }

    #[test]
    fn an_edit_and_its_undo_survive_a_fresh_store_and_leave_other_files_untouched() {
        let dir = tempdir("persist");
        let p = photo(&dir, "a.png");
        std::fs::write(dir.join("notes.ini"), NOTES).unwrap();

        let mut stack = SidecarEdits::new().load(&p).unwrap();
        assert!(stack.is_empty() && stack.journal_is_empty());
        stack.set(Op::Exposure(1.5)).unwrap();
        SidecarEdits::new().save(&p, &stack).unwrap();
        drop(stack);

        // Nothing carried over but the file: a new store, a new read. The
        // record is in Fotella's sidecar and the other file is byte-identical.
        assert_eq!(
            std::fs::read(dir.join("notes.ini")).unwrap(),
            NOTES.as_bytes()
        );
        let text = std::fs::read_to_string(dir.join(FOTELLA_SIDECAR)).unwrap();
        assert!(text.contains("[fotella.edit:a.png]"), "{text}");
        assert!(
            !text.contains("star=") && !text.contains("Trip"),
            "nothing read from the other file:\n{text}"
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
        assert_eq!(
            std::fs::read(dir.join("notes.ini")).unwrap(),
            NOTES.as_bytes()
        );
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

    /// Another application's file in the folder, with INI keys of its own.
    /// Fotella must never read, create or modify it.
    const NOTES: &str = "[a.png]\r\nstar=yes\r\n[.album:x]\r\nname=Trip\r\n";

    /// `n` photos `p0.png`.. with a stack on every one in `.fotella.ini`, and
    /// a planted `notes.ini` beside them.
    fn folder_of(name: &str, n: usize) -> (PathBuf, Vec<PathBuf>) {
        let dir = tempdir(name);
        let mut ini = LosslessIni::parse("");
        let paths: Vec<PathBuf> = (0..n)
            .map(|i| {
                let file = format!("p{i}.png");
                fotella_edit::write_stack(&mut ini, &file, &exposure(0.5));
                photo(&dir, &file)
            })
            .collect();
        std::fs::write(dir.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();
        std::fs::write(dir.join("notes.ini"), NOTES).unwrap();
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
        // The load parsed `.fotella.ini` once; a save keeps what it wrote.
        assert_eq!(store.parses(), 1, "one parse of the sidecar");
        store.save(&paths[2], &exposure(2.0)).unwrap();
        assert_eq!(
            exposure_of(&store.load(&paths[2]).unwrap()),
            Some(Op::Exposure(2.0))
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
        std::fs::write(dir.join(FOTELLA_SIDECAR), "[p0.png]\nstar=yes\n").unwrap();
        assert!(store.load(&paths[0]).unwrap().is_empty());
        assert_eq!(store.parses(), 2);
        std::fs::remove_file(dir.join(FOTELLA_SIDECAR)).unwrap();
        assert!(store.load(&paths[0]).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn record_hash_reads_the_current_sidecar_and_returns_none_when_missing() {
        let dir = tempdir("record-hash");
        let p = photo(&dir, "a.png");
        let path = dir.join(FOTELLA_SIDECAR);
        let store = SidecarEdits::new();
        assert_eq!(store.record_hash(&p), None);

        let first = b"[a.png]\ncaption=first\n";
        std::fs::write(&path, first).unwrap();
        assert_eq!(store.record_hash(&p), Some(content_hash(first)));

        let outside = b"[a.png]\ncaption=outside\n";
        std::fs::write(&path, outside).unwrap();
        assert_eq!(store.record_hash(&p), Some(content_hash(outside)));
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
        std::fs::write(dir.join(FOTELLA_SIDECAR), bytes).unwrap();
        assert!(SidecarEdits::new().load(&p).is_err());
        assert!(SidecarEdits::new().save(&p, &EditStack::new()).is_err());
        assert_eq!(std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap(), bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_outside_write_of_equal_size_and_mtime_is_seen() {
        let (dir, paths) = folder_of("same-stat", 2);
        let store = SidecarEdits::new();
        store.save(&paths[0], &exposure(1.25)).unwrap();
        assert_eq!(
            exposure_of(&store.load(&paths[0]).unwrap()),
            Some(Op::Exposure(1.25))
        );
        let file = dir.join(FOTELLA_SIDECAR);
        let before = std::fs::read_to_string(&file).unwrap();
        let mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
        let after = before.replace("exposure=1.25", "exposure=1.75");
        assert_eq!(after.len(), before.len());
        assert_ne!(after, before);
        std::fs::write(&file, &after).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        let stat = std::fs::metadata(&file).unwrap();
        assert_eq!(
            (stat.modified().unwrap(), stat.len()),
            (mtime, before.len() as u64)
        );
        assert_eq!(
            exposure_of(&store.load(&paths[0]).unwrap()),
            Some(Op::Exposure(1.75))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_keeps_an_outside_change_made_since_the_cached_read() {
        let (dir, paths) = folder_of("reapply", 2);
        let store = SidecarEdits::new();
        store.save(&paths[0], &exposure(1.25)).unwrap();
        // Another writer changes the neighbour's record behind the cache.
        let outside = SidecarEdits::new();
        outside.save(&paths[1], &exposure(-1.5)).unwrap();
        store.save(&paths[0], &exposure(0.25)).unwrap();
        let fresh = SidecarEdits::new();
        assert_eq!(
            exposure_of(&fresh.load(&paths[0]).unwrap()),
            Some(Op::Exposure(0.25))
        );
        assert_eq!(
            exposure_of(&fresh.load(&paths[1]).unwrap()),
            Some(Op::Exposure(-1.5))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A save whose publish is stopped by the fault hook at each stage fails,
    /// leaves the planted `notes.ini` byte-identical, and a fresh store's
    /// next save converges: every photo's record reopens from `.fotella.ini`
    /// and the interrupted save's temp file is gone.
    #[test]
    fn a_save_stopped_at_every_publish_stage_converges_and_leaves_other_files_untouched() {
        for stage in [Stage::Staged, Stage::Published] {
            let (dir, paths) = folder_of(&format!("fault-{stage:?}"), 3);
            let sidecar_before = std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap();
            let hook: Arc<FaultHook> = Arc::new(move |s| {
                if s == stage {
                    Err("injected crash".into())
                } else {
                    Ok(())
                }
            });
            let faulty = SidecarEdits::new().with_fault(hook);
            let err = faulty.save(&paths[0], &exposure(1.0)).unwrap_err();
            assert!(err.contains("injected crash"), "{stage:?}: {err}");
            assert_eq!(
                std::fs::read(dir.join("notes.ini")).unwrap(),
                NOTES.as_bytes(),
                "{stage:?}"
            );
            if stage == Stage::Staged {
                assert_eq!(
                    std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap(),
                    sidecar_before,
                    "nothing is published at Staged"
                );
            }
            let store = SidecarEdits::new();
            store.save(&paths[0], &exposure(1.0)).unwrap();
            assert_eq!(
                std::fs::read(dir.join("notes.ini")).unwrap(),
                NOTES.as_bytes(),
                "{stage:?}"
            );
            let fresh = SidecarEdits::new();
            assert_eq!(
                exposure_of(&fresh.load(&paths[0]).unwrap()),
                Some(Op::Exposure(1.0))
            );
            for p in &paths[1..] {
                assert_eq!(
                    exposure_of(&fresh.load(p).unwrap()),
                    Some(Op::Exposure(0.5)),
                    "{stage:?}"
                );
            }
            assert!(!dir.read_dir().unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// A RAW photo opens as an empty version 5 record; a version 2 record
    /// with a develop recipe saved through `save_record` reopens equal in a
    /// fresh store and exports stripped through the RAW path.
    #[test]
    fn a_raw_version_2_record_survives_a_fresh_store_and_exports_stripped() {
        let dir = tempdir("raw-v2").canonicalize().unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/eos20d-raw.cr2");
        let p = dir.join("eos20d-raw.cr2");
        std::fs::copy(&fixture, &p).unwrap();
        let worker = crate::raw::worker_path();
        assert!(
            worker.is_file(),
            "no fotella-raw-worker at {}",
            worker.display()
        );
        let governor = fotella_core::PerformanceSettings::default()
            .memory_governor()
            .unwrap();
        let raw = Arc::new(RawSources::new(worker, governor.clone()));
        let store = SidecarEdits::with_governor(governor.clone()).with_raw(raw.clone());
        assert_eq!(
            store.load_record(&p).unwrap(),
            StackRecord::V3(FinalCropStack::empty_parity()),
            "a fresh RAW photo starts at version 5"
        );

        let recipe = raw.shared(&p).unwrap().recipe.clone().unwrap();
        let mut stack = FloatStack::new();
        stack.set(Op::Exposure(0.3)).unwrap();
        stack.set_raw_develop(Some(recipe));
        let record = StackRecord::V2(stack);
        store.save_record(&p, &record).unwrap();

        let fresh = SidecarEdits::with_governor(governor.clone()).with_raw(raw.clone());
        let back = fresh.load_record(&p).unwrap();
        assert_eq!(back, record);
        assert!(matches!(&back, StackRecord::V2(s) if s.raw_develop().is_some()));
        let out = fresh.export_saved(&p, MetadataChoice::Strip).unwrap();
        assert!(out.is_file(), "{}", out.display());
        for e in dir.read_dir().unwrap() {
            let name = e.unwrap().file_name();
            // WI-08: the sidecar lock file persists by design; leave it out.
            if name == ".fotella.ini.lock" || name == "fotella-albums.ini.lock" {
                continue;
            }
            assert!(
                [
                    OsStr::new("eos20d-raw.cr2"),
                    OsStr::new(FOTELLA_SIDECAR),
                    OsStr::new(EXPORT_DIR_NAME)
                ]
                .contains(&name.as_os_str()),
                "no other file is created: {name:?}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// WI-12: a refused export says which photo, what it needs, the budget,
    /// and where to raise it, and it leaves nothing on disk.
    #[test]
    fn memory_export_refusal_names_photo_budget_and_setting() {
        let dir = tempdir("memory-refusal");
        let p = dir.join("big.png");
        image::RgbImage::from_pixel(1000, 1000, image::Rgb([60, 60, 60]))
            .save(&p)
            .unwrap();
        let mut stack = EditStack::new();
        stack.set(Op::Straighten(45.0)).unwrap();
        // Room to decode (10 bytes a pixel) but not to straighten (about 15 MB).
        let edits = SidecarEdits::with_governor(MemoryGovernor::new(12_000_000).unwrap());
        let err = edits
            .export(&p, &stack, MetadataChoice::Keep)
            .expect_err("the render needs more than the budget");
        assert!(err.contains("1000 by 1000"), "{err}");
        assert!(err.contains("12000000"), "{err}");
        assert!(err.contains("raise the memory budget in Settings"), "{err}");
        assert!(!dir.join(EXPORT_DIR_NAME).exists(), "nothing written");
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
        assert!(
            !dir.join(FOTELLA_SIDECAR).exists(),
            "export writes no sidecar"
        );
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
        let mut ini = LosslessIni::default();
        write_record(&mut ini, "v2.png", &record);
        std::fs::write(dir.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();

        // The contiguous oracle, outside any budget.
        let decoded = fotella_image::decode_file(&p).unwrap();
        let linear =
            fotella_image::LinearImage::from_srgb8(decoded.width, decoded.height, &decoded.rgba)
                .unwrap();
        let source_id = fotella_edit::source_identity(&record, &p).unwrap_or(0);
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

    fn big_photo(dir: &Path, name: &str, w: u32, h: u32, shade: u8) -> PathBuf {
        let p = dir.join(name);
        image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([
                shade.wrapping_add((x * 3) as u8),
                shade.wrapping_add((y * 5) as u8),
                shade.wrapping_add(((x ^ y) * 7) as u8),
            ])
        })
        .save(&p)
        .unwrap();
        p
    }

    fn folder_request(
        location: &Path,
        options: fotella_export::ExportOptions,
        index: usize,
    ) -> ExportRequest {
        ExportRequest {
            options,
            location: location.to_path_buf(),
            index,
        }
    }

    /// E9: three photos with numbering on land as `Trip-001.jpg`,
    /// `Trip-002.jpg` and `Trip-003.jpg` in `<location>/Trip/`, resized to the
    /// long edge, with the open stack's edits applied and the watermark in the
    /// bottom right corner only.
    #[test]
    fn export_to_folder_numbers_resizes_watermarks_and_applies_edits() {
        let dir = tempdir("export-folder");
        let out = dir.join("out");
        let store = SidecarEdits::new();
        let photos: Vec<PathBuf> = (0..3)
            .map(|i| big_photo(&dir, &format!("p{i}.jpg"), 400, 300, 20 * i as u8))
            .collect();
        let options = fotella_export::ExportOptions {
            resize_long_edge: Some(200),
            jpeg_quality: 70,
            numbering: true,
            folder_name: "Trip".into(),
            ..Default::default()
        };
        let marked = fotella_export::ExportOptions {
            watermark: Some("Mine".into()),
            ..options.clone()
        };
        let mut written = Vec::new();
        for (i, p) in photos.iter().enumerate() {
            let f = store
                .export_to_folder(
                    p,
                    None,
                    MetadataChoice::Strip,
                    &folder_request(&out, marked.clone(), i + 1),
                )
                .unwrap();
            written.push(f.path);
        }
        let want: Vec<PathBuf> = ["Trip-001.jpg", "Trip-002.jpg", "Trip-003.jpg"]
            .iter()
            .map(|n| out.join("Trip").join(n))
            .collect();
        assert_eq!(written, want);
        let mut names: Vec<_> = std::fs::read_dir(out.join("Trip"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["Trip-001.jpg", "Trip-002.jpg", "Trip-003.jpg"]);
        assert!(
            !dir.join(EXPORT_DIR_NAME).exists(),
            "nothing beside the source"
        );

        let marked_img = image::open(&want[0]).unwrap().to_rgba8();
        assert_eq!((marked_img.width(), marked_img.height()), (200, 150));
        // The same photo without the watermark: only the bottom right differs.
        let plain_path = store
            .export_to_folder(
                &photos[0],
                None,
                MetadataChoice::Strip,
                &folder_request(
                    &out,
                    fotella_export::ExportOptions {
                        folder_name: "Plain".into(),
                        ..options.clone()
                    },
                    1,
                ),
            )
            .unwrap()
            .path;
        let plain_img = image::open(&plain_path).unwrap().to_rgba8();
        let mut differ = 0;
        for y in 0..150 {
            for x in 0..200 {
                if plain_img.get_pixel(x, y) != marked_img.get_pixel(x, y) {
                    differ += 1;
                    assert!(x >= 100 && y >= 112, "watermark pixel at ({x}, {y})");
                }
            }
        }
        assert!(differ > 50, "the watermark is in the file: {differ} pixels");
        // Quality 70 is not the default 90: the bytes differ from a default export.
        let default_path = store
            .export_to_folder(
                &photos[0],
                None,
                MetadataChoice::Strip,
                &folder_request(
                    &out,
                    fotella_export::ExportOptions {
                        folder_name: "Default".into(),
                        resize_long_edge: Some(200),
                        ..Default::default()
                    },
                    1,
                ),
            )
            .unwrap()
            .path;
        assert!(
            std::fs::metadata(&default_path).unwrap().len()
                > std::fs::metadata(&plain_path).unwrap().len(),
            "quality 90 is larger than quality 70"
        );

        // The open stack's edits are applied: exposure brightens the export.
        let bright = store
            .export_to_folder(
                &photos[1],
                Some(&exposure(1.0)),
                MetadataChoice::Strip,
                &folder_request(
                    &out,
                    fotella_export::ExportOptions {
                        folder_name: "Bright".into(),
                        ..Default::default()
                    },
                    1,
                ),
            )
            .unwrap()
            .path;
        let (dark, bright) = (
            image::open(&photos[1]).unwrap().to_rgb8(),
            image::open(bright).unwrap().to_rgb8(),
        );
        assert_eq!(
            (bright.width(), bright.height()),
            (400, 300),
            "original size by default"
        );
        let mean = |i: &image::RgbImage| {
            i.as_raw().iter().map(|&v| f64::from(v)).sum::<f64>() / i.as_raw().len() as f64
        };
        assert!(
            mean(&bright) > mean(&dark) + 10.0,
            "{} vs {}",
            mean(&bright),
            mean(&dark)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn dims(p: &Path) -> (u32, u32) {
        let i = image::open(p).unwrap();
        (i.width(), i.height())
    }

    /// E11: `prepare_email` writes each photo, shrunk to the long edge, under
    /// its own name into a new `fotella-email-<timestamp>` folder, and the
    /// originals stay byte-identical. A second call gets a second folder.
    #[test]
    fn prepare_email_resizes_into_a_fresh_folder_and_leaves_originals() {
        use fotella_ui::edit::{prepare_email_in, EditStore as _};
        let dir = tempdir("email-resize");
        let base = dir.join("tmp");
        std::fs::create_dir_all(&base).unwrap();
        let store = SidecarEdits::new();
        let photos = vec![
            big_photo(&dir, "a.png", 1024, 768, 10),
            big_photo(&dir, "b.png", 1024, 768, 90),
        ];
        let before: Vec<Vec<u8>> = photos.iter().map(|p| std::fs::read(p).unwrap()).collect();
        let files = prepare_email_in(&store, &base, &photos, Some(480), 90).unwrap();
        assert_eq!(files.len(), 2);
        let folder = files[0].parent().unwrap();
        assert_eq!(folder.parent().unwrap(), base, "inside the temp base");
        assert!(
            folder
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fotella-email-"),
            "{}",
            folder.display()
        );
        assert!(files.iter().all(|f| f.parent() == Some(folder)));
        let names: Vec<_> = files
            .iter()
            .map(|f| f.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["a.png", "b.png"], "original names");
        for f in &files {
            assert_eq!(dims(f), (480, 360), "{}", f.display());
        }
        for (p, bytes) in photos.iter().zip(&before) {
            assert_eq!(
                &std::fs::read(p).unwrap(),
                bytes,
                "{} untouched",
                p.display()
            );
        }
        assert_eq!(dims(&photos[0]), (1024, 768));
        let again = prepare_email_in(&store, &base, &photos[..1], Some(480), 90).unwrap();
        assert_ne!(again[0].parent(), Some(folder), "each call is a new folder");

        // The default entry point lands under the OS temp dir.
        let real = store.prepare_email(&photos[..1], Some(320), 90).unwrap();
        assert!(
            real[0].starts_with(std::env::temp_dir()),
            "{}",
            real[0].display()
        );
        assert_eq!(dims(&real[0]), (320, 240));
        let _ = std::fs::remove_dir_all(real[0].parent().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E11: an edited photo is mailed with its edits (different pixels from
    /// the unedited twin); Original keeps 1024x768; a 300x200 photo is not
    /// enlarged to 480.
    #[test]
    fn prepare_email_applies_edits_keeps_original_size_and_never_upscales() {
        use fotella_ui::edit::{prepare_email_in, EditStore as _};
        let dir = tempdir("email-edits");
        let base = dir.join("tmp");
        std::fs::create_dir_all(&base).unwrap();
        let store = SidecarEdits::new();
        let plain = big_photo(&dir, "plain.png", 1024, 768, 40);
        let edited = big_photo(&dir, "edited.png", 1024, 768, 40);
        store.save(&edited, &exposure(1.0)).unwrap();
        let small = big_photo(&dir, "small.png", 300, 200, 40);
        let out = prepare_email_in(
            &store,
            &base,
            &[plain.clone(), edited.clone(), small.clone()],
            Some(480),
            90,
        )
        .unwrap();
        let px = |p: &Path| image::open(p).unwrap().to_rgb8().into_raw();
        assert_eq!(dims(&out[1]), (480, 360));
        assert_ne!(
            px(&out[0]),
            px(&out[1]),
            "the saved edit is in the mailed copy"
        );
        assert_eq!(dims(&out[2]), (300, 200), "not enlarged");

        let orig = prepare_email_in(&store, &base, &[plain], None, 90).unwrap();
        assert_eq!(dims(&orig[0]), (1024, 768), "Original keeps the size");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Without numbering the photo's own name is kept, and a second export to
    /// the same folder never replaces the first: the next free `-2` name is
    /// used (today's album-export rule).
    #[test]
    fn export_to_folder_keeps_names_and_never_overwrites() {
        let dir = tempdir("export-folder-names");
        let out = dir.join("out");
        let store = SidecarEdits::new();
        let p = big_photo(&dir, "beach.jpg", 64, 48, 90);
        let request = folder_request(
            &out,
            fotella_export::ExportOptions {
                folder_name: "Beach".into(),
                ..Default::default()
            },
            1,
        );
        let first = store
            .export_to_folder(&p, None, MetadataChoice::Strip, &request)
            .unwrap()
            .path;
        assert_eq!(first, out.join("Beach").join("beach.jpg"));
        let before = std::fs::read(&first).unwrap();
        let second = store
            .export_to_folder(&p, None, MetadataChoice::Strip, &request)
            .unwrap()
            .path;
        assert_eq!(second, out.join("Beach").join("beach-2.jpg"));
        assert_eq!(
            std::fs::read(&first).unwrap(),
            before,
            "the first file is untouched"
        );

        for bad in ["", "..", "a/b"] {
            let request = folder_request(
                &out,
                fotella_export::ExportOptions {
                    folder_name: bad.into(),
                    ..Default::default()
                },
                1,
            );
            store
                .export_to_folder(&p, None, MetadataChoice::Strip, &request)
                .unwrap_err();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A version 2 record cannot take resize, watermark or a custom quality
    /// yet: the export says so and writes nothing, instead of exporting at
    /// full size. With the defaults it exports into the chosen folder.
    #[test]
    fn export_to_folder_refuses_pixel_options_on_a_version_2_record() {
        use fotella_edit::{write_record, FloatStack};
        let dir = tempdir("export-folder-v2");
        let out = dir.join("out");
        let p = photo(&dir, "v2.png");
        let record = StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.4)]).unwrap());
        let mut ini = LosslessIni::default();
        write_record(&mut ini, "v2.png", &record);
        std::fs::write(dir.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();
        let store = SidecarEdits::new();
        let asks = |options| folder_request(&out, options, 1);
        let resized = fotella_export::ExportOptions {
            resize_long_edge: Some(20),
            folder_name: "V2".into(),
            ..Default::default()
        };
        let err = store
            .export_to_folder(&p, None, MetadataChoice::Strip, &asks(resized))
            .unwrap_err();
        assert!(err.contains("not available"), "{err}");
        assert!(!out.join("V2").exists(), "nothing was created");
        let ok = fotella_export::ExportOptions {
            folder_name: "V2".into(),
            ..Default::default()
        };
        let done = store
            .export_to_folder(&p, None, MetadataChoice::Strip, &asks(ok))
            .unwrap();
        assert_eq!(done.path, out.join("V2").join("v2.png"));
        assert!(done.path.is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn html_request(out: &Path, template: fotella_export::html::HtmlTemplate) -> HtmlExportRequest {
        HtmlExportRequest {
            title: "Trip".into(),
            template,
            long_edge: 640,
            location: out.to_path_buf(),
            folder: "Site".into(),
        }
    }

    fn jpeg_size(path: &Path) -> (u32, u32) {
        let img = image::open(path).unwrap();
        (img.width(), img.height())
    }

    /// E10: two 1024x768 photos make `index.html` linking `target0.html` and
    /// `target1.html` (both exist), `style.css`, `images/` at 640x480 and
    /// `thumbnails/` at 154x116 (fit inside 154x118), and no `.picasa.ini`.
    /// A caption of `<b>&` is escaped in both pages.
    #[test]
    fn export_html_writes_pages_images_and_thumbnails() {
        use fotella_export::html::HtmlTemplate;
        let dir = tempdir("html-site");
        let out = dir.join("out");
        let store = SidecarEdits::new();
        let a = big_photo(&dir, "a.jpg", 1024, 768, 0);
        let b = big_photo(&dir, "b.jpg", 1024, 768, 40);
        let done = store
            .export_html(
                &[(a, "<b>&".into()), (b, "second".into())],
                &html_request(&out, HtmlTemplate::Grid),
            )
            .unwrap();
        let site = out.join("Site");
        assert_eq!(done.dir, site);
        assert_eq!(done.index, site.join("index.html"));
        let index = std::fs::read_to_string(site.join("index.html")).unwrap();
        assert!(index.contains("href=\"target0.html\"") && index.contains("href=\"target1.html\""));
        assert!(site.join("target0.html").is_file() && site.join("target1.html").is_file());
        assert!(std::fs::metadata(site.join("style.css")).unwrap().len() > 0);
        for name in ["a.jpg", "b.jpg"] {
            assert_eq!(jpeg_size(&site.join("images").join(name)), (640, 480));
            assert_eq!(jpeg_size(&site.join("thumbnails").join(name)), (154, 116));
        }
        assert!(
            index.contains("src=\"thumbnails/a.jpg\"")
                && index.contains("width=\"154\" height=\"116\"")
        );
        assert!(index.contains("&lt;b&gt;&amp;") && !index.contains("<b>&"));
        let t0 = std::fs::read_to_string(site.join("target0.html")).unwrap();
        assert!(t0.contains("&lt;b&gt;&amp;") && !t0.contains("<b>&"));
        assert!(t0.contains("src=\"images/a.jpg\""));
        assert!(!site.join(".picasa.ini").exists() && !site.join(".staging").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E10: a photo with a saved Sepia edit gives `images/` pixels that
    /// differ from the same photo exported unedited.
    #[test]
    fn export_html_applies_the_saved_edits() {
        use fotella_export::html::HtmlTemplate;
        let dir = tempdir("html-edit");
        let out = dir.join("out");
        let store = SidecarEdits::new();
        let plain = big_photo(&dir, "plain.jpg", 640, 480, 10);
        let edited = big_photo(&dir, "edited.jpg", 640, 480, 10);
        let mut stack = EditStack::default();
        stack.set(Op::Sepia(1.0)).unwrap();
        store.save(&edited, &stack).unwrap();
        store
            .export_html(
                &[(plain, "p".into()), (edited, "e".into())],
                &html_request(&out, HtmlTemplate::Grid),
            )
            .unwrap();
        let images = out.join("Site").join("images");
        let p = image::open(images.join("plain.jpg")).unwrap().to_rgb8();
        let e = image::open(images.join("edited.jpg")).unwrap().to_rgb8();
        assert_eq!((p.width(), p.height()), (e.width(), e.height()));
        let diff: u64 = p
            .as_raw()
            .iter()
            .zip(e.as_raw())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        assert!(
            diff > p.as_raw().len() as u64 * 3,
            "sepia must change the pixels: {diff}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn mad(a: &[u8], b: &[u8]) -> f64 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| f64::from(x.abs_diff(*y)))
            .sum::<f64>()
            / a.len() as f64
    }

    /// RGB bytes of the `(x, y, w, h)` crop of an RGBA render.
    fn crop_rgb(rgba: &[u8], width: u32, rect: (u32, u32, u32, u32)) -> Vec<u8> {
        let (x, y, w, h) = rect;
        let mut out = Vec::new();
        for row in y..y + h {
            for col in x..x + w {
                let at = (row as usize * width as usize + col as usize) * 4;
                out.extend_from_slice(&rgba[at..at + 3]);
            }
        }
        out
    }

    fn edited_poster_photo(dir: &Path) -> (SidecarEdits, PathBuf, Vec<u8>) {
        let store = SidecarEdits::new();
        let a = big_photo(dir, "a.jpg", 1024, 768, 0);
        let mut stack = EditStack::default();
        stack.set(Op::Sepia(1.0)).unwrap();
        store.save(&a, &stack).unwrap();
        let render = store.render_rgba(&a, dir).unwrap().2;
        (store, a, render)
    }

    /// E16: Set as Desktop renders the photo with its edits at full size to
    /// `fotella-desktop-<ts>.jpg`: the file decodes to the edited render (and
    /// is far from the unedited one), the unedited twin differs from the
    /// Sepia one, the original is untouched, and nothing else is left in the
    /// folder.
    #[test]
    fn prepare_desktop_writes_the_edited_render_to_a_stable_file() {
        use fotella_ui::edit::prepare_desktop_in;
        let dir = tempdir("desktop-render");
        let out = dir.join("data").join("desktop");
        let (store, edited, render) = edited_poster_photo(&dir);
        let plain = big_photo(&dir, "plain.jpg", 1024, 768, 0);
        let before = std::fs::read(&edited).unwrap();

        let e = prepare_desktop_in(&store, &out, &edited).unwrap();
        let p = prepare_desktop_in(&store, &out, &plain).unwrap();
        assert_ne!(e, p, "each call is a new name");
        for f in [&e, &p] {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            assert_eq!(f.parent(), Some(out.as_path()));
            assert!(
                name.starts_with("fotella-desktop-") && name.ends_with(".jpg"),
                "{name}"
            );
        }
        let mut names: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .map(|d| d.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names.len(), 2, "no work folder left behind: {names:?}");

        let got = image::open(&e).unwrap().to_rgb8();
        assert_eq!((got.width(), got.height()), (1024, 768), "full size");
        let want: Vec<u8> = render.chunks(4).flat_map(|px| px[..3].to_vec()).collect();
        let unedited = image::open(&plain).unwrap().to_rgb8().into_raw();
        let plain_out = image::open(&p).unwrap().to_rgb8().into_raw();
        assert!(
            mad(got.as_raw(), &want) < 3.0,
            "matches the edited render: {}",
            mad(got.as_raw(), &want)
        );
        assert!(
            mad(got.as_raw(), &unedited) > 8.0,
            "Sepia moved the pixels: {}",
            mad(got.as_raw(), &unedited)
        );
        assert!(
            mad(&plain_out, &unedited) < 3.0,
            "the unedited photo stays itself"
        );
        assert_ne!(got.as_raw(), &plain_out, "edited differs from unedited");
        assert_eq!(
            std::fs::read(&edited).unwrap(),
            before,
            "the original is untouched"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E12: Make a Poster at the default 2x2 writes exactly `0-0-a.jpg`,
    /// `0-1-a.jpg`, `1-0-a.jpg`, `1-1-a.jpg` beside the source, each 512x384,
    /// each within JPEG tolerance (MAD < 3) of its crop of the edited render,
    /// and the original is byte-identical afterwards.
    #[test]
    fn make_poster_2x2_writes_the_four_picasa_named_tiles() {
        use fotella_export::poster::{tile_rect, PosterSettings};
        let dir = tempdir("poster-2x2");
        let (store, a, render) = edited_poster_photo(&dir);
        let before = std::fs::read(&a).unwrap();
        let before_sidecar = std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap();
        let settings = PosterSettings::default();
        let written = store.make_poster(&a, &settings).unwrap();
        let names: Vec<String> = written
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["0-0-a.jpg", "0-1-a.jpg", "1-0-a.jpg", "1-1-a.jpg"]);
        let mut listed: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".jpg") && n != "a.jpg")
            .collect();
        listed.sort();
        assert_eq!(listed, names, "exactly four tiles, nothing else");
        for (i, path) in written.iter().enumerate() {
            let (r, c) = (i as u32 / 2, i as u32 % 2);
            let tile = image::open(path).unwrap().to_rgb8();
            assert_eq!((tile.width(), tile.height()), (512, 384));
            let want = crop_rgb(&render, 1024, tile_rect(1024, 768, &settings, r, c));
            let m = mad(tile.as_raw(), &want);
            assert!(m < 3.0, "tile {r}-{c} MAD {m}");
        }
        assert_eq!(
            std::fs::read(&a).unwrap(),
            before,
            "the original is unchanged"
        );
        assert_eq!(
            std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap(),
            before_sidecar
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E12: a 3x3 poster writes nine tiles of 341x256 (1024/3, 768/3 floored
    /// by the grid edges), named row-col-stem.
    #[test]
    fn make_poster_3x3_writes_nine_tiles() {
        use fotella_export::poster::PosterSettings;
        let dir = tempdir("poster-3x3");
        let (store, a, _) = edited_poster_photo(&dir);
        let written = store
            .make_poster(
                &a,
                &PosterSettings {
                    grid: 3,
                    overlap_percent: 0,
                },
            )
            .unwrap();
        assert_eq!(written.len(), 9);
        for r in 0..3 {
            for c in 0..3 {
                let p = dir.join(format!("{r}-{c}-a.jpg"));
                assert!(written.contains(&p), "{}", p.display());
                let (w, h) = jpeg_size(&p);
                assert!((340..=342).contains(&w) && h == 256, "{w}x{h}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E12: a 10% overlap makes the tiles larger (538x404 at 2x2) and the
    /// strip two neighbours share has equal pixels in both (MAD < 3).
    #[test]
    fn make_poster_overlap_enlarges_tiles_and_shares_equal_edges() {
        use fotella_export::poster::{tile_rect, PosterSettings};
        let dir = tempdir("poster-overlap");
        let (store, a, render) = edited_poster_photo(&dir);
        let settings = PosterSettings {
            grid: 2,
            overlap_percent: 10,
        };
        store.make_poster(&a, &settings).unwrap();
        let t00 = image::open(dir.join("0-0-a.jpg")).unwrap().to_rgb8();
        let t01 = image::open(dir.join("0-1-a.jpg")).unwrap().to_rgb8();
        let t10 = image::open(dir.join("1-0-a.jpg")).unwrap().to_rgb8();
        assert_eq!((t00.width(), t00.height()), (538, 404));
        assert!(t00.width() > 512 && t00.height() > 384);
        // Columns 486..538 of tile 0-0 are columns 0..52 of tile 0-1.
        let strip = |t: &image::RgbImage, x0: u32, x1: u32, y1: u32| {
            let mut v = Vec::new();
            for y in 0..y1 {
                for x in x0..x1 {
                    v.extend_from_slice(&t.get_pixel(x, y).0);
                }
            }
            v
        };
        assert_eq!(tile_rect(1024, 768, &settings, 0, 1).0, 486);
        let left = strip(&t00, 486, 538, 404);
        let right = strip(&t01, 0, 52, 404);
        assert!(mad(&left, &right) < 3.0, "shared vertical strip differs");
        // Rows 364..404 of tile 0-0 are rows 0..40 of tile 1-0.
        let rows = |t: &image::RgbImage, y0: u32, y1: u32| {
            let mut v = Vec::new();
            for y in y0..y1 {
                for x in 0..538 {
                    v.extend_from_slice(&t.get_pixel(x, y).0);
                }
            }
            v
        };
        assert!(
            mad(&rows(&t00, 364, 404), &rows(&t10, 0, 40)) < 3.0,
            "shared horizontal strip differs"
        );
        let want = crop_rgb(&render, 1024, tile_rect(1024, 768, &settings, 0, 0));
        assert!(mad(t00.as_raw(), &want) < 3.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E12: a `0-0-a.jpg` that exists is never overwritten. The whole set
    /// moves to the stem `a-2` (`0-0-a-2.jpg` ...) and the old file keeps its
    /// bytes; a second poster then uses `a-3`.
    #[test]
    fn make_poster_never_overwrites_and_uses_the_next_free_stem() {
        use fotella_export::poster::PosterSettings;
        let dir = tempdir("poster-exists");
        let (store, a, _) = edited_poster_photo(&dir);
        std::fs::write(dir.join("0-0-a.jpg"), b"mine").unwrap();
        let first = store.make_poster(&a, &PosterSettings::default()).unwrap();
        assert_eq!(std::fs::read(dir.join("0-0-a.jpg")).unwrap(), b"mine");
        let names: Vec<String> = first
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["0-0-a-2.jpg", "0-1-a-2.jpg", "1-0-a-2.jpg", "1-1-a-2.jpg"]
        );
        assert!(
            !dir.join("0-1-a.jpg").exists(),
            "the first set was not partly written"
        );
        let second = store.make_poster(&a, &PosterSettings::default()).unwrap();
        assert!(second[0].ends_with("0-0-a-3.jpg"));
        assert_eq!(std::fs::read(dir.join("0-0-a.jpg")).unwrap(), b"mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E12: invalid settings are refused and write nothing.
    #[test]
    fn make_poster_refuses_bad_settings() {
        use fotella_export::poster::PosterSettings;
        let dir = tempdir("poster-bad");
        let (store, a, _) = edited_poster_photo(&dir);
        assert!(store
            .make_poster(
                &a,
                &PosterSettings {
                    grid: 5,
                    overlap_percent: 0
                }
            )
            .is_err());
        assert!(store
            .make_poster(
                &a,
                &PosterSettings {
                    grid: 2,
                    overlap_percent: 90
                }
            )
            .is_err());
        assert!(!dir.join("0-0-a.jpg").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E10: the slideshow template's photo pages link previous and next.
    #[test]
    fn export_html_slideshow_pages_link_previous_and_next() {
        use fotella_export::html::HtmlTemplate;
        let dir = tempdir("html-slides");
        let out = dir.join("out");
        let store = SidecarEdits::new();
        let photos: Vec<(PathBuf, String)> = (0..3)
            .map(|i| {
                (
                    big_photo(&dir, &format!("s{i}.jpg"), 200, 100, i as u8),
                    format!("c{i}"),
                )
            })
            .collect();
        store
            .export_html(&photos, &html_request(&out, HtmlTemplate::Slideshow))
            .unwrap();
        let t1 = std::fs::read_to_string(out.join("Site").join("target1.html")).unwrap();
        assert!(t1.contains("class=\"prev\" href=\"target0.html\""));
        assert!(t1.contains("class=\"next\" href=\"target2.html\""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E10: an existing folder is never reused: the site goes to `Site-2` and
    /// every file already in `Site` is byte-identical afterwards.
    #[test]
    fn export_html_uses_the_next_free_folder_and_touches_nothing() {
        use fotella_export::html::HtmlTemplate;
        let dir = tempdir("html-exists");
        let out = dir.join("out");
        let taken = out.join("Site");
        std::fs::create_dir_all(&taken).unwrap();
        std::fs::write(taken.join("index.html"), b"mine").unwrap();
        std::fs::write(taken.join("style.css"), b"keep").unwrap();
        let store = SidecarEdits::new();
        let a = big_photo(&dir, "a.jpg", 100, 80, 0);
        let first = store
            .export_html(
                &[(a.clone(), "a".into())],
                &html_request(&out, HtmlTemplate::Grid),
            )
            .unwrap();
        assert_eq!(first.dir, out.join("Site-2"));
        let second = store
            .export_html(&[(a, "a".into())], &html_request(&out, HtmlTemplate::Grid))
            .unwrap();
        assert_eq!(second.dir, out.join("Site-3"));
        assert_eq!(std::fs::read(taken.join("index.html")).unwrap(), b"mine");
        assert_eq!(std::fs::read(taken.join("style.css")).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(&taken).unwrap().count(), 2);
        // A small photo is not scaled up: images and thumbnails keep 100x80.
        assert_eq!(
            jpeg_size(&first.dir.join("images").join("a.jpg")),
            (100, 80)
        );
        std::fs::remove_dir_all(&dir).unwrap();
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
        let mut ini = LosslessIni::default();
        write_record(&mut ini, "v2.png", &record);
        std::fs::write(dir.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();
        let store = SidecarEdits::new();
        assert_eq!(store.load_record(&p).unwrap(), record);
        assert!(store.load(&p).is_err());
        let v1 = photo(&dir, "v1.png");
        store.save(&v1, &exposure(0.5)).unwrap();
        assert_eq!(
            store.load_record(&v1).unwrap(),
            StackRecord::V1(store.load(&v1).unwrap())
        );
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
        let mut ini = LosslessIni::default();
        write_record(&mut ini, "v2.png", &record);
        std::fs::write(dir.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();
        let store = SidecarEdits::new();
        assert!(
            store.last_backend_record().is_none(),
            "nothing exported yet"
        );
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
        assert!(nodes
            .nodes
            .iter()
            .skip(1)
            .all(|n| n.ran == Ran::CpuCanonical));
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
        let mut ini = LosslessIni::default();
        write_record(&mut ini, "wide.tif", &record);
        std::fs::write(dir.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();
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
            fotella_image::decode_bytes(&jpeg, "reference.jpg")
                .unwrap()
                .rgba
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
        assert_eq!(
            got.rgba, want,
            "the export is the render of the 16-bit samples"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A second export cannot wait unboundedly: with an Exclusive holder on
    /// the store's governor, a version 2 export is refused within the
    /// admission bound with a readable message, and leaves no file.
    #[test]
    fn an_export_behind_an_exclusive_holder_fails_within_the_bound() {
        let dir = tempdir("admission-bound");
        let p = dir.join("a.png");
        image::RgbImage::from_pixel(40, 20, image::Rgb([60, 60, 60]))
            .save(&p)
            .unwrap();
        let record =
            StackRecord::V2(fotella_edit::FloatStack::from_ops(vec![Op::Exposure(0.4)]).unwrap());
        let mut ini = LosslessIni::default();
        fotella_edit::write_record(&mut ini, "a.png", &record);
        std::fs::write(dir.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();
        let wait = Duration::from_millis(300);
        let store = SidecarEdits::new().with_admission_wait(wait);
        // Another thread holds the job gate, as a second export would.
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let governor = store.governor.clone();
        let holder = std::thread::spawn(move || {
            let permit = governor
                .admit(
                    AdmissionRequest {
                        peak_bytes: 1 << 20,
                        mode: AdmissionMode::Exclusive,
                    },
                    &CancelToken::new(),
                )
                .unwrap();
            held_tx.send(()).unwrap();
            let _ = release_rx.recv();
            drop(permit);
        });
        held_rx.recv().unwrap();
        let started = Instant::now();
        let err = store
            .export_saved(&p, MetadataChoice::Strip)
            .expect_err("the exclusive holder keeps the export out");
        let took = started.elapsed();
        assert!(took < wait + Duration::from_secs(2), "{took:?}");
        assert!(
            err.contains("did not get its turn at the memory gate"),
            "{err}"
        );
        assert!(err.contains("timed out"), "{err}");
        assert!(
            !dir.join(EXPORT_DIR_NAME).exists(),
            "no directory is left behind"
        );
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        store
            .export_saved(&p, MetadataChoice::Strip)
            .expect("once the holder is gone the same export runs");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Export a version 2 Exposure stack of `name` (already written in
    /// `dir`) and return the exported RGBA8 and the decode row's name. A PNG
    /// exports as PNG, so the bytes compare exactly.
    fn export_png_v2(dir: &Path, name: &str, record: &StackRecord) -> (Vec<u8>, &'static str) {
        let mut ini = LosslessIni::default();
        fotella_edit::write_record(&mut ini, name, record);
        std::fs::write(dir.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();
        let store = SidecarEdits::new();
        let out = store
            .export_saved(&dir.join(name), MetadataChoice::Strip)
            .unwrap();
        let nodes = store.last_backend_record().unwrap();
        nodes.check().unwrap();
        (
            fotella_image::decode_file(&out).unwrap().rgba,
            nodes.nodes[0].decl.name,
        )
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
        let out = dir.join(if format == ExportFormat::Png {
            "reference.png"
        } else {
            "reference.jpg"
        });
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
        let rgba16: Vec<u16> = img
            .pixels()
            .flat_map(|p| [p[0], p[1], p[2], 65535])
            .collect();
        let narrowed: Vec<u16> = rgba16.iter().map(|v| (v >> 8) * 257).collect();
        let srgb = SourceColour::AssumedSrgb;
        let lin16 = |s: &[u16]| fotella_image::LinearImage::from_srgb16(w, h, s).unwrap();
        let want = export_reference(&deep, &record, lin16(&rgba16), &srgb, png);
        let eight = export_reference(&deep, &record, lin16(&narrowed), &srgb, png);
        assert_ne!(want, eight, "the fixture must separate 16-bit from 8-bit");
        assert_eq!(got, want, "the export is the render of the 16-bit samples");

        let rgb: Vec<u8> = (0..w * h)
            .flat_map(|i| [200, 100 + (i % 50) as u8, 50])
            .collect();
        let p3 = fotella_image::Profile::builtin(fotella_image::BuiltinProfile::DisplayP3);
        let mut encoded = Vec::new();
        let mut enc = image::codecs::png::PngEncoder::new(&mut encoded);
        enc.set_icc_profile(p3.icc_bytes().to_vec()).unwrap();
        enc.write_image(&rgb, w, h, ExtendedColorType::Rgb8)
            .unwrap();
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
        let rgba: Vec<u8> = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        let lin8 = fotella_image::LinearImage::from_srgb8(w, h, &rgba).unwrap();
        let as_srgb = export_reference(&tagged, &record, lin8, &srgb, png);
        assert_ne!(
            want, as_srgb,
            "Display P3 and sRGB readings of these bytes differ"
        );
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
        let record =
            StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.4), Op::Sharpen(0.7)]).unwrap());
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 3, y as u8 * 5, 90]))
            .save(dir.join("flat.png"))
            .unwrap();
        image::RgbaImage::from_fn(40, 30, |x, y| {
            image::Rgba([x as u8 * 6, 70, y as u8 * 8, 128 + x as u8])
        })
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
        let stored: Vec<u8> = (0..24u32 * 16)
            .flat_map(|i| [(i % 24) as u8 * 9, (i / 24) as u8 * 13, 60])
            .collect();
        let mut rotated = Vec::new();
        {
            use image::ImageEncoder;
            let mut enc = image::codecs::png::PngEncoder::new(&mut rotated);
            enc.set_exif_metadata(exif).unwrap();
            enc.write_image(&stored, 24, 16, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        std::fs::write(dir.join("rotated.png"), &rotated).unwrap();
        assert_eq!(
            fotella_image::decode_file(dir.join("rotated.png"))
                .unwrap()
                .orientation,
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
            let lin =
                fotella_image::LinearImage::from_srgb8(old.width, old.height, &old.rgba).unwrap();
            let format = if name.ends_with(".png") {
                ExportFormat::Png
            } else {
                ExportFormat::Jpeg
            };
            let want = export_reference(
                &file,
                &record,
                lin,
                &fotella_image::SourceColour::AssumedSrgb,
                format,
            );
            let export = tempdir(&format!("v2-untagged-{name}"));
            std::fs::copy(&file, export.join(name)).unwrap();
            let (got, row) = export_png_v2(&export, name, &record);
            assert_eq!(row, decode, "{name}");
            assert_eq!(
                got, want,
                "{name}: the contract path exports the RGBA8 path's bytes"
            );
            std::fs::remove_dir_all(&export).ok();
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
