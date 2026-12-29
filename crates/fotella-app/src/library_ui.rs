//! Application-owned state for the Folder Manager and Guided Import window.
//!
//! The gallery polls [`LibrarySurface::snapshot`] on its frame while something
//! is running, so a snapshot never walks the library: the projection of the
//! index, which stats every row, runs on its own thread, and so do the sidecar
//! projection after a scan, every import and every erase. A snapshot is rebuilt
//! only when the revision moves.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use fotella_catalog::{
    is_own_echo, AddOutcome, CatalogIndex, DirectProtocol, Discovery, ImportJournal, ImportState,
    LibraryError, LibraryScanReport, RootId, RootScanResult, RootStatus, ScanOptions, ScanProgress,
    ScanStop, Scanner, ShootId, VolumeSource, WatchEvent, WatchKind,
};
use fotella_ui::gallery::{
    Entry, Folder, ImportProgressView, ImportSourceView, IndexNotice, LibraryRootStatus,
    LibraryRootView, LibrarySnapshot, LibrarySurface,
};

use crate::import::{EraseReport, ImportPlan, Importer};
use crate::index_recovery::{rebuild_after_newer, IndexStartup};
use crate::library::{AppLibrary, AppScanHandle};
use crate::metadata::SidecarMetadata;

/// The destination folder of a guided import, under the library root.
const IMPORT_FOLDER: &str = "Imported Photos";

/// What a finished background import or erase has to say.
struct JobOutcome {
    status: String,
    /// One shoot's refusals and failures, kept for the Guided Import panel.
    notices: Option<(String, Vec<String>)>,
}

type ScanJoin = Result<(LibraryScanReport, Vec<(PathBuf, String)>), LibraryError>;

/// What the index and the journal said when last read.
#[derive(Default)]
struct Projection {
    entries: Arc<Vec<Entry>>,
    folders: Arc<Vec<Folder>>,
    imports: Vec<ImportProgressView>,
    journal_error: Option<String>,
}

struct State {
    app: Option<AppLibrary>,
    /// The catalog pass, while it walks.
    walking: Option<AppScanHandle>,
    /// The sidecar projection a finished pass earns.
    projecting: Option<JoinHandle<ScanJoin>>,
    /// A scan is owed. Cleared when one spawns, so a failed scan is reported
    /// once rather than respawned on every tick.
    scan_wanted: bool,
    recovery_started: bool,
    report: Option<LibraryScanReport>,
    refused: Vec<(PathBuf, String)>,
    progress: Option<ScanProgress>,
    relocated: HashMap<String, PathBuf>,
    sources: Vec<ImportSourceView>,
    notices: HashMap<String, Vec<String>>,
    /// The import, erase or recovery running now. One at a time.
    job: Option<JoinHandle<JobOutcome>>,
    /// The running import's cancel flag, shared with its engine (WI-16
    /// change 4). `None` when no import runs.
    import_cancel: Option<Arc<AtomicBool>>,
    projection: Projection,
    /// The rows or the journal may have moved since `projection` was read.
    stale: bool,
    reading: Option<JoinHandle<Projection>>,
    revision: u64,
    cached: Option<LibrarySnapshot>,
    status: String,
    load_failure: Option<LibraryRootStatus>,
    /// The banner or choice the index startup left for the window.
    index_notice: Option<IndexNotice>,
    /// Startup lines for the banner area, such as refused move recoveries.
    startup_notices: Vec<String>,
    /// Where second launches leave their file or folder (WI-40), if wired.
    open_requests: Option<OpenRequestSource>,
    /// Set when a second launch handed over a `"FOCUS"` activation request.
    focus_requested: bool,
    /// When the request source was last read.
    last_request_poll: Option<std::time::Instant>,
    /// The folder watcher's worker thread (WI-11), while a library is open.
    watch: Option<WatchWorker>,
    /// Optional event-driven wake callback registered by the UI.
    wake: Option<WakeHook>,
}

/// Reads and removes the files and folders second launches handed over.
pub type OpenRequestSource = Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

/// The request source is read at most this often.
const REQUEST_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// Banner lines kept. The oldest go first.
const MAX_NOTICES: usize = 32;

/// Events the watch worker applies before it reports back, so a burst is
/// shown in steps and a stop command is never far away.
const WATCH_BATCH: usize = 256;

/// How long the watch worker waits for an event before it reads its commands.
const WATCH_WAIT: Duration = Duration::from_millis(100);

/// What the controller asks of the watch worker.
enum WatchCommand {
    /// Read the roots file again, then (re)start this root's watch.
    Watch(RootId),
    /// Stop this root's watch.
    Unwatch(RootId),
    /// Apply this event as if the watcher had delivered it (test seam).
    Inject(WatchEvent),
    /// Stop every watch and end the thread.
    Stop,
}

/// What the watch worker did since the controller last looked.
#[derive(Debug, Default)]
struct WatchDelta {
    /// The index changed: the projection is stale.
    changed: bool,
    /// A root was lost or found: the roots and their status changed.
    roots_changed: bool,
    /// Lines for the banner area.
    banners: Vec<String>,
}

/// What the watch worker has done since it started, for tests and the log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WatchStats {
    /// Events applied to the index.
    pub applied: u64,
    /// Events dropped as the echo of Fotella's own writes.
    pub echoes: u64,
    /// Root rescans run (overflow, a rename collision, a found root).
    pub rescans: u64,
    /// Roots whose watch was lost and has not come back.
    pub offline: usize,
    /// Roots being watched.
    pub watching: usize,
}

type WakeHook = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct WatchShared {
    delta: WatchDelta,
    stats: WatchStats,
    wake: Option<WakeHook>,
    request_dir: Option<PathBuf>,
}

/// The folder watcher's worker thread (WI-11 change 2). It owns its own
/// [`AppLibrary`], whose `WatchService` runs one watch per root, drains the
/// events in bounded batches and applies each with
/// [`AppLibrary::apply_watch_event`]. That call stats files, writes SQLite,
/// parses sidecars and can rescan a whole root, so none of it runs on the
/// window's thread or under the controller's lock. The controller reads the
/// outcome on its snapshot tick.
struct WatchWorker {
    commands: mpsc::Sender<WatchCommand>,
    shared: Arc<Mutex<WatchShared>>,
    watched: BTreeSet<RootId>,
    thread: Option<JoinHandle<()>>,
}

impl WatchWorker {
    fn spawn(
        db_path: PathBuf,
        source: Arc<dyn VolumeSource>,
        wake: Option<WakeHook>,
    ) -> WatchWorker {
        let (commands, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(WatchShared {
            wake,
            ..WatchShared::default()
        }));
        let thread = {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("fotella-watch".into())
                .spawn(move || run_watch_worker(&db_path, source, &rx, &shared))
        };
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(error) => {
                lock_shared(&shared).delta.banners.push(format!(
                    "The folder watcher did not start: {error}. Changes made outside \
                     Fotella show after a rescan."
                ));
                None
            }
        };
        WatchWorker {
            commands,
            shared,
            watched: BTreeSet::new(),
            thread,
        }
    }

    fn send(&self, command: WatchCommand) {
        // A worker that ended has said why in its banner.
        let _ = self.commands.send(command);
    }

    fn watch(&mut self, id: RootId) {
        self.watched.insert(id.clone());
        self.send(WatchCommand::Watch(id));
    }

    fn unwatch(&mut self, id: RootId) {
        self.watched.remove(&id);
        self.send(WatchCommand::Unwatch(id));
    }

    fn take(&self) -> WatchDelta {
        std::mem::take(&mut lock_shared(&self.shared).delta)
    }

    fn stats(&self) -> WatchStats {
        lock_shared(&self.shared).stats
    }

    /// Stop every watch. Does not wait for a thread stuck on a hung mount.
    fn stop(&mut self) {
        self.send(WatchCommand::Stop);
        self.watched.clear();
        self.thread.take();
    }
}

impl Drop for WatchWorker {
    fn drop(&mut self) {
        self.send(WatchCommand::Stop);
    }
}

fn lock_shared(shared: &Mutex<WatchShared>) -> std::sync::MutexGuard<'_, WatchShared> {
    shared.lock().unwrap_or_else(|error| error.into_inner())
}

fn has_pending_open_requests(dir: &Path) -> bool {
    let Ok(read) = std::fs::read_dir(dir) else {
        return false;
    };
    read.filter_map(Result::ok)
        .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("req"))
}

