//! The RAW route: one isolated worker decode per photo, shared by the grid
//! thumbnail, the lightbox preview and export.
//!
//! A file whose extension maps to [`DecodeCapability::RawWorker`] is never
//! decoded in this process. [`RawSources::shared`] runs
//! [`IsolatedRawDecoder::decode_source`], which parses the file in the
//! separate `fotella-raw-worker` executable and returns its frame behind the
//! still decoder contract as a [`DecodedSource`]. The result is kept, keyed
//! by path, modification time and length, and every route develops from that
//! one result: [`RawSources::screen`] for the thumbnail and the lightbox, and
//! `SidecarEdits`'s RAW export (src/edits.rs) for export. Concurrent requests
//! for one photo decode once: the second waits on the first's slot.
//!
//! What the worker returns, stated plainly: the sensor samples as stored,
//! normally an undemosaiced CFA mosaic in sensor order, with the file's black
//! and white levels, as-shot white balance and colour matrices. Nothing in it
//! is developed. Each route develops it here with the engine-free
//! `fotella_image::raw` develop, which is pixel arithmetic on the returned
//! frame and reads no file: levels, white balance, bilinear demosaic, the
//! camera matrix to linear Rec.709 and the orientation, through
//! [`RawTileSource`]. The screen routes area-average that develop to their
//! size and encode it to sRGB; export renders it at full resolution through
//! the version 2 executor. No ICC profile is read from a RAW file, so its
//! colour is recorded as [`fotella_image::SourceColour::CameraMatrix`], never
//! as an assumed sRGB source.
//!
//! Budget: the decoder is built with the application's one governor
//! ([`IsolatedRawDecoder::with_governor`]), so the worker's probe and decode
//! reservations and the kept frame's lease all come from it. The kept frames
//! are evictable: [`RawSources`] is registered as pressure relief, and a
//! route already using a frame keeps it alive until it finishes.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use fotella_core::{MemoryGovernor, MemoryKind};
use fotella_image::raw::{plan, RawDevelopRecipe, SampleLayout};
use fotella_image::{
    DecodeCapability, DecodedSource, IsolatedRawDecoder, RawDecodeError, RawTileSource,
    WorkerLimits, WorkerReport,
};
use fotella_ui::loader::{Decoded, SourceDecode};

/// Decoded RAW frames kept for the routes, most recent first. Two covers a
/// photo's thumbnail, lightbox and export plus the photo stepped to next.
const KEEP: usize = 2;

/// Tile edge the screen develop reads its source in.
const READ_EDGE: u32 = 256;

/// Whether `path` is a RAW the isolated worker decodes, by extension, as the
/// catalog records it.
pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .and_then(fotella_image::decode_capability_for_extension)
        == Some(DecodeCapability::RawWorker)
}