/// The last component of the root's path, for a banner line.
fn root_name(app: &AppLibrary, id: &RootId) -> String {
    app.roots()
        .iter()
        .find(|root| &root.id == id)
        .map(|root| {
            root.path.file_name().map_or_else(
                || root.path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        })
        .unwrap_or_else(|| id.to_string())
}

fn run_watch_worker(
    db_path: &Path,
    source: Arc<dyn VolumeSource>,
    commands: &mpsc::Receiver<WatchCommand>,
    shared: &Mutex<WatchShared>,
) {
    let mut app = match AppLibrary::open_with_source(db_path, source) {
        Ok(app) => app,
        Err(error) => {
            lock_shared(shared).delta.banners.push(format!(
                "The folder watcher did not start: {error}. Changes made outside Fotella show \
                 after a rescan."
            ));
            return;
        }
    };
    let mut watched: BTreeSet<RootId> = BTreeSet::new();
    // Roots already announced as offline: a re-armed watch reports a missing
    // root again, and that must not repeat the banner.
    let mut offline: BTreeSet<RootId> = BTreeSet::new();
    let mut last_req_check = std::time::Instant::now();
    loop {
        let mut batch = Vec::new();
        loop {
            match commands.try_recv() {
                Ok(WatchCommand::Watch(id)) => {
                    if let Err(error) = app.reload_roots() {
                        lock_shared(shared).delta.banners.push(format!(
                            "The folder watcher cannot read the folders: {error}"
                        ));
                        continue;
                    }
                    // A watch already running may be on an old path (a
                    // relocated or picked root): start it again.
                    if app.watch_state(&id).is_some() {
                        app.stop_watch(&id);
                    }
                    match app.start_watch(&id) {
                        Ok(()) => {
                            let present = app
                                .roots()
                                .iter()
                                .find(|root| root.id == id)
                                .is_some_and(|root| root.path.exists());
                            rearmed(&mut offline, &id, present);
                            watched.insert(id);
                        }
                        Err(reason) => {
                            let name = root_name(&app, &id);
                            lock_shared(shared)
                                .delta
                                .banners
                                .push(format!("Folder {name} is not watched: {reason}"));
                        }
                    }
                }
                Ok(WatchCommand::Unwatch(id)) => {
                    app.stop_watch(&id);
                    watched.remove(&id);
                    offline.remove(&id);
                    let _ = app.reload_roots();
                }
                Ok(WatchCommand::Inject(event)) => batch.push(event),
                Ok(WatchCommand::Stop) | Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if batch.is_empty() {
            if let Some(event) = app.receive_watch_event(WATCH_WAIT) {
                batch.push(event);
            }
        }
        while batch.len() < WATCH_BATCH {
            match app.receive_watch_event(Duration::ZERO) {
                Some(event) => batch.push(event),
                None => break,
            }
        }
        let mut delta = WatchDelta::default();
        let mut stats = WatchStats::default();
        for event in &batch {
            apply_watch(&mut app, event, &mut delta, &mut stats, &mut offline);
        }
        let req_pending = if last_req_check.elapsed() >= REQUEST_POLL {
            last_req_check = std::time::Instant::now();
            let dir = lock_shared(shared).request_dir.clone();
            dir.as_deref().is_some_and(has_pending_open_requests)
        } else {
            false
        };
        let notify =
            delta.changed || delta.roots_changed || !delta.banners.is_empty() || req_pending;
        let wake = {
            let mut out = lock_shared(shared);
            out.delta.changed |= delta.changed;
            out.delta.roots_changed |= delta.roots_changed;
            out.delta.banners.extend(delta.banners);
            out.stats.applied += stats.applied;
            out.stats.echoes += stats.echoes;
            out.stats.rescans += stats.rescans;
            out.stats.watching = watched.len();
            out.stats.offline = watched.iter().filter(|id| app.is_held(id)).count();
            if notify {
                out.wake.clone()
            } else {
                None
            }
        };
        if let Some(cb) = wake {
            cb();
        }
    }
}

/// The banner for a `RootLost`: only the first loss since the root was last
/// present or re-armed says anything.
fn root_lost_banner(offline: &mut BTreeSet<RootId>, id: &RootId, name: &str) -> Option<String> {
    offline.insert(id.clone()).then(|| offline_banner(name))
}

/// A re-armed watch has a fresh translator that emits no `RootFound` for a
/// root present at start, so a present root leaves the offline set here.
fn rearmed(offline: &mut BTreeSet<RootId>, id: &RootId, root_present: bool) {
    if root_present {
        offline.remove(id);
    }
}

/// Apply one event on the worker's library (WI-11 changes 2 to 5). An echo of
/// Fotella's own write is dropped. Sidecars, temporaries and staging files
/// never arrive here: the catalog's `watch_admits` and
/// `is_watch_ignored_path` drop them before an event is made.
fn apply_watch(
    app: &mut AppLibrary,
    event: &WatchEvent,
    delta: &mut WatchDelta,
    stats: &mut WatchStats,
    offline: &mut BTreeSet<RootId>,
) {
    if is_own_echo(event) {
        stats.echoes += 1;
        return;
    }
    // A found root rewrites the roots file. Read it first, so a folder the
    // window added or removed since the last command is not undone.
    if matches!(event.kind, WatchKind::RootFound { .. }) {
        if let Err(error) = app.reload_roots() {
            delta.banners.push(format!(
                "The folder watcher cannot read the folders: {error}"
            ));
            return;
        }
    }
    let name = root_name(app, &event.root);
    match app.apply_watch_event(event) {
        Ok(report) => {
            stats.applied += 1;
            delta.changed = true;
            if report.is_some() {
                stats.rescans += 1;
            }
            match &event.kind {
                WatchKind::Overflow => delta.banners.push(format!("Folder {name} was rescanned")),
                WatchKind::RootLost => {
                    delta.roots_changed = true;
                    delta
                        .banners
                        .extend(root_lost_banner(offline, &event.root, &name));
                }
                WatchKind::RootFound { .. } => {
                    offline.remove(&event.root);
                    delta.roots_changed = true;
                    delta
                        .banners
                        .push(format!("Folder {name} is back and was rescanned"));
                }
                _ => {}
            }
        }
        Err(reason) => {
            delta.changed = true;
            delta.banners.push(format!(
                "Folder {name}: a change could not be applied: {reason}"
            ));
        }
    }
}

/// The banner for a root that went offline.
fn offline_banner(name: &str) -> String {
    format!("Folder {name} is offline. Its photos are kept in the library as unavailable.")
}

impl State {
    fn new(
        app: Option<AppLibrary>,
        status: String,
        load_failure: Option<LibraryRootStatus>,
    ) -> State {
        State {
            app,
            walking: None,
            projecting: None,
            scan_wanted: load_failure.is_none(),
            recovery_started: false,
            report: None,
            refused: Vec::new(),
            progress: None,
            relocated: HashMap::new(),
            sources: Vec::new(),
            notices: HashMap::new(),
            job: None,
            import_cancel: None,
            projection: Projection::default(),
            stale: false,
            reading: None,
            revision: 1,
            cached: None,
            status,
            load_failure,
            index_notice: None,
            startup_notices: Vec::new(),
            open_requests: None,
            focus_requested: false,
            last_request_poll: None,
            watch: None,
            wake: None,
        }
    }

    /// Start the watch worker over `db_path` and watch every root, once a
    /// library is open. A second call does nothing.
    fn start_watching(&mut self, db_path: &Path, source: &Arc<dyn VolumeSource>) {
        if self.watch.is_some() {
            return;
        }
        let Some(app) = &self.app else { return };
        let ids: Vec<RootId> = app.roots().iter().map(|root| root.id.clone()).collect();
        let mut worker =
            WatchWorker::spawn(db_path.to_path_buf(), Arc::clone(source), self.wake.clone());
        for id in ids {
            worker.watch(id);
        }
        self.watch = Some(worker);
    }

    /// Take what the watch worker did since the last call: a change marks
    /// the projection stale, a root it found or lost reloads the roots, and
    /// its banner lines join the notices.
    fn take_watch_feedback(&mut self) {
        let Some(worker) = &self.watch else { return };
        let delta = worker.take();
        if delta.roots_changed {
            if let Some(app) = self.app.as_mut() {
                if let Err(error) = app.reload_roots() {
                    self.status = format!("Cannot read the library folders: {error}");
                }
            }
        }
        if !delta.banners.is_empty() {
            push_banners(&mut self.startup_notices, delta.banners);
        }
        if delta.changed || delta.roots_changed {
            self.stale = true;
            self.bump();
        }
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        if let Some(cb) = self.wake.as_ref() {
            cb();
        }
    }

    /// Stop a running pass so a mutation is not answered `ScanActive`
    /// (contract section 17.7), and owe the scan it interrupted.
    fn quiesce(&mut self) {
        if let Some(scan) = self.walking.take() {
            scan.abandon();
            self.progress = None;
            self.scan_wanted = true;
        }
    }

    fn root_paths(&self) -> Vec<PathBuf> {
        self.app.as_ref().map_or_else(Vec::new, |app| {
            app.roots().iter().map(|root| root.path.clone()).collect()
        })
    }
}

/// The one application seam used by the live window and the Phase 3 UI
/// acceptance cases.
pub struct LibraryController {
    db_path: PathBuf,
    journal_dir: PathBuf,
    source: Arc<dyn VolumeSource>,
    state: Mutex<State>,
    /// The state directory the instance lock holds (WI-41). The Picasa-import
    /// log and the trash undo journal live here. Unset, it is the index's
    /// directory, the `--index` form.
    state_dir: std::sync::OnceLock<PathBuf>,
}

impl LibraryController {
    pub fn open(
        db_path: impl AsRef<Path>,
        journal_dir: impl AsRef<Path>,
    ) -> Result<LibraryController, LibraryError> {
        Self::open_with_source(db_path, journal_dir, Arc::new(fotella_catalog::OsVolumes))
    }

    #[doc(hidden)]
    pub fn open_with_source(
        db_path: impl AsRef<Path>,
        journal_dir: impl AsRef<Path>,
        source: Arc<dyn VolumeSource>,
    ) -> Result<LibraryController, LibraryError> {
        let db_path = db_path.as_ref().to_path_buf();
        let journal_dir = journal_dir.as_ref().to_path_buf();
        let state = match AppLibrary::open_with_source(&db_path, Arc::clone(&source)) {
            Ok(app) => State::new(Some(app), String::new(), None),
            Err(error @ LibraryError::Corrupt { .. }) => {
                State::new(None, error.to_string(), Some(LibraryRootStatus::Corrupt))
            }
            Err(error @ LibraryError::VersionTooNew { .. }) => State::new(
                None,
                error.to_string(),
                Some(LibraryRootStatus::VersionTooNew),
            ),
            // Any other failure, an index the startup check did not catch
            // included, parks the library with a banner instead of stopping
            // the window from opening.
            Err(error) => {
                let mut state = State::new(None, error.to_string(), None);
                state.index_notice = Some(IndexNotice::Failed {
                    reason: error.to_string(),
                });
                state
            }
        };
        let controller = LibraryController {
            db_path,
            journal_dir,
            source,
            state: Mutex::new(state),
            state_dir: std::sync::OnceLock::new(),
        };
        // The index only, read once before the window without statting every
        // photo on disk: this is what the first frame shows while the spawned
        // background projection and scan catch up.
        {
            let mut state = controller.lock();
            state.start_watching(&controller.db_path, &controller.source);
            let roots = state.root_paths();
            state.projection = read_projection_cached(
                &controller.db_path,
                &controller.journal_dir,
                &roots,
                &state.notices,
            );
            state.stale = true;
        }
        Ok(controller)
    }

    /// Open the library after [`crate::index_recovery::open_or_rebuild_index`]
    /// ran on `db_path`, carrying its outcome to the window. Never fails: a
    /// library that cannot open is parked with a banner saying why.
    pub fn open_after_startup(
        db_path: impl AsRef<Path>,
        journal_dir: impl AsRef<Path>,
        startup: &IndexStartup,
    ) -> LibraryController {
        Self::open_after_startup_with_source(
            db_path,
            journal_dir,
            startup,
            Arc::new(fotella_catalog::OsVolumes),
        )
    }

    #[doc(hidden)]
    pub fn open_after_startup_with_source(
        db_path: impl AsRef<Path>,
        journal_dir: impl AsRef<Path>,
        startup: &IndexStartup,
        source: Arc<dyn VolumeSource>,
    ) -> LibraryController {
        let notice = match startup {
            IndexStartup::Healthy => None,
            IndexStartup::Rebuilt { quarantined, .. } => Some(IndexNotice::Rebuilt {
                kept: quarantined.first().cloned().unwrap_or_default(),
            }),
            IndexStartup::NewerSchema { .. } => {
                return Self::parked(db_path, journal_dir, source, IndexNotice::NewerSchema)
            }
            IndexStartup::RebuildFailed { reason } => {
                return Self::parked(
                    db_path,
                    journal_dir,
                    source,
                    IndexNotice::Failed {
                        reason: reason.clone(),
                    },
                )
            }
        };
        let controller = match Self::open_with_source(&db_path, &journal_dir, source) {
            Ok(controller) => controller,
            // Unreachable today (the open parks instead), kept so a future
            // error path still opens a window.
            Err(error) => {
                return Self::parked(
                    db_path,
                    journal_dir,
                    Arc::new(fotella_catalog::OsVolumes),
                    IndexNotice::Failed {
                        reason: error.to_string(),
                    },
                )
            }
        };
        if let Some(notice) = notice {
            let mut state = controller.lock();
            // A failure banner from the open itself wins over the rebuilt one.
            if state.index_notice.is_none() {
                state.index_notice = Some(notice);
            }
            state.bump();
        }
        controller
    }

    /// A controller with no library open, showing `notice`. Reads nothing.
    pub fn parked(
        db_path: impl AsRef<Path>,
        journal_dir: impl AsRef<Path>,
        source: Arc<dyn VolumeSource>,
        notice: IndexNotice,
    ) -> LibraryController {
        let status = notice.message();
        let mut state = State::new(None, status, None);
        state.index_notice = Some(notice);
        LibraryController {
            db_path: db_path.as_ref().to_path_buf(),
            journal_dir: journal_dir.as_ref().to_path_buf(),
            source,
            state: Mutex::new(state),
            state_dir: std::sync::OnceLock::new(),
        }
    }

    /// Show `notices` in the window's banner area, one line each, such as the
    /// moves startup recovery refused (see `crate::moves`).
    pub fn add_startup_notices(&self, notices: Vec<String>) {
        if notices.is_empty() {
            return;
        }
        let mut state = self.lock();
        state.startup_notices.extend(notices);
        state.bump();
    }

    /// Serve the files and folders second launches hand over (WI-40). `source`
    /// reads and removes them. The window's snapshot tick calls it.
    pub fn set_open_request_source(&self, source: OpenRequestSource) {
        let req_dir = self
            .state_dir
            .get()
            .cloned()
            .or_else(|| self.db_path.parent().map(Path::to_path_buf))
            .map(|d| d.join("open-requests"));
        let mut state = self.lock();
        state.open_requests = Some(source);
        if let Some(worker) = state.watch.as_ref() {
            lock_shared(&worker.shared).request_dir = req_dir;
        }
    }

    /// Open each handed-over path as a launch with that argument would. A
    /// folder joins the library. A file is added as a single photo, and its
    /// folder is not added (D38). Runs on the snapshot tick, off the state
    /// lock, because the add calls take it.
    fn serve_open_requests(&self) {
        let source = {
            let mut state = self.lock();
            let due = state
                .last_request_poll
                .is_none_or(|at| at.elapsed() >= REQUEST_POLL);
            if !due {
                return;
            }
            state.last_request_poll = Some(std::time::Instant::now());
            state.open_requests.clone()
        };
        let Some(source) = source else { return };
        let mut focus = false;
        for path in source() {
            focus = true;
            if path == Path::new("FOCUS") {
                continue;
            }
            let outcome = if path.is_dir() {
                self.add_root_path(&path).map(|_| ())
            } else {
                self.add_file_path(&path)
            };
            if let Err(reason) = outcome {
                eprintln!("open request {}: {reason}", path.display());
            }
        }
        if focus {
            let mut state = self.lock();
            state.focus_requested = true;
            state.bump();
        }
    }

    /// Whether a library is open (not parked).
    pub fn is_open(&self) -> bool {
        self.lock().app.is_some()
    }

    /// The Rebuild action: move the parked index aside, keeping it, open a
    /// fresh one and owe the scan that fills it.
    pub fn rebuild_index_now(&self) -> Result<(), String> {
        let mut state = self.lock();
        if state.app.is_some() {
            return Err("The library index is already open".into());
        }
        // Only the newer-index choice offers Rebuild; a parked library for
        // another reason (a damaged roots file) is not this action's to move.
        if state.index_notice != Some(IndexNotice::NewerSchema) {
            return Err("Rebuild is offered only for an index written by a newer Fotella".into());
        }
        let outcome = rebuild_after_newer(&self.db_path, SystemTime::now());
        let result = match outcome {
            IndexStartup::Rebuilt { quarantined, .. } => {
                match AppLibrary::open_with_source(&self.db_path, Arc::clone(&self.source)) {
                    Ok(app) => {
                        let kept = quarantined.first().cloned().unwrap_or_default();
                        state.app = Some(app);
                        state.start_watching(&self.db_path, &self.source);
                        state.load_failure = None;
                        state.scan_wanted = true;
                        state.stale = true;
                        state.status = format!(
                            "Rebuilt the library index; the old file is kept at {}",
                            kept.display()
                        );
                        state.index_notice = Some(IndexNotice::Rebuilt { kept });
                        Ok(())
                    }
                    Err(error) => Err(error.to_string()),
                }
            }
            IndexStartup::RebuildFailed { reason } => Err(reason),
            other => Err(format!("unexpected rebuild outcome: {other:?}")),
        };
        if let Err(reason) = &result {
            state.status = format!("Rebuild failed: {reason}");
            state.index_notice = Some(IndexNotice::Failed {
                reason: reason.clone(),
            });
        }
        state.bump();
        result
    }

    /// The index notice the window shows, for tests.
    pub fn index_notice(&self) -> Option<IndexNotice> {
        self.lock().index_notice.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn add_root_path(&self, path: impl AsRef<Path>) -> Result<AddOutcome, String> {
        let mut state = self.lock();
        // A root the watch worker relocated is read before this changes the
        // roots file, so the write does not undo it.
        state.take_watch_feedback();
        state.quiesce();
        let unavailable = state.status.clone();
        let app = state.app.as_mut().ok_or(unavailable)?;
        let outcome = match app.add_root(path) {
            Ok(outcome) => outcome,
            Err(error) => {
                let reason = error.to_string();
                state.status = reason.clone();
                state.bump();
                return Err(reason);
            }
        };
        if let AddOutcome::Relocated { root, from } = &outcome {
            state.relocated.insert(root.id.to_string(), from.clone());
        }
        state.status = match &outcome {
            AddOutcome::Added(root) => format!("Added {}", root.path.display()),
            AddOutcome::AlreadyPresent(root) => {
                format!("{} is already in the library", root.path.display())
            }
            AddOutcome::Relocated { root, from } => {
                format!("Relocated {} from {}", root.path.display(), from.display())
            }
            AddOutcome::Cloned { root, .. } => {
                format!(
                    "{} is a clone; choose the surviving path",
                    root.path.display()
                )
            }
        };
        // WI-11: watch the folder that joined, or start again on a moved one.
        // A clone is watched once the user picks the surviving path.
        let watched = match &outcome {
            AddOutcome::Added(root)
            | AddOutcome::AlreadyPresent(root)
            | AddOutcome::Relocated { root, .. } => Some(root.id.clone()),
            AddOutcome::Cloned { .. } => None,
        };
        if let (Some(id), Some(worker)) = (watched, state.watch.as_mut()) {
            worker.watch(id);
        }
        state.scan_wanted = true;
        state.stale = true;
        state.bump();
        Ok(outcome)
    }

    pub fn add_file_path(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let mut state = self.lock();
        let unavailable = state.status.clone();
        let app = state.app.as_ref().ok_or(unavailable)?;
        match app.add_file(path) {
            Ok(()) => state.status = format!("Added {}", path.display()),
            Err(error) => {
                let reason = format!("Cannot add {}: {error}", path.display());
                state.status = reason.clone();
                state.bump();
                return Err(reason);
            }
        }
        state.stale = true;
        state.bump();
        Ok(())
    }

    pub fn remove_root_id(&self, id: &str) -> Result<Vec<String>, String> {
        let id = RootId::parse(id).ok_or_else(|| "Invalid root id".to_owned())?;
        let mut state = self.lock();
        // A root the watch worker relocated is read before this changes the
        // roots file, so the write does not undo it.
        state.take_watch_feedback();
        state.quiesce();
        let unavailable = state.status.clone();
        let app = state.app.as_mut().ok_or(unavailable)?;
        let removed = app.remove_root(&id).map_err(|error| error.to_string())?;
        if let Some(worker) = state.watch.as_mut() {
            worker.unwatch(id.clone());
        }
        state.status = format!(
            "Removed the folder and {} index rows; the files were kept",
            removed.len()
        );
        state.relocated.remove(&id.to_string());
        state.stale = true;
        state.bump();
        Ok(removed)
    }

    pub fn pick_root_path(&self, id: &str, path: impl AsRef<Path>) -> Result<(), String> {
        let id = RootId::parse(id).ok_or_else(|| "Invalid root id".to_owned())?;
        let mut state = self.lock();
        // A root the watch worker relocated is read before this changes the
        // roots file, so the write does not undo it.
        state.take_watch_feedback();
        state.quiesce();
        let unavailable = state.status.clone();
        let app = state.app.as_mut().ok_or(unavailable)?;
        app.pick_root(&id, path)
            .map_err(|error| error.to_string())?;
        if let Some(worker) = state.watch.as_mut() {
            worker.watch(id.clone());
        }
        state.scan_wanted = true;
        state.stale = true;
        state.status = "Selected the surviving clone path".into();
        state.bump();
        Ok(())
    }

    /// Spawn the owed scan, and on the first call finish any import a crash
    /// left open. Never blocks.
    pub fn start_scan(&self) -> Result<(), String> {
        let mut state = self.lock();
        if state.app.is_none() {
            return Ok(());
        }
        if !state.recovery_started {
            state.recovery_started = true;
            if state.job.is_none() {
                let (db, journal) = (self.db_path.clone(), self.journal_dir.clone());
                state.job = Some(std::thread::spawn(move || run_recovery(&db, &journal)));
            }
        }
        if state.scan_wanted && state.walking.is_none() && state.projecting.is_none() {
            let app = state.app.as_ref().expect("checked above");
            let scan = app.spawn_scan(ScanOptions::library_default());
            state.walking = Some(scan);
            state.scan_wanted = false;
            state.status = "Scanning library folders".into();
            state.bump();
        }
        Ok(())
    }

    /// Stop the running pass as the window closes (contract section 17.5). An
    /// import in flight is the journal's to finish: the next launch recovers it.
    pub fn shutdown(&self) {
        let mut state = self.lock();
        if let Some(scan) = state.walking.take() {
            scan.abandon();
        }
        if let Some(mut worker) = state.watch.take() {
            worker.stop();
        }
    }

    /// What the folder watcher has done so far. Test seam.
    #[doc(hidden)]
    pub fn watch_stats(&self) -> WatchStats {
        self.lock()
            .watch
            .as_ref()
            .map(WatchWorker::stats)
            .unwrap_or_default()
    }

    /// Hand the watch worker `kind` for the root `id` as if the watcher had
    /// reported it, for a case no test can make the OS produce on demand
    /// (an event queue overflow). Test seam.
    #[doc(hidden)]
    pub fn inject_watch_event(&self, id: &str, kind: WatchKind) -> Result<(), String> {
        let root = RootId::parse(id).ok_or_else(|| "Invalid root id".to_owned())?;
        let state = self.lock();
        let worker = state
            .watch
            .as_ref()
            .ok_or_else(|| "No folder watcher is running".to_owned())?;
        worker.send(WatchCommand::Inject(WatchEvent { root, kind }));
        Ok(())
    }

    /// Synchronous acceptance seam for one mounted-volume folder.
    pub fn import_folder_now(
        &self,
        folder: impl AsRef<Path>,
        erase_requested: bool,
    ) -> Result<ShootId, String> {
        let target = self.import_target()?;
        let (plan, _) = import_plan(folder.as_ref(), target, erase_requested)?;
        let shoot = run_import(&self.db_path, &self.journal_dir, plan, None)?;
        let mut state = self.lock();
        state.stale = true;
        state.bump();
        Ok(shoot)
    }

    /// Synchronous acceptance seam for one erase pass.
    pub fn erase_now(&self, shoot: ShootId) -> Result<EraseReport, String> {
        let report = run_erase(&self.db_path, &self.journal_dir, shoot)?;
        let mut state = self.lock();
        state
            .notices
            .insert(shoot.to_string(), erase_notices(&report));
        state.status = erase_status(&report);
        state.stale = true;
        state.bump();
        Ok(report)
    }

    fn import_target(&self) -> Result<(RootId, PathBuf), String> {
        let state = self.lock();
        let unavailable = state.status.clone();
        let app = state.app.as_ref().ok_or(unavailable)?;
        app.roots()
            .iter()
            .find(|root| app.status(root) == RootStatus::Available)
            .map(|root| (root.id.clone(), root.path.clone()))
            .ok_or_else(|| "Add an available library folder before importing".to_owned())
    }

    /// Collect what finished since the last call and start the next read.
    fn refresh(&self, state: &mut State) {
        state.take_watch_feedback();
        if let Some(scan) = state.walking.as_ref() {
            let mut latest = None;
            while let Some(progress) = scan.try_progress() {
                latest = Some(progress);
            }
            if latest.is_some() {
                state.progress = latest;
                state.stale = true;
                state.bump();
            }
        }
        if state
            .walking
            .as_ref()
            .is_some_and(AppScanHandle::is_finished)
        {
            let scan = state.walking.take().expect("checked above");
            state.projecting = Some(std::thread::spawn(move || scan.join_reporting()));
            state.stale = true;
            state.bump();
        }
        if state
            .projecting
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            let joined = state.projecting.take().expect("checked above").join();
            state.progress = None;
            match joined {
                Ok(Ok((report, refused))) => {
                    state.status = scan_status(&report, &refused);
                    state.report = Some(report);
                    state.refused = refused;
                }
                Ok(Err(error)) => state.status = format!("Library scan failed: {error}"),
                Err(_) => state.status = "Library scan thread panicked".into(),
            }
            state.stale = true;
            state.bump();
        }
        if state.job.as_ref().is_some_and(JoinHandle::is_finished) {
            let outcome = state.job.take().expect("checked above").join();
            state.import_cancel = None;
            match outcome {
                Ok(outcome) => {
                    if !outcome.status.is_empty() {
                        state.status = outcome.status;
                    }
                    if let Some((shoot, notices)) = outcome.notices {
                        state.notices.insert(shoot, notices);
                    }
                }
                Err(_) => state.status = "An import thread panicked".into(),
            }
            state.stale = true;
            state.bump();
        }
        if state.reading.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Ok(projection) = state.reading.take().expect("checked above").join() {
                state.projection = projection;
                state.bump();
            }
        }
        // A running import moves only in its journal, so keep reading it.
        if state.job.is_some() {
            state.stale = true;
        }
        if state.stale && state.reading.is_none() {
            state.stale = false;
            let (db, journal) = (self.db_path.clone(), self.journal_dir.clone());
            let (roots, notices) = (state.root_paths(), state.notices.clone());
            state.reading = Some(std::thread::spawn(move || {
                read_projection(&db, &journal, &roots, &notices)
            }));
            state.bump();
        }
    }

    fn build_snapshot(&self, state: &State) -> LibrarySnapshot {
        let mut roots = Vec::new();
        if let Some(app) = &state.app {
            for root in app.roots() {
                let (unreadable, nested_roots) = state
                    .report
                    .as_ref()
                    .and_then(|report| report.roots.iter().find(|line| line.id == root.id))
                    .and_then(|line| match &line.result {
                        RootScanResult::Scanned { end, .. } => {
                            Some((end.unreadable.clone(), end.nested_roots.clone()))
                        }
                        _ => None,
                    })
                    .unwrap_or_default();
                let mut folders: Vec<PathBuf> = state
                    .projection
                    .folders
                    .iter()
                    .filter(|folder| folder.path.starts_with(&root.path))
                    .map(|folder| folder.path.clone())
                    .collect();
                folders.sort();
                let status = app.status(root);
                let status = match state.relocated.get(&root.id.to_string()) {
                    Some(from) if status == RootStatus::Available => {
                        LibraryRootStatus::Relocated { from: from.clone() }
                    }
                    _ => map_status(status),
                };
                roots.push(LibraryRootView {
                    id: root.id.to_string(),
                    path: root.path.clone(),
                    status,
                    folders,
                    unreadable,
                    nested_roots,
                });
            }
        } else if let Some(status) = &state.load_failure {
            roots.push(LibraryRootView {
                id: String::new(),
                path: crate::library::roots_file_path(&self.db_path),
                status: status.clone(),
                folders: Vec::new(),
                unreadable: Vec::new(),
                nested_roots: Vec::new(),
            });
        }
        let scanning = state.walking.is_some() || state.projecting.is_some();
        let progress = match (&state.progress, state.projecting.is_some()) {
            (_, true) => "Reading sidecars for the scanned photos".to_owned(),
            (Some(progress), _) => format!(
                "Scanning: {} entries walked, {} photos found",
                progress.walked, progress.photos
            ),
            (None, false) if state.walking.is_some() => "Scanning library folders".to_owned(),
            (None, false) => String::new(),
        };
        LibrarySnapshot {
            revision: state.revision,
            entries: state.projection.entries.clone(),
            folders: state.projection.folders.clone(),
            roots,
            sources: state.sources.clone(),
            imports: state.projection.imports.clone(),
            journal_error: state.projection.journal_error.clone(),
            refused_sidecars: state
                .refused
                .iter()
                .map(|(path, reason)| format!("{}: {reason}", path.display()))
                .collect(),
            scanning,
            importing: state.job.is_some(),
            import_cancellable: state.import_cancel.is_some(),
            busy: scanning
                || state.job.is_some()
                || state.reading.is_some()
                || state.stale
                || (state.scan_wanted && state.app.is_some()),
            progress,
            status: state.status.clone(),
            index_notice: state.index_notice.clone(),
            startup_notices: state.startup_notices.clone(),
            watching: state
                .watch
                .as_ref()
                .is_some_and(|worker| !worker.watched.is_empty()),
        }
    }
}

impl LibraryController {
    /// Keep the Picasa-import log and the trash undo journal in `dir`, the
    /// state directory the instance lock holds. Set once, at startup.
    pub fn set_state_dir(&self, dir: PathBuf) {
        let _ = self.state_dir.set(dir);
    }

    /// The state directory: the one set at startup, else the index's.
    pub fn state_dir(&self) -> PathBuf {
        match self.state_dir.get() {
            Some(dir) => dir.clone(),
            None => self
                .db_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        }
    }

    fn picasa_log(&self) -> PathBuf {
        crate::picasa::log_path(&self.state_dir())
    }

    /// The metadata store the Picasa import writes through (WI-17), over the
    /// open library's index and album book. Refused while no library is open.
    fn picasa_store(&self) -> Result<SidecarMetadata, String> {
        {
            let state = self.lock();
            if state.app.is_none() {
                return Err(state.status.clone());
            }
        }
        let index = CatalogIndex::open(&self.db_path).map_err(|error| error.to_string())?;
        Ok(SidecarMetadata::production(index)
            .with_album_book(crate::library::album_book_path(&self.db_path)))
    }
}

/// The folder a launch opens and whether it joins the roots, once the named
/// folder and the persisted roots are known. A named folder is added. With no
/// named folder, the first persisted root is opened and nothing is added, so
/// an existing profile keeps its roots. With neither, the silent default
/// (`default`, normally ~/Pictures) is opened and added, unless the first-run
/// setup is pending: then it is only opened, never added, so no scan starts
/// before the user leaves the setup window.
pub fn launch_folder(
    named: Option<PathBuf>,
    persisted: &[PathBuf],
    setup_pending: bool,
    default: impl FnOnce() -> Result<(PathBuf, bool), String>,
) -> Result<(PathBuf, bool), String> {
    if let Some(root) = named {
        return Ok((root, true));
    }
    if let Some(first) = persisted.first() {
        return Ok((first.clone(), false));
    }
    let (dir, pictures) = default()?;
    Ok((dir, pictures && !setup_pending))
}

const SYNC_PICK_REFUSED: &str = "The folder dialog runs through the async path";

/// The native dialog for `kind`, awaited. rfd drives it on its own platform
/// path (the main thread on macOS), so this future is safe on any executor.
/// Never `block_on` here: a Task runs on an executor thread and that panics.
async fn pick_path(kind: fotella_ui::gallery::PickKind) -> Option<PathBuf> {
    use fotella_ui::gallery::PickKind;
    let dialog = rfd::AsyncFileDialog::new();
    let handle = match kind {
        PickKind::AddFolder => {
            dialog
                .set_title("Add Folder to Library")
                .pick_folder()
                .await
        }
        PickKind::AddFile => dialog.set_title("Add Photo").pick_file().await,
        PickKind::RootFolder => {
            dialog
                .set_title("Choose the Surviving Library Folder")
                .pick_folder()
                .await
        }
        PickKind::PicasaDb3 => {
            let mut dialog = dialog.set_title("Import Picasa Library: choose the db3 folder");
            if let Some(start) = crate::picasa::suggested_db3_folders().into_iter().next() {
                dialog = dialog.set_directory(start);
            }
            dialog.pick_folder().await
        }
    };
    handle.map(|h| h.path().to_path_buf())
}

impl LibrarySurface for LibraryController {
    fn set_wake_hook(&self, wake: Arc<dyn Fn() + Send + Sync>) -> bool {
        let mut state = self.lock();
        state.wake = Some(Arc::clone(&wake));
        if let Some(worker) = state.watch.as_ref() {
            lock_shared(&worker.shared).wake = Some(wake);
        }
        true
    }

    fn snapshot(&self) -> LibrarySnapshot {
        self.serve_open_requests();
        let mut state = self.lock();
        self.refresh(&mut state);
        if let Some(cached) = state
            .cached
            .as_ref()
            .filter(|c| c.revision == state.revision)
        {
            return cached.clone();
        }
        let snapshot = self.build_snapshot(&state);
        state.cached = Some(snapshot.clone());
        snapshot
    }

    fn start_scan(&self) -> Result<(), String> {
        LibraryController::start_scan(self)
    }

    fn rescan(&self) -> Result<(), String> {
        {
            let mut state = self.lock();
            if state.app.is_some() {
                state.scan_wanted = true;
                state.stale = true;
                state.bump();
            }
        }
        LibraryController::start_scan(self)
    }

    fn reread(&self) {
        let mut state = self.lock();
        state.stale = true;
        state.bump();
    }

    fn pick_dialog(
        &self,
        kind: fotella_ui::gallery::PickKind,
    ) -> Option<fotella_ui::gallery::PickFuture> {
        use fotella_ui::gallery::PickKind;
        if kind == PickKind::PicasaDb3 && self.picasa_store().is_err() {
            return None;
        }
        Some(Box::pin(pick_path(kind)))
    }

    fn add_picked_file(&self, file: &Path) -> Result<(), String> {
        self.add_file_path(file)
    }

    fn pick_root_at(&self, id: &str, folder: &Path) -> Result<(), String> {
        self.pick_root_path(id, folder)
    }

    fn pick_add_folder(&self) -> Result<(), String> {
        Err(SYNC_PICK_REFUSED.into())
    }

    fn add_watched_folder(&self, folder: &Path) -> Result<(), String> {
        // A folder that is already a root is success: `add_root_path` answers
        // `AlreadyPresent` and adds nothing.
        self.add_root_path(folder).map(|_| ())
    }

    fn pick_picasa_db3(&self) -> Result<Option<PathBuf>, String> {
        self.picasa_store()?;
        Err(SYNC_PICK_REFUSED.into())
    }

    fn picasa_preview(
        &self,
        db3: &Path,
    ) -> Result<fotella_ui::metadata::PicasaImportReport, String> {
        crate::picasa::preview(&self.picasa_store()?, db3)
    }

    fn picasa_apply(&self, db3: &Path) -> Result<fotella_ui::metadata::PicasaImportReport, String> {
        let report = crate::picasa::apply(&self.picasa_store()?, db3, &self.picasa_log())?;
        self.reread();
        Ok(report)
    }

    fn picasa_undo(&self) -> Result<String, String> {
        let undone = crate::picasa::undo_last(&self.picasa_store()?, &self.picasa_log())?;
        self.reread();
        Ok(format!(
            "Picasa import undone: {} removed, {} kept because they changed, {} albums removed",
            undone.removed, undone.kept, undone.albums_removed
        ))
    }

    fn trash_journal_path(&self) -> Option<PathBuf> {
        Some(
            self.state_dir()
                .join(fotella_ui::gallery::TRASH_UNDO_JOURNAL),
        )
    }

    fn take_focus_request(&self) -> bool {
        let mut state = self.lock();
        std::mem::replace(&mut state.focus_requested, false)
    }

    fn picasa_undo_available(&self) -> bool {
        crate::picasa::has_import(&self.picasa_log())
    }

    fn pick_add_file(&self) -> Result<(), String> {
        Err(SYNC_PICK_REFUSED.into())
    }

    fn remove_root(&self, id: &str) -> Result<(), String> {
        self.remove_root_id(id).map(|_| ())
    }

    fn pick_root(&self, _id: &str) -> Result<(), String> {
        Err(SYNC_PICK_REFUSED.into())
    }

    fn refresh_sources(&self) -> Result<(), String> {
        let mut state = self.lock();
        let unavailable = state.status.clone();
        let app = state.app.as_ref().ok_or(unavailable)?;
        let mut sources = Vec::new();
        for device in app.devices().map_err(|error| error.to_string())? {
            sources.push(
                match app.discover(&device).map_err(|error| error.to_string())? {
                    Discovery::Dcim {
                        volume, folders, ..
                    } => {
                        let (label, capability) = match &device {
                            fotella_catalog::Device::Direct(d) => (
                                format!("{} ({})", d.name, volume.display()),
                                match d.protocol {
                                    DirectProtocol::Ptp => "direct USB PTP import supported".into(),
                                    DirectProtocol::Mtp => "direct USB MTP import supported".into(),
                                },
                            ),
                            fotella_catalog::Device::MountedVolume { .. } => (
                                volume.display().to_string(),
                                "mounted-volume DCIM import supported".into(),
                            ),
                        };
                        ImportSourceView {
                            label,
                            folders,
                            capability,
                            supported: true,
                        }
                    }
                    Discovery::NoDcim { volume } => ImportSourceView {
                        label: volume.display().to_string(),
                        folders: Vec::new(),
                        capability: "mounted volume has no DCIM directory".into(),
                        supported: false,
                    },
                    Discovery::Unsupported { device } => ImportSourceView {
                        label: device.name,
                        folders: Vec::new(),
                        capability: match device.protocol {
                            DirectProtocol::Ptp => "direct PTP is unsupported in 1.0".into(),
                            DirectProtocol::Mtp => "direct MTP is unsupported in 1.0".into(),
                        },
                        supported: false,
                    },
                },
            );
        }
        state.sources = sources;
        state.bump();
        Ok(())
    }

    fn import_folder(&self, folder: &Path, erase: bool) -> Result<(), String> {
        let target = self.import_target()?;
        let mut state = self.lock();
        if state.job.is_some() {
            return Err("An import or erase is already running".into());
        }
        let (db, journal) = (self.db_path.clone(), self.journal_dir.clone());
        let source = folder.to_path_buf();
        let cancel = Arc::new(AtomicBool::new(false));
        state.import_cancel = Some(Arc::clone(&cancel));
        state.job = Some(std::thread::spawn(move || {
            import_job(&db, &journal, &source, target, erase, cancel)
        }));
        state.status = format!("Importing {}", folder.display());
        state.bump();
        Ok(())
    }

    fn rebuild_index(&self) -> Result<(), String> {
        self.rebuild_index_now()
    }

    fn cancel_import(&self) -> Result<(), String> {
        let mut state = self.lock();
        let Some(flag) = state.import_cancel.as_ref() else {
            return Err("No import is running".into());
        };
        flag.store(true, Ordering::SeqCst);
        state.status = "Cancelling the import. The photo in flight finishes cleanly first".into();
        state.bump();
        Ok(())
    }

    fn quarantined_index_files(&self) -> Vec<fotella_ui::gallery::QuarantinedIndexFile> {
        let now = SystemTime::now();
        crate::index_recovery::list_quarantined(&self.db_path)
            .into_iter()
            .map(|(path, age)| fotella_ui::gallery::QuarantinedIndexFile {
                name: path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                date: crate::index_recovery::quarantine_date(now, age),
                path,
            })
            .collect()
    }

    fn remove_quarantined_index_file(&self, path: &Path) -> Result<(), String> {
        crate::index_recovery::remove_quarantined(&self.db_path, path).map_err(|e| e.to_string())
    }

    fn erase_shoot(&self, shoot: &str) -> Result<(), String> {
        let shoot = ShootId::parse_hex(shoot).ok_or_else(|| "Invalid shoot id".to_owned())?;
        let mut state = self.lock();
        if state.job.is_some() {
            return Err("An import or erase is already running".into());
        }
        let (db, journal) = (self.db_path.clone(), self.journal_dir.clone());
        state.job = Some(std::thread::spawn(move || {
            match run_erase(&db, &journal, shoot) {
                Ok(report) => JobOutcome {
                    status: erase_status(&report),
                    notices: Some((shoot.to_string(), erase_notices(&report))),
                },
                Err(reason) => JobOutcome {
                    status: format!("Erase failed: {reason}"),
                    notices: Some((shoot.to_string(), vec![format!("Erase failed: {reason}")])),
                },
            }
        }));
        state.status = format!("Erasing the verified sources of shoot {shoot}");
        state.bump();
        Ok(())
    }
}

fn importer(db_path: &Path, journal_dir: &Path) -> Result<Importer, String> {
    let journal = ImportJournal::open(journal_dir).map_err(|error| error.to_string())?;
    let metadata = SidecarMetadata::production(
        CatalogIndex::open(db_path).map_err(|error| error.to_string())?,
    )
    .with_album_book(crate::library::album_book_path(db_path));
    let index = CatalogIndex::open(db_path).map_err(|error| error.to_string())?;
    // The importer reads the roots file beside the path it is given for the
    // library database, so it gets a name in the roots directory. It opens
    // nothing else at that path.
    let roots_beside =
        crate::library::settings_scope_dir(db_path).join(db_path.file_name().unwrap_or_default());
    Ok(Importer::new(journal, metadata, index, roots_beside))
}

/// Walk one camera folder with the bounded walk. An unreadable descendant is
/// skipped and returned, so one bad directory on a card does not refuse the
/// rest of it; a truncated walk is refused, because it would import part of a
/// card and say nothing.
fn import_plan(
    folder: &Path,
    target: (RootId, PathBuf),
    erase_requested: bool,
) -> Result<(ImportPlan, Vec<PathBuf>), String> {
    let (root, root_dir) = target;
    let mut sources = Vec::new();
    let end = Scanner::with_defaults()
        .scan_each(folder, |photo| {
            sources.push(photo.path);
            Ok(())
        })
        .map_err(|error| error.to_string())?;
    if end.stop != ScanStop::Complete {
        return Err(format!("the walk of {} stopped early", folder.display()));
    }
    if sources.is_empty() {
        return Err(format!("{} contains no supported photos", folder.display()));
    }
    // The walk yields directory order, which differs by filesystem (APFS sorts,
    // ext4 and btrfs do not). A shoot's entry numbers are positions in this
    // list, and they reach the journal and the erase report, so fix the order
    // by path.
    sources.sort();
    let dest_dir = root_dir.join(IMPORT_FOLDER);
    std::fs::create_dir_all(&dest_dir)
        .map_err(|error| format!("cannot create {}: {error}", dest_dir.display()))?;
    let plan = ImportPlan {
        sources,
        root_dir,
        root,
        dest_dir,
        erase_requested,
    };
    Ok((plan, end.unreadable))
}

fn run_import(
    db_path: &Path,
    journal_dir: &Path,
    plan: ImportPlan,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<ShootId, String> {
    let mut importer = importer(db_path, journal_dir)?;
    if let Some(flag) = cancel {
        importer = importer.with_cancel_flag(flag);
    }
    importer.run(&plan).map_err(|error| error.to_string())
}

/// A cancelled import's summary, from its journal: "Imported N, cancelled
/// M". Erase never runs after a cancel: the import job never erases, and the
/// erase pass refuses a shoot that is not erase-eligible.
fn cancelled_summary(journal_dir: &Path, shoot: ShootId) -> String {
    let counted = ImportJournal::open(journal_dir)
        .and_then(|journal| journal.view(shoot))
        .map(|view| {
            let count = |s: ImportState| view.entries.iter().filter(|e| **e == s).count();
            (count(ImportState::Cataloged), count(ImportState::Cancelled))
        });
    match counted {
        Ok((imported, cancelled)) => format!("Imported {imported}, cancelled {cancelled}"),
        Err(error) => {
            format!("Import {shoot} was cancelled. Its journal could not be read: {error}")
        }
    }
}

fn import_job(
    db_path: &Path,
    journal_dir: &Path,
    folder: &Path,
    target: (RootId, PathBuf),
    erase: bool,
    cancel: Arc<AtomicBool>,
) -> JobOutcome {
    let flag = Some(Arc::clone(&cancel));
    let imported = import_plan(folder, target, erase)
        .and_then(|(plan, skipped)| Ok((run_import(db_path, journal_dir, plan, flag)?, skipped)));
    match imported {
        Ok((shoot, _)) if cancel.load(Ordering::SeqCst) => JobOutcome {
            status: cancelled_summary(journal_dir, shoot),
            notices: None,
        },
        Ok((shoot, skipped)) => JobOutcome {
            status: format!("Import {shoot} reached the durable journal"),
            notices: (!skipped.is_empty()).then(|| {
                let lines = skipped
                    .iter()
                    .map(|path| format!("skipped unreadable: {}", path.display()))
                    .collect();
                (shoot.to_string(), lines)
            }),
        },
        Err(reason) => JobOutcome {
            status: format!("Import of {} failed: {reason}", folder.display()),
            notices: None,
        },
    }
}

fn run_erase(db_path: &Path, journal_dir: &Path, shoot: ShootId) -> Result<EraseReport, String> {
    importer(db_path, journal_dir)?
        .erase(shoot)
        .map_err(|error| error.to_string())
}

/// Finish what a crash left open. A clean journal says nothing.
fn run_recovery(db_path: &Path, journal_dir: &Path) -> JobOutcome {
    let recovered = importer(db_path, journal_dir)
        .and_then(|mut importer| importer.recover().map_err(|error| error.to_string()));
    JobOutcome {
        status: match recovered {
            Ok(report) if report.resumed.is_empty() => String::new(),
            Ok(report) => format!(
                "Resumed {} interrupted import entries",
                report.resumed.len()
            ),
            Err(reason) => format!("Import recovery failed: {reason}"),
        },
        notices: None,
    }
}

/// Every reason a source stayed on the card, the whole-shoot refusal included.
/// Add `banners` to `notices`, skipping a line already shown, and keep the
/// newest `MAX_NOTICES`. One offline root then shows one banner.
fn push_banners(notices: &mut Vec<String>, banners: Vec<String>) {
    for banner in banners {
        if !notices.contains(&banner) {
            notices.push(banner);
        }
    }
    let over = notices.len().saturating_sub(MAX_NOTICES);
    notices.drain(..over);
}

fn erase_notices(report: &EraseReport) -> Vec<String> {
    report
        .blocked
        .iter()
        .map(|reason| format!("Erase refused: {reason}"))
        .chain(report.notices().into_iter().map(|notice| notice.message))
        .collect()
}

fn erase_status(report: &EraseReport) -> String {
    match &report.blocked {
        Some(reason) => format!("Erase refused: {reason}"),
        None => format!(
            "Erased {} sources; {} left on the card",
            report.erased.len(),
            report.failed.len() + report.refused.len()
        ),
    }
}

fn scan_status(report: &LibraryScanReport, refused: &[(PathBuf, String)]) -> String {
    let (mut photos, mut skipped) = (0, 0);
    for line in &report.roots {
        if let RootScanResult::Scanned { end, .. } = &line.result {
            photos += end.photos;
            skipped += end.unreadable.len() + end.nested_roots.len();
        }
    }
    let mut status = format!("Library scan finished: {photos} photos");
    if skipped > 0 {
        status += &format!(", {skipped} folders skipped (see the Folder Manager)");
    }
    if !refused.is_empty() {
        status += &format!(", {} sidecars refused", refused.len());
    }
    // WI-08: volumes whose file system refused the sidecar lock file's
    // advisory lock; there only this process's writes are serialized.
    let unlocked = crate::sidecar::cross_process_unsupported_roots();
    if !unlocked.is_empty() {
        let names: Vec<String> = unlocked.iter().map(|r| r.display().to_string()).collect();
        status += &format!(
            "; sidecar writes are not safe against another Fotella process on {}",
            names.join(", ")
        );
    }
    status
}

fn map_status(status: RootStatus) -> LibraryRootStatus {
    match status {
        RootStatus::Available => LibraryRootStatus::Available,
        RootStatus::Absent => LibraryRootStatus::Absent,
        RootStatus::MarkerMissing => LibraryRootStatus::MarkerMissing,
        RootStatus::MarkerUnreadable | RootStatus::TokenMismatch { .. } => {
            LibraryRootStatus::Unreadable
        }
        RootStatus::Cloned { .. } => LibraryRootStatus::Cloned,
    }
}

/// The index and the journal as the window shows them. Stats every row, so it
/// runs off the window's thread once the window is open.
fn read_projection(
    db_path: &Path,
    journal_dir: &Path,
    roots: &[PathBuf],
    notices: &HashMap<String, Vec<String>>,
) -> Projection {
    let (entries, folders) = project_index(db_path, roots);
    let (imports, journal_error) = journal_progress(journal_dir, notices);
    Projection {
        entries: Arc::new(entries),
        folders: Arc::new(folders),
        imports,
        journal_error,
    }
}

/// Fast startup projection from cached SQLite columns (`path`, `mtime_unix`)
/// with zero per-photo filesystem `stat`/`is_file` calls on the main thread.
fn read_projection_cached(
    db_path: &Path,
    journal_dir: &Path,
    roots: &[PathBuf],
    notices: &HashMap<String, Vec<String>>,
) -> Projection {
    let (entries, folders) = project_index_cached(db_path, roots);
    let (imports, journal_error) = journal_progress(journal_dir, notices);
    Projection {
        entries: Arc::new(entries),
        folders: Arc::new(folders),
        imports,
        journal_error,
    }
}

fn project_index_cached(db_path: &Path, roots: &[PathBuf]) -> (Vec<Entry>, Vec<Folder>) {
    let Some(root) = roots.first() else {
        return (Vec::new(), Vec::new());
    };
    let store = match CatalogIndex::open(db_path) {
        Ok(index) => SidecarMetadata::production(index),
        Err(error) => {
            eprintln!("cannot open index {}: {error}", db_path.display());
            return (Vec::new(), Vec::new());
        }
    };
    let rows = store
        .with_index(|index| index.all_paths_with_mtime())
        .unwrap_or_else(|error| {
            eprintln!("cannot read index {}: {error}", db_path.display());
            Vec::new()
        });
    let order = store.capture_order().unwrap_or_else(|reason| {
        eprintln!("capture date order unavailable ({reason}); using file name order");
        Vec::new()
    });
    let rank: HashMap<&Path, usize> = order
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let mut dirs: BTreeMap<PathBuf, (Option<SystemTime>, Vec<Entry>)> = BTreeMap::new();
    for (path_str, mtime_unix) in rows {
        let path = PathBuf::from(path_str);
        if !roots.iter().any(|r| path.starts_with(r)) {
            continue;
        }
        let caption = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dir = path.parent().unwrap_or(root).to_path_buf();
        let modified = mtime_unix.and_then(|secs| {
            if secs >= 0 {
                SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs as u64))
            } else {
                SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(secs.unsigned_abs()))
            }
        });
        let slot = dirs.entry(dir).or_default();
        slot.0 = slot.0.max(modified);
        slot.1.push(Entry { path, caption });
    }
    let mut dirs: Vec<_> = dirs.into_iter().collect();
    dirs.sort_by(|(a, (da, _)), (b, (db, _))| db.cmp(da).then_with(|| a.cmp(b)));
    let (mut entries, mut folders) = (Vec::new(), Vec::new());
    for (path, (date, mut photos)) in dirs {
        photos.sort_by_key(|e| rank.get(e.path.as_path()).copied().unwrap_or(usize::MAX));
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let start = entries.len();
        entries.extend(photos);
        folders.push(Folder {
            name,
            path,
            date,
            range: start..entries.len(),
        });
    }
    (entries, folders)
}

fn project_index(db_path: &Path, roots: &[PathBuf]) -> (Vec<Entry>, Vec<Folder>) {
    let Some(root) = roots.first() else {
        return (Vec::new(), Vec::new());
    };
    let store = match CatalogIndex::open(db_path) {
        Ok(index) => SidecarMetadata::production(index),
        Err(error) => {
            eprintln!("cannot open index {}: {error}", db_path.display());
            return (Vec::new(), Vec::new());
        }
    };
    let paths = store
        .with_index(|index| index.all_paths())
        .unwrap_or_else(|error| {
            eprintln!("cannot read index {}: {error}", db_path.display());
            Vec::new()
        });
    let order = store.capture_order().unwrap_or_else(|reason| {
        eprintln!("capture date order unavailable ({reason}); using file name order");
        Vec::new()
    });
    let entries = paths
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| roots.iter().any(|root| path.starts_with(root)) && path.is_file())
        .map(|path| {
            let caption = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            Entry { path, caption }
        })
        .collect();
    library_ordered(root, entries, &order)
}

/// Group the photos folder by folder for the gallery: the newest folder
/// first, then by path. Within a folder the photos follow `order`, the
/// index's capture-date order (capture date ascending, undated last, then
/// path); a photo missing from `order` follows, in file name order. A
/// folder's date is its newest photo's modification time: capture dates are
/// canonical strings and only the catalog's normaliser handles them, so the
/// folder order stays on mtime. A folder with no readable time sorts last.
pub fn library_ordered(
    root: &Path,
    entries: Vec<Entry>,
    order: &[PathBuf],
) -> (Vec<Entry>, Vec<Folder>) {
    let rank: HashMap<&Path, usize> = order
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let mut dirs: BTreeMap<PathBuf, (Option<SystemTime>, Vec<Entry>)> = BTreeMap::new();
    for e in entries {
        let dir = e.path.parent().unwrap_or(root).to_path_buf();
        let modified = std::fs::metadata(&e.path).and_then(|m| m.modified()).ok();
        let slot = dirs.entry(dir).or_default();
        slot.0 = slot.0.max(modified);
        slot.1.push(e);
    }
    let mut dirs: Vec<_> = dirs.into_iter().collect();
    dirs.sort_by(|(a, (da, _)), (b, (db, _))| db.cmp(da).then_with(|| a.cmp(b)));
    let (mut entries, mut folders) = (Vec::new(), Vec::new());
    for (path, (date, mut photos)) in dirs {
        // Stable, so unranked photos keep the incoming file name order.
        photos.sort_by_key(|e| rank.get(e.path.as_path()).copied().unwrap_or(usize::MAX));
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let start = entries.len();
        entries.extend(photos);
        folders.push(Folder {
            name,
            path,
            date,
            range: start..entries.len(),
        });
    }
    (entries, folders)
}