/// Where the worker executable is: `FOTELLA_RAW_WORKER` when set, else
/// `fotella-raw-worker` beside this executable or one directory up (cargo
/// puts test binaries in `target/<profile>/deps`). When neither exists the
/// path beside the executable is returned, so the spawn error names it.
pub fn worker_path() -> PathBuf {
    if let Some(p) = std::env::var_os("FOTELLA_RAW_WORKER") {
        return PathBuf::from(p);
    }
    let name = format!("fotella-raw-worker{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().ok();
    let dir = exe.as_deref().and_then(Path::parent);
    let beside = dir.map(|d| d.join(&name));
    let above = dir.and_then(Path::parent).map(|d| d.join(&name));
    [beside.clone(), above]
        .into_iter()
        .flatten()
        .find(|p| p.is_file())
        .or(beside)
        .unwrap_or_else(|| PathBuf::from(name))
}

/// One worker decode, as every route uses it.
pub struct RawShared {
    stat: (Option<SystemTime>, u64),
    /// The contract result the worker's frame was put behind.
    pub source: DecodedSource,
    /// The supervised run's measurements, its decode run number included.
    pub report: WorkerReport,
    /// The as-shot develop decisions for the frame, or why it cannot be
    /// developed. Planned once here, so every route develops alike.
    pub recipe: Result<RawDevelopRecipe, String>,
    engine: &'static str,
}

impl RawShared {
    /// The worker's decode run number for this result.
    pub fn run(&self) -> u64 {
        self.report.decode_run.unwrap_or(0)
    }

    /// The record a route that used this decode reports: the decoder, what it
    /// returned, how `route` developed it, and the contract's diagnostics.
    pub fn note(&self, route: &str) -> Arc<SourceDecode> {
        let identity = self
            .report
            .decoder_identity
            .map_or("unknown decoder", |d| d.wire());
        let frame = match self.source.raw_frame() {
            Some(f) => match &f.layout {
                SampleLayout::Cfa(p) => format!(
                    "an undemosaiced {} CFA mosaic of {}-bit samples (white level {:?}), {} x {} in \
                     sensor order",
                    p.name, f.bits_per_sample, f.white_levels, f.width, f.height
                ),
                SampleLayout::LinearRaw => format!(
                    "a {}-bit three-channel sensor-linear frame, {} x {}, not developed",
                    f.bits_per_sample, f.width, f.height
                ),
                SampleLayout::BlackIsZero => format!(
                    "{}-bit monochrome sensor data, {} x {}",
                    f.bits_per_sample, f.width, f.height
                ),
            },
            None => "no RAW frame".to_string(),
        };
        let develop = match &self.recipe {
            Ok(r) => format!(
                "developed in this process from that frame: levels, {:?} white balance, {:?} demosaic, \
                 {:?} camera matrix to linear Rec.709, orientation {}",
                r.wb_source, r.demosaic, r.matrix_rule, r.orientation
            ),
            Err(e) => format!("not developed: {e}"),
        };
        let diagnostics = if self.source.diagnostics.is_empty() {
            "none".to_string()
        } else {
            self.source
                .diagnostics
                .iter()
                .map(|d| d.text.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        };
        Arc::new(SourceDecode {
            run: self.run(),
            detail: format!(
                "{identity} by {} in the isolated worker, which returned {frame}; {develop}; {route}; \
                 decoder diagnostics: {diagnostics}",
                self.engine
            ),
        })
    }
}

/// What an output plan needs to know about one RAW before admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawOutputProbe {
    /// The developed size, after the as-shot orientation.
    pub width: u32,
    pub height: u32,
    /// Bytes the decoded frame keeps leased while it is developed.
    pub retained_bytes: u64,
    /// The most the decode leased at once, the worker's authorized bytes.
    pub decode_bytes: u64,
    /// The as-shot EXIF orientation that `width` and `height` follow.
    pub orientation: u8,
}

/// Whether an EXIF orientation swaps the two sides (`5..=8`).
fn swaps_sides(orientation: u8) -> bool {
    (5..=8).contains(&orientation)
}

impl RawOutputProbe {
    /// The developed size under a stored recipe's `orientation`. The develop
    /// size depends only on the frame and the orientation, so a stored
    /// recipe that turns the photo a quarter swaps the as-shot sides.
    pub fn size_for(&self, orientation: u8) -> (u32, u32) {
        if swaps_sides(orientation) == swaps_sides(self.orientation) {
            (self.width, self.height)
        } else {
            (self.height, self.width)
        }
    }
}

type Slot = Arc<Mutex<Option<Arc<RawShared>>>>;

/// The application's RAW decodes: the isolated decoder under the one
/// governor, and the few decodes the routes are sharing.
/// The start of the library notice and of every RAW row's reason when the
/// worker failed its startup handshake (WI-34).
pub const RAW_UNAVAILABLE: &str = "RAW support unavailable";

/// How long startup waits for the worker's version answer.
pub const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Compare the worker's answer to `version` with the line this build
/// expects. Pure, so every platform tests the mismatch without a worker.
pub fn compare_handshake(answer: &str) -> Result<(), String> {
    let got = answer.trim();
    let want = fotella_image::RAW_WORKER_HANDSHAKE;
    if got == want {
        Ok(())
    } else if got.is_empty() {
        Err("the RAW worker gave no version answer".into())
    } else {
        Err(format!(
            "the RAW worker is a different version: it answered \"{got}\", this Fotella expects \"{want}\""
        ))
    }
}

/// Ask `worker` for its version and compare the answer. A missing file, a
/// worker that refuses the `version` command (one built before the
/// handshake), a hang past `timeout` and a different version each return
/// the reason in words.
pub fn handshake(worker: &Path, timeout: std::time::Duration) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    if !worker.is_file() {
        return Err(format!(
            "fotella-raw-worker not found at {}",
            worker.display()
        ));
    }
    let mut child = Command::new(worker)
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start the RAW worker {}: {e}", worker.display()))?;
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "the RAW worker did not answer the version handshake within {} ms",
                    timeout.as_millis()
                ));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(e) => return Err(format!("cannot wait for the RAW worker: {e}")),
        }
    };
    let read = |pipe: Option<&mut dyn Read>| {
        let mut text = String::new();
        if let Some(p) = pipe {
            let _ = p.read_to_string(&mut text);
        }
        text
    };
    let out = read(child.stdout.as_mut().map(|p| p as &mut dyn Read));
    if !status.success() {
        let err = read(child.stderr.as_mut().map(|p| p as &mut dyn Read));
        return Err(format!(
            "the RAW worker refused the version handshake ({status}): {}. It is older than this Fotella",
            err.trim()
        ));
    }
    compare_handshake(&out)
}

pub struct RawSources {
    worker: PathBuf,
    /// Why RAW support is off, from the startup handshake. Every RAW
    /// decode then refuses with it.
    unavailable: Option<String>,
    decoder: IsolatedRawDecoder,
    governor: MemoryGovernor,
    slots: Mutex<Slots>,
}

#[derive(Default)]
struct Slots {
    by_path: HashMap<PathBuf, Slot>,
    /// Paths most recently used first.
    order: VecDeque<PathBuf>,
}

impl RawSources {
    /// Decode through `worker` under `governor`, the application's.
    pub fn new(worker: PathBuf, governor: MemoryGovernor) -> RawSources {
        RawSources {
            worker: worker.clone(),
            unavailable: None,
            decoder: IsolatedRawDecoder::with_governor(
                worker,
                WorkerLimits::default(),
                governor.clone(),
            ),
            governor,
            slots: Mutex::default(),
        }
    }

    /// Turn RAW support off with `reason`, the startup handshake's
    /// failure. Every RAW decode then refuses with the notice.
    pub fn with_unavailable(mut self, reason: Option<String>) -> RawSources {
        self.unavailable = reason;
        self
    }

    /// `RAW support unavailable: <reason>`, when the handshake failed.
    pub fn unavailable(&self) -> Option<String> {
        self.unavailable
            .as_ref()
            .map(|r| format!("{RAW_UNAVAILABLE}: {r}"))
    }