fn journal_progress(
    journal_dir: &Path,
    notices: &HashMap<String, Vec<String>>,
) -> (Vec<ImportProgressView>, Option<String>) {
    let journal = match ImportJournal::open(journal_dir) {
        Ok(journal) => journal,
        Err(error) => {
            return (
                Vec::new(),
                Some(format!("Import journal unreadable: {error}")),
            )
        }
    };
    let imports = journal
        .shoots()
        .into_iter()
        .filter_map(|shoot| {
            let view = journal.view(shoot).ok()?;
            let total = view.sealed.unwrap_or(view.entries.len() as u32) as usize;
            let completed = view
                .entries
                .iter()
                .filter(|state| {
                    matches!(
                        state,
                        ImportState::Cataloged
                            | ImportState::Erased
                            | ImportState::Duplicate
                            | ImportState::Failed
                            | ImportState::Cancelled
                    )
                })
                .count();
            let mut states = BTreeMap::new();
            for state in &view.entries {
                *states.entry(state.token().to_owned()).or_insert(0) += 1;
            }
            let eligible = journal.erase_eligible(shoot).unwrap_or(false);
            let erasable = view.entries.contains(&ImportState::Cataloged);
            let settled = completed == total && view.sealed.is_some();
            // Requested and finished but not eligible: say why there is no
            // button rather than leaving its absence to be noticed.
            let erase_refusal = (view.erase_requested && settled && !eligible).then(|| {
                let short = view
                    .entries
                    .iter()
                    .filter(|state| {
                        !matches!(
                            state,
                            ImportState::Cataloged | ImportState::Erased | ImportState::Duplicate
                        )
                    })
                    .count();
                format!("Erase not offered: {short} of {total} files did not reach the library")
            });
            Some(ImportProgressView {
                shoot: shoot.to_string(),
                completed,
                total,
                states: states.into_iter().collect(),
                erase_offered: view.erase_requested && eligible && erasable,
                erase_refusal,
                notices: notices.get(&shoot.to_string()).cloned().unwrap_or_default(),
            })
        })
        .collect();
    (imports, None)
}

#[cfg(test)]
mod banner_tests {
    use super::{push_banners, rearmed, root_lost_banner, BTreeSet, RootId};

    fn lost(offline: &mut BTreeSet<RootId>, id: &RootId, out: &mut Vec<String>) {
        out.extend(root_lost_banner(offline, id, "A"));
    }

    #[test]
    fn repeated_root_lost_gives_one_banner_until_restored() {
        let id = RootId::parse("fr-0123456789abcdef").unwrap();
        let (mut offline, mut out) = (BTreeSet::new(), Vec::new());
        lost(&mut offline, &id, &mut out);
        lost(&mut offline, &id, &mut out);
        assert_eq!(out.len(), 1);
        offline.remove(&id); // RootFound
        lost(&mut offline, &id, &mut out);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn rearm_with_root_present_allows_the_next_banner() {
        let id = RootId::parse("fr-0123456789abcdef").unwrap();
        let (mut offline, mut out) = (BTreeSet::new(), Vec::new());
        lost(&mut offline, &id, &mut out);
        rearmed(&mut offline, &id, false);
        lost(&mut offline, &id, &mut out);
        assert_eq!(out.len(), 1);
        rearmed(&mut offline, &id, true);
        lost(&mut offline, &id, &mut out);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn offline_banner_is_not_repeated() {
        let line = "Folder A is offline. Its photos are kept in the library as unavailable.";
        let mut notices = Vec::new();
        push_banners(&mut notices, vec![line.to_string(), line.to_string()]);
        push_banners(&mut notices, vec![line.to_string()]);
        assert_eq!(notices, vec![line.to_string()]);
    }
}