    /// The refusal for `path` when RAW support is off.
    fn refuse(&self, path: &Path) -> Result<(), RawDecodeError> {
        match self.unavailable() {
            Some(message) => Err(RawDecodeError::Decode {
                path: path.to_path_buf(),
                message,
            }),
            None => Ok(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The worker-RSS capability from the decoder's own supervisor
    /// (`IsolatedRawDecoder::rss_capability`): its ceiling under this
    /// governor and its reader. [claude-code 2026-10-31]
    pub fn rss_capability(
        &self,
    ) -> fotella_core::platform_capability::CapabilityReport<
        fotella_core::platform_capability::RssCeiling,
    > {
        self.decoder.rss_capability()
    }

    /// The photo's shared decode, decoding it in the worker only when no kept
    /// decode matches the file's modification time and length.
    pub fn shared(&self, path: &Path) -> Result<Arc<RawShared>, String> {
        if let Some(why) = self.unavailable() {
            return Err(why);
        }
        let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let stat = (meta.modified().ok(), meta.len());
        let slot = {
            let mut s = self.lock();
            let slot = s.by_path.entry(path.to_path_buf()).or_default().clone();
            s.order.retain(|p| p != path);
            s.order.push_front(path.to_path_buf());
            while s.order.len() > KEEP {
                if let Some(old) = s.order.pop_back() {
                    s.by_path.remove(&old);
                }
            }
            slot
        };
        let mut kept = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(shared) = kept.as_ref().filter(|k| k.stat == stat) {
            return Ok(shared.clone());
        }
        *kept = None;
        let attempt = || self.decoder.decode_source(path);
        let (source, report) = match attempt() {
            // A refusal waits once for the jobs in flight, as the raster
            // decode does, and retries.
            Err(RawDecodeError::Admission { .. }) => {
                drop(self.governor.exclusive_job());
                attempt()
            }
            other => other,
        }
        .map_err(|e| e.to_string())?;
        let recipe = match source.raw_frame() {
            Some(frame) => plan(frame, self.decoder.name()).map_err(|e| e.to_string()),
            None => Err("the worker returned no RAW frame".to_string()),
        };
        let shared = Arc::new(RawShared {
            stat,
            source,
            report,
            recipe,
            engine: self.decoder.name(),
        });
        *kept = Some(shared.clone());
        Ok(shared)
    }

    /// The facts an output plan needs for one RAW, read before the job is
    /// admitted. The decode runs on the application governor, outside the
    /// screen cache, and its frame drops before this returns. A print job
    /// calls this once per photo before it asks for its permit, so no worker
    /// runs on the application governor while the permit holds memory.
    pub fn output_probe(&self, path: &Path) -> Result<RawOutputProbe, RawDecodeError> {
        self.refuse(path)?;
        let attempt = || self.decoder.decode_source(path);
        let (source, report) = match attempt() {
            // A refusal waits once for the jobs in flight, as `shared` does.
            // This runs before the job's admission, so no permit is held.
            Err(RawDecodeError::Admission { .. }) => {
                drop(self.governor.exclusive_job());
                attempt()
            }
            other => other,
        }?;
        let frame = source
            .raw_frame()
            .ok_or_else(|| RawDecodeError::Contract("the worker returned no RAW frame".into()))?;
        let recipe = plan(frame, self.decoder.name())
            .map_err(|e| RawDecodeError::Contract(e.to_string()))?;
        let tiles = RawTileSource::new(frame, &recipe)
            .map_err(|e| RawDecodeError::Contract(e.to_string()))?;
        let (width, height) = fotella_image::TileSource::dimensions(&tiles);
        Ok(RawOutputProbe {
            width,
            height,
            retained_bytes: source.leased_bytes(),
            decode_bytes: report
                .authorized_bytes
                .max(report.probe_reservation_bytes)
                .max(source.leased_bytes()),
            orientation: recipe.orientation,
        })
    }

    /// Decode one output source against the output job's reservation.
    ///
    /// `governor` is the permit's own governor
    /// (`AdmissionPermit::governor`). The decode leases from that
    /// reservation, so it is counted once, and this opens no other governor.
    /// Output does not put this frame in the screen cache. The returned frame
    /// lives for one print slot and drops before the next slot loads.
    pub fn output(
        &self,
        path: &Path,
        governor: &MemoryGovernor,
    ) -> Result<Arc<RawShared>, RawDecodeError> {
        self.refuse(path)?;
        let meta = std::fs::metadata(path).map_err(|source| RawDecodeError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let stat = (meta.modified().ok(), meta.len());
        let decoder = IsolatedRawDecoder::with_governor(
            self.worker.clone(),
            WorkerLimits::default(),
            governor.clone(),
        );
        let (source, report) = decoder.decode_source(path)?;
        let recipe = match source.raw_frame() {
            Some(frame) => plan(frame, decoder.name()).map_err(|e| e.to_string()),
            None => Err("the worker returned no RAW frame".to_string()),
        };
        Ok(Arc::new(RawShared {
            stat,
            source,
            report,
            recipe,
            engine: decoder.name(),
        }))
    }

    /// The thumbnail or lightbox image of `path`, no larger than `max_edge`:
    /// the shared decode developed as shot, area-averaged to size under the
    /// governor and encoded to sRGB. The pixels carry the decode's note.
    pub fn screen(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
        let shared = self.shared(path)?;
        let frame = shared
            .source
            .raw_frame()
            .ok_or_else(|| format!("{}: the worker returned no RAW frame", path.display()))?;
        let recipe = shared
            .recipe
            .as_ref()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut source = RawTileSource::new(frame, recipe).map_err(|e| e.to_string())?;
        let (w, h) = fotella_image::TileSource::dimensions(&source);
        let long = w.max(h).max(1);
        let (pw, ph) = if long <= max_edge {
            (w, h)
        } else {
            let scale =
                |v: u32| ((u64::from(v) * u64::from(max_edge) / u64::from(long)) as u32).max(1);
            (scale(w), scale(h))
        };
        let image =
            fotella_image::tiled::proxy_from_source(&mut source, READ_EDGE, pw, ph, &self.governor)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        let _out = self
            .governor
            .try_acquire(MemoryKind::CpuPixels, u64::from(pw) * u64::from(ph) * 4)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let rgba = image.image().to_srgb8();
        let route = format!(
            "area-averaged to {pw} x {ph} for the screen and encoded to sRGB, a proxy of the export's \
             develop; no ICC profile was read from the file"
        );
        Ok(Decoded {
            width: pw,
            height: ph,
            rgba,
            source: Some(shared.note(&route)),
        })
    }

    /// Forget every kept decode, and return the bytes that frees now. A route
    /// still using one keeps it, and its lease, until done.
    pub fn clear(&self) -> u64 {
        let slots: Vec<Slot> = {
            let mut s = self.lock();
            s.order.clear();
            s.by_path.drain().map(|(_, slot)| slot).collect()
        };
        slots
            .iter()
            .filter_map(|s| {
                let kept = s.try_lock().ok()?;
                let k = kept.as_ref()?;
                (Arc::strong_count(k) == 1).then(|| k.source.leased_bytes())
            })
            .sum()
    }
}

/// Under pressure the kept frames go first; a route in flight keeps its own.
impl fotella_core::PressureRelief for RawSources {
    fn relieve(&self) -> u64 {
        self.clear()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fotella_catalog::CatalogIndex;
    use fotella_core::PressureRelief;
    use fotella_ui::edit::{EditStore, MetadataChoice};
    use fotella_ui::gallery::{self, Entry};
    use fotella_ui::loader::{Loaded, Pipeline};
    use iced::futures::StreamExt;

    use crate::edits::SidecarEdits;
    use crate::thumbs::ThumbLoader;

    /// WI-34 acceptance: a missing worker fails the handshake, the loader
    /// carries one persistent notice, every RAW row refuses with it, and a
    /// JPEG row is not touched.
    #[test]
    fn missing_worker_shows_notice_and_raw_rows_say_why() {
        use fotella_ui::loader::Loader;
        let dir = std::env::temp_dir().join(format!("fotella-wi34-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("no-worker");
        let why = handshake(&missing, HANDSHAKE_TIMEOUT).expect_err("no worker, no handshake");
        assert!(why.contains("not found"), "{why}");
        let governor = MemoryGovernor::new(64 << 20).unwrap();
        let raw = Arc::new(
            RawSources::new(missing, governor.clone()).with_unavailable(Some(why.clone())),
        );
        let loader = ThumbLoader::open_with_governor(&dir.join("thumbs"), 64, governor)
            .unwrap()
            .with_raw(raw.clone());
        let notice = format!("{RAW_UNAVAILABLE}: {why}");
        assert_eq!(loader.notices(), vec![notice.clone()]);
        for name in ["a.CR2", "b.nef", "c.dng", "d.ARW"] {
            let p = dir.join(name);
            std::fs::write(&p, b"not a real raw").unwrap();
            assert_eq!(loader.refusal(&p), Some(notice.clone()), "{name}");
            let err = loader
                .load(&p, 64)
                .expect_err("a refused RAW does not decode");
            assert!(err.contains(RAW_UNAVAILABLE), "{err}");
            let err = raw
                .output_probe(&p)
                .expect_err("print refuses too")
                .to_string();
            assert!(err.contains(RAW_UNAVAILABLE), "{err}");
        }
        assert_eq!(loader.refusal(&dir.join("e.jpg")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn raw_handshake_compare_matches_only_this_build() {
        assert_eq!(
            compare_handshake(fotella_image::RAW_WORKER_HANDSHAKE),
            Ok(())
        );
        assert_eq!(
            compare_handshake(&format!("{}\n", fotella_image::RAW_WORKER_HANDSHAKE)),
            Ok(())
        );
        let other = compare_handshake("fotella-raw-worker 0.9.0 protocol 1").unwrap_err();
        assert!(other.contains("different version"), "{other}");
        assert!(compare_handshake("")
            .unwrap_err()
            .contains("no version answer"));
    }

    /// A worker older than the handshake answers `version` with its usage
    /// error. `false` stands in for it: it exits non-zero with no answer.
    #[cfg(unix)]
    #[test]
    fn raw_handshake_refused_by_an_old_worker() {
        let why = handshake(Path::new("/usr/bin/false"), HANDSHAKE_TIMEOUT).unwrap_err();
        assert!(why.contains("refused the version handshake"), "{why}");
    }

    /// The corpus variable, in the `FOTELLA_RAW_*` family the real-file
    /// tests use, and where the corpus lives on the build machine.
    const CORPUS_VAR: &str = "FOTELLA_RAW_CORPUS";
    const CORPUS_PATH: &str = "/Users/josh/Fotella-Corpus/raw";

    fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                files_under(&p, out);
            } else {
                out.push(p);
            }
        }
    }

    /// WI-13 ruling 3: a stored recipe's quarter turn swaps the planned sides,
    /// and a half turn or a mirror keeps them.
    #[test]
    fn output_probe_size_follows_the_stored_orientation() {
        let probe = RawOutputProbe {
            width: 3000,
            height: 2000,
            retained_bytes: 0,
            decode_bytes: 0,
            orientation: 1,
        };
        assert_eq!(probe.size_for(1), (3000, 2000));
        assert_eq!(probe.size_for(0), (3000, 2000));
        assert_eq!(probe.size_for(3), (3000, 2000));
        assert_eq!(probe.size_for(6), (2000, 3000));
        assert_eq!(probe.size_for(8), (2000, 3000));
        let turned = RawOutputProbe {
            orientation: 6,
            width: 2000,
            height: 3000,
            ..probe
        };
        assert_eq!(turned.size_for(6), (2000, 3000));
        assert_eq!(turned.size_for(1), (3000, 2000));
    }

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-raw-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    /// The pixels `shared` develops to at `width` by `height`, computed here
    /// from the kept frame without the screen route.
    fn develop_at(
        shared: &RawShared,
        width: u32,
        height: u32,
        governor: &MemoryGovernor,
    ) -> Vec<u8> {
        let frame = shared.source.raw_frame().unwrap();
        let recipe = shared.recipe.as_ref().unwrap();
        let mut source = RawTileSource::new(frame, recipe).unwrap();
        fotella_image::tiled::proxy_from_source(&mut source, READ_EDGE, width, height, governor)
            .unwrap()
            .image()
            .to_srgb8()
    }

    /// Integration row clause 2. A real RAW from the corpus is imported (scanned
    /// and indexed as the app does), and the grid thumbnail, the Edit screen's
    /// preview and the export are produced through the application's own
    /// seams: the loader pipeline, the lightbox render job and the sidecar
    /// store. The worker's decode run counter is bracketed around all three:
    /// it must move by exactly one, and each route's record must name that
    /// run, the decoder identity and the diagnostics. A thumbnail from another
    /// decode, or an export that decodes again, moves the counter twice and
    /// carries a different run, so it fails here.
    /// The corpus-wide family inventory: every one of the corpus's RAW files
    /// (46 in the merged corpus) maps to the isolated worker, and the CR2, DNG
    /// and RAF families are all present. Needs the corpus, so it is ignored by
    /// default and shows in the ignored count; run it with
    /// `FOTELLA_RAW_CORPUS=/Users/josh/Fotella-Corpus/raw cargo test -p fotella-app
    /// -- --include-ignored corpus_raw_families_map_to_the_isolated_worker`.
    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_raw_families_map_to_the_isolated_worker() {
        let corpus = std::env::var_os(CORPUS_VAR)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                panic!(
                "{CORPUS_VAR} is not set. This inventory test needs the RAW corpus: run it with \
                 {CORPUS_VAR}={CORPUS_PATH}"
            )
            });
        assert!(
            corpus.is_dir(),
            "{CORPUS_VAR}={} is not a directory; the RAW corpus is at {CORPUS_PATH}",
            corpus.display()
        );
        let mut all = Vec::new();
        files_under(&corpus, &mut all);
        let raws: Vec<PathBuf> = all.into_iter().filter(|p| is_raw(p)).collect();
        let mut families: Vec<String> = raws
            .iter()
            .map(|p| {
                p.extension()
                    .unwrap()
                    .to_string_lossy()
                    .to_ascii_lowercase()
            })
            .collect();
        families.sort();
        families.dedup();
        println!(
            "corpus RAW families: {families:?} over {} files",
            raws.len()
        );
        for f in ["cr2", "dng", "raf"] {
            assert!(
                families.iter().any(|x| x == f),
                "the corpus has no {f}: {families:?}"
            );
        }
    }

    /// One vendor's exact manifest paths exist under the corpus and map to the
    /// isolated worker. Needs the corpus, so the rows that call it are ignored by
    /// default; run them with `--include-ignored raw::tests::corpus_vendor_`.
    fn assert_corpus_vendor_files_map_to_the_worker(vendor: &str, paths: &[&str]) {
        let corpus = std::env::var_os(CORPUS_VAR)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                panic!("{vendor}: {CORPUS_VAR} is not set. This row needs the RAW corpus")
            });
        for path in paths {
            let file = corpus.join(path);
            assert!(file.is_file(), "{vendor}: {} is missing", file.display());
            assert!(is_raw(&file), "{vendor}: {path} is not a worker RAW");
        }
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_nikon_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker(
            "nikon",
            &["cc0/nikon-d850-1835.nef", "cc0/nikon-z-6-3587.nef"],
        );
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_sony_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker(
            "sony",
            &["cc0/sony-ilce-7m3-2415.arw", "cc0/sony-ilce-7m4-6936.arw"],
        );
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_fujifilm_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker(
            "fujifilm",
            &["cc0/fujifilm-x-s10-4190.raf", "cc0/fujifilm-x-t4-3918.raf"],
        );
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_panasonic_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker(
            "panasonic",
            &[
                "cc0/panasonic-dc-gh5-1516.rw2",
                "cc0/panasonic-dc-gx9-2447.rw2",
            ],
        );
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_olympus_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker(
            "olympus",
            &["cc0/olympus-e-m10-mark-iv-4132.orf"],
        );
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_om_system_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker("om_system", &["cc0/om-system-om-1-5283.orf"]);
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_pentax_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker(
            "pentax",
            &[
                "cc0/pentax-k-1-mark-ii-7133.pef",
                "cc0/pentax-k-70-1141.pef",
            ],
        );
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_google_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker(
            "google",
            &["cc0/google-pixel-7-pro-6168.dng"],
        );
    }

    #[test]
    #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
    fn corpus_vendor_sigma_maps_to_the_isolated_worker() {
        assert_corpus_vendor_files_map_to_the_worker("sigma", &["cc0/sigma-fp-7280.dng"]);
    }

    /// The worker's decode run counter is process-wide, so the tests that
    /// decode the fixture run one at a time.
    fn serial() -> MutexGuard<'static, ()> {
        static SERIAL: Mutex<()> = Mutex::new(());
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The committed CC0 RAW fixture (see tests/fixtures/raw/PROVENANCE.md).
    fn fixture() -> PathBuf {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/eos20d-raw.cr2");
        assert!(p.is_file(), "the RAW fixture is missing: {}", p.display());
        p
    }

    /// The fixture imported into a fresh album (scanned and indexed as the app
    /// does), and the worker, as main finds it. Returns (album, work, photo, worker).
    fn import_fixture(name: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let pick = fixture();
        let album = tempdir(&format!("{name}-album"));
        let photo = album.join(pick.file_name().unwrap());
        std::fs::copy(&pick, &photo).unwrap();
        let work = tempdir(&format!("{name}-work"));
        let index = work.join("index.sqlite");
        let entries = crate::scan_and_index(&album, &index).unwrap();
        assert_eq!(entries.len(), 1, "the RAW is imported as a photo");
        let facts = CatalogIndex::open(&index)
            .unwrap()
            .media_facts(&photo)
            .unwrap()
            .unwrap();
        assert_eq!(facts.media_kind.as_deref(), Some("raw"));
        assert_eq!(facts.decode_capability.as_deref(), Some("raw-worker"));
        let worker = worker_path();
        assert!(
            worker.is_file(),
            "no fotella-raw-worker at {}; build it with scripts/build-app.sh or \
             `cargo build -p fotella-image --features rawler --bin fotella-raw-worker`",
            worker.display()
        );
        (album, work, photo, worker)
    }

    #[test]
    fn a_real_imported_raw_is_decoded_once_for_thumbnail_preview_and_export() {
        let _serial = serial();
        let (album, work, photo, worker) = import_fixture("once");
        println!("acceptance file: {}", photo.display());

        // Wired as main does: one governor, one RAW route shared by both.
        let governor = fotella_core::PerformanceSettings::default()
            .memory_governor()
            .unwrap();
        let raw = Arc::new(RawSources::new(worker, governor.clone()));
        let loader = Arc::new(
            ThumbLoader::open_with_governor(
                &work.join("thumbs"),
                gallery::THUMB_EDGE,
                governor.clone(),
            )
            .unwrap()
            .with_raw(raw.clone()),
        );
        let edits = Arc::new(SidecarEdits::with_governor(governor.clone()).with_raw(raw.clone()));

        let before = fotella_image::raw::last_decode_run();
        let run = before + 1;

        // Thumbnail: the grid's pipeline over the cache loader.
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded();
        let paths: Arc<[PathBuf]> = Arc::from(vec![photo.clone()]);
        let edit_store: Arc<dyn EditStore> = edits.clone();
        let pipeline = Pipeline::new(
            paths,
            loader.clone(),
            Some(edit_store.clone()),
            gallery::THUMB_EDGE,
            1,
            Some(governor.clone()),
            tx,
        );
        pipeline.request(&[0], 0..1);
        let loaded = iced::futures::executor::block_on(rx.next()).unwrap();
        drop(pipeline);
        let thumb = match loaded {
            Loaded::Done(0, Ok(d)) => d,
            other => panic!("no thumbnail: {other:?}"),
        };
        let thumb_note = thumb
            .source
            .clone()
            .expect("the thumbnail names its decode");
        println!(
            "thumbnail {} x {}: {}",
            thumb.width, thumb.height, thumb_note.detail
        );
        assert_eq!(
            fotella_image::raw::last_decode_run(),
            run,
            "the thumbnail decoded once"
        );
        assert_eq!(thumb_note.run, run);
        assert!(thumb.width.max(thumb.height) <= gallery::THUMB_EDGE);

        // Preview: the Edit screen's own open and render job, headless.
        let preview = gallery::preview_headless(
            gallery::Config {
                title: String::new(),
                entries: vec![Entry {
                    path: photo.clone(),
                    caption: String::new(),
                }],
                folders: Vec::new(),
                loader: loader.clone(),
                edits: edit_store.clone(),
                workers: 1,
                metadata: Arc::new(fotella_ui::metadata::NoMetadata),
                library: None,
                smoke: false,
                root: None,
                edit_script: Vec::new(),
                prefs_path: None,
                performance: gallery::Performance::default(),
                window: None,
                snapshot: None,
                output: None,
                viewer: None,
                // As main wires it: the one governor, the platform adapter,
                // and no GPU device (the test opens none).
                display: Some(fotella_ui::display::DisplayConfig {
                    governor: governor.clone(),
                    source: Arc::from(fotella_image::display::platform_source()),
                    gpu: Err("the test opens no GPU device".to_string()),
                }),
            },
            0,
        )
        .unwrap();
        println!("preview rows: {:#?}", preview.rows);
        let base_note = preview
            .base
            .source
            .clone()
            .expect("the lightbox image names its decode");
        assert_eq!(
            base_note.run, run,
            "the preview used the thumbnail's decode"
        );
        let lead = &preview.nodes.nodes[0];
        assert_eq!(lead.decl.name, "RAW decode", "{:#?}", preview.rows);
        let preview_row = lead.row();
        assert!(
            preview_row.contains(&format!("worker decode run {run}:")),
            "{preview_row}"
        );
        assert!(
            preview.rows.iter().any(|r| r == &preview_row),
            "the Performance panel shows the decode row: {:#?}",
            preview.rows
        );

        // Export: the sidecar store's saved-record export, as the Edit screen calls it.
        let out = edits.export_saved(&photo, MetadataChoice::Strip).unwrap();
        let record = edits
            .last_backend_record()
            .expect("the export kept its record");
        let export_row = record.nodes[0].row();
        println!("export {}: {export_row}", out.display());
        assert_eq!(record.nodes[0].decl.name, "RAW decode");
        assert!(
            export_row.contains(&format!("worker decode run {run}:")),
            "{export_row}"
        );
        assert!(
            record.run.is_some(),
            "the export ran the version 2 executor"
        );
        record.check().unwrap();

        // One worker decode fed all three routes.
        assert_eq!(
            fotella_image::raw::last_decode_run(),
            run,
            "the preview or the export decoded the RAW again"
        );

        // Each record states the decoder identity, what the worker returned,
        // and the diagnostics, from the one decode.
        let shared = raw.shared(&photo).unwrap();
        assert_eq!(
            shared.run(),
            run,
            "the kept decode is the one the routes used"
        );
        let identity = shared.report.decoder_identity.unwrap().wire();
        for (route, text) in [
            ("thumbnail", thumb_note.detail.as_str()),
            ("preview", preview_row.as_str()),
            ("export", export_row.as_str()),
        ] {
            assert!(
                text.contains(&format!("{identity} by rawler-isolated")),
                "{route}: {text}"
            );
            assert!(
                text.contains("undemosaiced"),
                "{route} says what the worker returned: {text}"
            );
            assert!(text.contains("decoder diagnostics: "), "{route}: {text}");
        }

        // The pixels are that frame's develop: the thumbnail and the lightbox
        // image equal a develop of the kept frame computed here, and the
        // export has the developed frame's full size.
        assert_eq!(
            thumb.rgba,
            develop_at(&shared, thumb.width, thumb.height, &governor)
        );
        assert_eq!(
            preview.base.rgba,
            develop_at(&shared, preview.base.width, preview.base.height, &governor)
        );
        let recipe = shared.recipe.as_ref().unwrap();
        let frame = shared.source.raw_frame().unwrap();
        let developed = if (5..=8).contains(&recipe.orientation) {
            (frame.height, frame.width)
        } else {
            (frame.width, frame.height)
        };
        let written = fotella_image::decode_file(&out).unwrap();
        assert_eq!((written.width, written.height), developed);
        assert_eq!(fotella_image::raw::last_decode_run(), run);

        drop(shared);
        raw.clear();
        loader.relieve();
        let s = governor.snapshot();
        assert_eq!((s.active_bytes, s.active_leases), (0, 0), "{s:?}");
        let _ = std::fs::remove_dir_all(&album);
        let _ = std::fs::remove_dir_all(&work);
    }

    /// WI-14b first step (`raw_default_export_succeeds_and_status_says_exif_not_carried`,
    /// the export half; the status half is in `fotella-ui`'s gallery tests).
    /// A RAW export with the default `Keep` succeeds, embeds an ICC profile
    /// and carries no camera EXIF.
    #[test]
    fn raw_default_export_succeeds_and_status_says_exif_not_carried() {
        let _serial = serial();
        let (album, work, photo, worker) = import_fixture("keep");
        let governor = fotella_core::PerformanceSettings::default()
            .memory_governor()
            .unwrap();
        let raw = Arc::new(RawSources::new(worker, governor.clone()));
        let edits = SidecarEdits::with_governor(governor).with_raw(raw);
        let out = edits
            .export_saved(&photo, MetadataChoice::Keep)
            .unwrap_or_else(|e| panic!("the default RAW export failed: {e}"));
        let bytes = std::fs::read(&out).unwrap();
        let has = |marker: &[u8]| bytes.windows(marker.len()).any(|w| w == marker);
        println!(
            "RAW_EXPORT keep: {} ({} bytes) icc={} exif={}",
            out.display(),
            bytes.len(),
            has(b"ICC_PROFILE"),
            has(b"Exif\0\0")
        );
        assert!(has(b"ICC_PROFILE"), "the export embeds no colour profile");
        assert!(!has(b"Exif\0\0"), "the export carries camera EXIF");
        let decoded = fotella_image::decode_file(&out).unwrap();
        assert!(decoded.width > 0 && decoded.height > 0);
        let _ = std::fs::remove_dir_all(&album);
        let _ = std::fs::remove_dir_all(&work);
    }
}
