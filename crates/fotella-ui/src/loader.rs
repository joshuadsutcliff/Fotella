//! Off-UI-thread image loading for the gallery.
//!
//! The UI never decodes. It hands item indices to a [`Pipeline`], whose worker
//! threads call a [`Loader`] and send results back over a channel the iced
//! runtime drains as messages. Requests form a stack, so the rows the user
//! scrolled to most recently are decoded first, and a worker skips any item
//! that has left the relevance window by the time it reaches it. That keeps a
//! fast scrollbar drag from queueing thousands of decodes nobody will see.
//!
//! The decode itself is behind [`Loader`] so `fotella-app` can supply it,
//! and so it can move to `fotella-thumb` without touching this crate.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::SystemTime;

use fotella_core::{MemoryGovernor, MemoryLease, PressureRelief};
use iced::futures::channel::mpsc::UnboundedSender;

use crate::edit::EditStore;

/// Decoded RGBA8 pixels.
#[derive(Debug, Clone)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The decode these pixels came from, when the loader can name it. Only
    /// the RAW route sets it today; every other decode leaves it `None`.
    pub source: Option<Arc<SourceDecode>>,
}

/// One shared source decode, as the routes that use its pixels report it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDecode {
    /// The decoder's own run number for the decode, unique in the process.
    pub run: u64,
    /// Words for the decode row after the backend: the decoder identity,
    /// what the decoder returned, how this route developed it, and the
    /// decoder's diagnostics.
    pub detail: String,
}

impl SourceDecode {
    /// The decode row a route's record leads with: `RAW decode: CPU, worker
    /// decode run <n>: <detail>`, under the job's backend `request`.
    pub fn node(
        &self,
        request: fotella_core::ComputeBackend,
    ) -> fotella_core::backend::ExecutedNode {
        let mut node = fotella_edit::decode_node(true, request);
        node.detail = format!(", worker decode run {}: {}", self.run, self.detail);
        node
    }
}

/// The decode row for pixels from `source`: the shared decode's own row when
/// the loader named one, otherwise the plain `Decode` row.
pub fn decode_row(
    source: Option<&SourceDecode>,
    request: fotella_core::ComputeBackend,
) -> fotella_core::backend::ExecutedNode {
    match source {
        Some(s) => s.node(request),
        None => fotella_edit::decode_node(false, request),
    }
}

/// Turns a file into pixels no larger than `max_edge` on either side.
/// Called from worker threads, never from the UI thread.
pub trait Loader: Send + Sync + 'static {
    fn load(&self, path: &Path, max_edge: u32) -> Result<Decoded, String>;

    /// What the status bar and the camera box show for `path`: its pixel
    /// size from the file header and its camera fields, without a decode.
    /// The default knows nothing.
    fn info(&self, _path: &Path) -> PhotoInfo {
        PhotoInfo::default()
    }

    /// What the loader's thumbnail cache holds against its ceiling, for the
    /// Performance panel. `None` for a loader with no cache.
    fn cache_status(&self) -> Option<CacheStatus> {
        None
    }

    /// Change the thumbnail cache's ceiling now, evicting to fit. A loader
    /// with no cache says so rather than pretending.
    fn set_memory_budget_mb(&self, _mb: u64) -> Result<(), String> {
        Err("this loader has no thumbnail cache".into())
    }

    /// Why `path` cannot be opened at all, before any decode is tried: for
    /// example a RAW file when the RAW worker failed its startup handshake
    /// (WI-34). The grid row and the lightbox say this. The default refuses
    /// nothing.
    fn refusal(&self, _path: &Path) -> Option<String> {
        None
    }

    /// Persistent notices the library window shows in its banner area, one
    /// line each. The default has none.
    fn notices(&self) -> Vec<String> {
        Vec::new()
    }
}

/// A thumbnail cache's state against its ceiling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStatus {
    /// The ceiling on cached thumbnail bytes, if one is set.
    pub budget_bytes: Option<u64>,
    /// Bytes of thumbnails the cache keeps on disk.
    pub live_bytes: u64,
    /// Bytes of those also held in memory.
    pub resident_bytes: u64,
    pub entries: usize,
    /// Thumbnails dropped to stay under the ceiling, on disk and in memory.
    pub evictions: u64,
    pub resident_evictions: u64,
    pub hits: u64,
    pub misses: u64,
}

/// One photo's facts read from its file, for the status bar and the Edit
/// screen's camera box.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhotoInfo {
    /// Pixel size, if the header could be read.
    pub dimensions: Option<(u32, u32)>,
    /// Camera fields as (label, value), in display order. `None` when the
    /// file carries no EXIF block; empty when it has one with none of the
    /// fields shown.
    pub camera: Option<Vec<(String, String)>>,
}

/// A worker's answer for one requested item.
#[derive(Debug, Clone)]
pub enum Loaded {
    Done(usize, Result<Decoded, String>),
    /// The item left the relevance window before a worker reached it. The UI
    /// should forget the request so it can be made again later.
    Skipped(usize),
}

struct Queue {
    stack: Vec<usize>,
    window: Range<usize>,
    /// Bumped by `replace_paths`. An answer for a request made under an older
    /// epoch names an index of the replaced path table, so it is dropped: it
    /// would otherwise land on whatever photo now holds that index.
    epoch: u64,
    shutdown: bool,
    /// Threads wanted, and threads running. A thread above the target exits
    /// the next time it looks for work, so a shrink never drops a request.
    target: usize,
    alive: usize,
    /// Names the next thread spawned.
    spawned: usize,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    rendered: Arc<RenderedCache>,
}

#[derive(Clone, PartialEq, Eq)]
struct RenderKey {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    edge: u32,
    version: u32,
    hash: u64,
}

struct CacheEntry {
    key: RenderKey,
    decoded: Decoded,
    _lease: MemoryLease,
}

struct RenderedCache {
    governor: Option<MemoryGovernor>,
    // Oldest first, newest last.
    entries: Mutex<Vec<CacheEntry>>,
}

impl RenderedCache {
    fn get(&self, key: &RenderKey) -> Option<Decoded> {
        let mut entries = self.entries.lock().unwrap();
        let index = entries.iter().position(|entry| &entry.key == key)?;
        let entry = entries.remove(index);
        let decoded = entry.decoded.clone();
        entries.push(entry);
        Some(decoded)
    }

    fn insert(&self, key: RenderKey, decoded: &Decoded) {
        let Some(governor) = &self.governor else {
            return;
        };
        let bytes = decoded.rgba.len() as u64;
        let mut entries = self.entries.lock().unwrap();
        let ceiling = governor.thumbnail_share_bytes();
        entries.retain(|entry| entry.key != key);
        let mut used: u64 = entries
            .iter()
            .map(|entry| entry.decoded.rgba.len() as u64)
            .sum();
        while !entries.is_empty() && used.saturating_add(bytes) > ceiling {
            used -= entries.remove(0).decoded.rgba.len() as u64;
        }
        if bytes > ceiling {
            return;
        }
        if let Ok(lease) = governor.try_acquire_thumbnail(bytes) {
            entries.push(CacheEntry {
                key,
                decoded: decoded.clone(),
                _lease: lease,
            });
        }
    }

    fn forget(&self, path: &Path) {
        self.entries
            .lock()
            .unwrap()
            .retain(|entry| entry.key.path != path);
    }
}

impl PressureRelief for RenderedCache {
    fn relieve(&self) -> u64 {
        let mut entries = self.entries.lock().unwrap();
        let bytes = entries
            .iter()
            .map(|entry| entry.decoded.rgba.len() as u64)
            .sum();
        entries.clear();
        bytes
    }
}

/// A pool of decode threads fed from a most-recent-first stack. The pool
/// can be resized while it runs; see [`Pipeline::set_workers`].
pub struct Pipeline {
    shared: Arc<Shared>,
    /// Entry index to the file to decode. A move or a copy updates it, so
    /// the photo loads from where it is now.
    paths: Arc<RwLock<Vec<PathBuf>>>,
    loader: Arc<dyn Loader>,
    edits: Option<Arc<dyn EditStore>>,
    max_edge: u32,
    tx: UnboundedSender<Loaded>,
    /// Starts one named thread. The real one is `std::thread::Builder`; a test
    /// swaps in one that fails.
    spawn: Spawner,
}

type Spawner = Arc<dyn Fn(String, Box<dyn FnOnce() + Send>) -> std::io::Result<()> + Send + Sync>;

fn os_spawner() -> Spawner {
    Arc::new(|name, job| {
        std::thread::Builder::new()
            .name(name)
            .spawn(job)
            .map(|_| ())
    })
}

/// Loads one whole photo with its saved edits applied, as a grid thumbnail is
/// made, off whichever thread holds it. Shares the pipeline's governed render
/// cache, so it adds no cache of its own.
#[derive(Clone)]
pub(crate) struct SlideLoader {
    loader: Arc<dyn Loader>,
    edits: Option<Arc<dyn EditStore>>,
    rendered: Arc<RenderedCache>,
}

impl SlideLoader {
    pub(crate) fn load(&self, path: &Path, edge: u32) -> Result<Decoded, String> {
        let d = self.loader.load(path, edge)?;
        Ok(render_edits(
            &self.rendered,
            self.edits.as_deref(),
            path,
            edge,
            d,
        ))
    }
}

impl Pipeline {
    pub(crate) fn slide_loader(&self) -> SlideLoader {
        SlideLoader {
            loader: self.loader.clone(),
            edits: self.edits.clone(),
            rendered: self.shared.rendered.clone(),
        }
    }

    pub fn new(
        paths: Arc<[PathBuf]>,
        loader: Arc<dyn Loader>,
        edits: Option<Arc<dyn EditStore>>,
        max_edge: u32,
        workers: usize,
        governor: Option<MemoryGovernor>,
        tx: UnboundedSender<Loaded>,
    ) -> Pipeline {
        Self::with_spawner(
            paths,
            loader,
            edits,
            max_edge,
            workers,
            governor,
            tx,
            os_spawner(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_spawner(
        paths: Arc<[PathBuf]>,
        loader: Arc<dyn Loader>,
        edits: Option<Arc<dyn EditStore>>,
        max_edge: u32,
        workers: usize,
        governor: Option<MemoryGovernor>,
        tx: UnboundedSender<Loaded>,
        spawn: Spawner,
    ) -> Pipeline {
        let rendered = Arc::new(RenderedCache {
            governor: governor.clone(),
            entries: Mutex::new(Vec::new()),
        });
        if let Some(governor) = governor {
            let relief: Arc<dyn PressureRelief> = rendered.clone();
            governor.register_relief(&relief);
        }
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                stack: Vec::new(),
                window: 0..0,
                epoch: 0,
                shutdown: false,
                target: 0,
                alive: 0,
                spawned: 0,
            }),
            wake: Condvar::new(),
            rendered,
        });
        let p = Pipeline {
            shared,
            paths: Arc::new(RwLock::new(paths.to_vec())),
            loader,
            edits,
            max_edge,
            tx,
            spawn,
        };
        p.set_workers(workers);
        p
    }

    /// Run `n` decode threads, at least one. Growing spawns threads at once;
    /// shrinking lets each surplus thread finish the decode it is on and exit,
    /// so nothing queued is lost. A thread the system refuses to start is
    /// reported and skipped: the pool keeps the threads it has and runs with
    /// fewer than asked. [`Pipeline::workers`] shows the gap.
    pub fn set_workers(&self, n: usize) {
        let mut q = self.shared.queue.lock().unwrap();
        q.target = n.max(1);
        while q.alive < q.target {
            let (shared, paths, loader, edits, tx) = (
                self.shared.clone(),
                self.paths.clone(),
                self.loader.clone(),
                self.edits.clone(),
                self.tx.clone(),
            );
            let max_edge = self.max_edge;
            let name = format!("fotella-load-{}", q.spawned);
            let job: Box<dyn FnOnce() + Send> =
                Box::new(move || work(&shared, &paths, &*loader, edits.as_deref(), max_edge, &tx));
            if let Err(error) = (self.spawn)(name.clone(), job) {
                eprintln!(
                    "loader: cannot start {name}: {error}; running with {} of {} decode threads",
                    q.alive, q.target
                );
                break;
            }
            q.alive += 1;
            q.spawned += 1;
        }
        drop(q);
        self.shared.wake.notify_all();
    }

    /// The threads asked for, and the threads still running. They differ only
    /// briefly after a shrink, while a surplus thread finishes its decode.
    pub fn workers(&self) -> (usize, usize) {
        let q = self.shared.queue.lock().unwrap();
        (q.target, q.alive)
    }

    /// Queue `items` ahead of everything already queued, first item first,
    /// and make `window` the range still worth decoding.
    pub fn request(&self, items: &[usize], window: Range<usize>) {
        let mut q = self.shared.queue.lock().unwrap();
        q.window = window;
        q.stack.extend(items.iter().rev());
        drop(q);
        self.shared.wake.notify_all();
    }

    /// Decode entry `index` from `path` from now on: a moved photo's new
    /// path, or, one past the last entry, a copy's.
    pub fn set_path(&self, index: usize, path: PathBuf) {
        let mut paths = self.paths.write().unwrap();
        match index.cmp(&paths.len()) {
            std::cmp::Ordering::Less => paths[index] = path,
            std::cmp::Ordering::Equal => paths.push(path),
            std::cmp::Ordering::Greater => {
                paths.resize(index, PathBuf::new());
                paths.push(path);
            }
        }
    }

    /// Replace the entry path table for a newly adopted library projection and
    /// clear pending requests from the previous projection, reusing the
    /// existing decode worker pool and rendered cache.
    pub fn replace_paths(&self, new_paths: Vec<PathBuf>) {
        let mut q = self.shared.queue.lock().unwrap();
        q.stack.clear();
        q.window = 0..0;
        q.epoch += 1;
        drop(q);
        *self.paths.write().unwrap() = new_paths;
    }

    /// The path entry `index` decodes from, if it has one.
    pub fn path(&self, index: usize) -> Option<PathBuf> {
        self.paths.read().unwrap().get(index).cloned()
    }

    /// Release cached renders for this entry's current path.
    pub fn forget_rendered(&self, index: usize) {
        if let Some(path) = self.path(index) {
            self.shared.rendered.forget(&path);
        }
    }

    /// Requests still waiting for a worker.
    pub fn queued(&self) -> usize {
        self.shared.queue.lock().unwrap().stack.len()
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.shared.queue.lock().unwrap().shutdown = true;
        self.shared.wake.notify_all();
    }
}

/// Render the stored record over the loader's pixels, caching float renders.
fn render_edits(
    cache: &RenderedCache,
    edits: Option<&dyn EditStore>,
    path: &Path,
    edge: u32,
    d: Decoded,
) -> Decoded {
    let Some(edits) = edits else { return d };
    let hash = edits.record_hash(path);
    let Ok(record) = edits.load_record(path) else {
        return d;
    };
    let source_id = || fotella_edit::source_fingerprint(path).unwrap_or(0);
    match &record {
        fotella_edit::StackRecord::V1(stack) => {
            if stack.is_empty() {
                return d;
            }
            let (width, height, rgba) =
                fotella_edit::apply(stack, d.width, d.height, &d.rgba, source_id());
            Decoded {
                width,
                height,
                rgba,
                source: d.source,
            }
        }
        fotella_edit::StackRecord::V2(stack) if stack.is_empty() => d,
        fotella_edit::StackRecord::V3(stack) if stack.is_empty() => d,
        _ => {
            let key = hash.and_then(|hash| {
                let meta = std::fs::metadata(path).ok()?;
                Some(RenderKey {
                    path: path.to_owned(),
                    modified: meta.modified().ok()?,
                    len: meta.len(),
                    edge,
                    version: record.render_version().as_u32(),
                    hash,
                })
            });
            if let Some(hit) = key.as_ref().and_then(|key| cache.get(key)) {
                return hit;
            }
            let Ok(fotella_edit::Rendered::Float(image)) =
                fotella_edit::render(&record, d.width, d.height, &d.rgba, source_id())
            else {
                return d;
            };
            let rendered = Decoded {
                width: image.width(),
                height: image.height(),
                rgba: image.to_srgb8(),
                source: d.source,
            };
            if let Some(key) = key {
                cache.insert(key, &rendered);
            }
            rendered
        }
    }
}

fn work(
    shared: &Shared,
    paths: &RwLock<Vec<PathBuf>>,
    loader: &dyn Loader,
    edits: Option<&dyn EditStore>,
    max_edge: u32,
    tx: &UnboundedSender<Loaded>,
) {
    loop {
        let (index, relevant, epoch) = {
            let mut q = shared.queue.lock().unwrap();
            loop {
                if q.shutdown {
                    q.alive -= 1;
                    return;
                }
                if q.alive > q.target {
                    q.alive -= 1;
                    return;
                }
                if let Some(i) = q.stack.pop() {
                    break (i, q.window.contains(&i), q.epoch);
                }
                q = shared.wake.wait(q).unwrap();
            }
        };
        // Read under the lock and decode outside it, so a move never waits
        // on a decode.
        let path = paths.read().unwrap().get(index).cloned();
        let msg = if let (true, Some(path)) = (relevant, path) {
            let decoded = loader.load(&path, max_edge);
            // A decode can take long enough for the user to scroll past; a
            // render for a photo nobody will see is skipped.
            if shared.queue.lock().unwrap().window.contains(&index) {
                Loaded::Done(
                    index,
                    decoded.map(|d| render_edits(&shared.rendered, edits, &path, max_edge, d)),
                )
            } else {
                Loaded::Skipped(index)
            }
        } else {
            Loaded::Skipped(index)
        };
        // Checked and sent under the queue lock, so a `replace_paths` either
        // sees this answer before it drains the channel or makes it stale.
        let mut q = shared.queue.lock().unwrap();
        if q.epoch != epoch {
            continue;
        }
        if tx.unbounded_send(msg).is_err() {
            q.alive -= 1;
            return;
        }
    }
}

#[cfg(test)]
#[path = "../../fotella-edit/tests/support/non_flat.rs"]
mod non_flat;

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::channel::mpsc;
    use iced::futures::StreamExt;
    use std::collections::BTreeSet;

    struct Fake;
    impl Loader for Fake {
        fn load(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
            if path.to_str() == Some("bad") {
                return Err("corrupt".into());
            }
            Ok(Decoded {
                width: max_edge,
                height: 1,
                rgba: vec![0; max_edge as usize * 4],
                source: None,
            })
        }
    }

    fn paths(n: usize) -> Arc<[PathBuf]> {
        (0..n)
            .map(|i| {
                PathBuf::from(if i == 3 {
                    "bad".into()
                } else {
                    format!("p{i}")
                })
            })
            .collect()
    }

    fn collect(rx: &mut mpsc::UnboundedReceiver<Loaded>, n: usize) -> Vec<Loaded> {
        iced::futures::executor::block_on(async { rx.take(n).collect::<Vec<_>>().await })
    }

    #[test]
    fn loader_survives_a_failed_worker_spawn() {
        // The system lets the first thread start and refuses the rest.
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let names = Arc::new(Mutex::new(Vec::<String>::new()));
        let spawner: Spawner = {
            let (started, names) = (started.clone(), names.clone());
            Arc::new(move |name, job| {
                if started.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 1 {
                    return Err(std::io::Error::other("no more threads"));
                }
                names.lock().unwrap().push(name.clone());
                std::thread::Builder::new()
                    .name(name)
                    .spawn(job)
                    .map(|_| ())
            })
        };
        let (tx, mut rx) = mpsc::unbounded();
        let p = Pipeline::with_spawner(paths(6), Arc::new(Fake), None, 8, 4, None, tx, spawner);
        // It did not panic, it asked for four, and it runs one.
        assert_eq!(p.workers(), (4, 1));
        assert_eq!(*names.lock().unwrap(), ["fotella-load-0"]);
        // The one thread still answers every request.
        let items: Vec<usize> = (0..6).collect();
        p.request(&items, 0..6);
        assert_eq!(collect(&mut rx, 6).len(), 6);
        // Asking again does not panic or loop.
        p.set_workers(4);
        assert_eq!(p.workers(), (4, 1));
    }

    #[test]
    fn every_request_gets_exactly_one_answer_and_errors_are_reported() {
        let (tx, mut rx) = mpsc::unbounded();
        let p = Pipeline::new(paths(20), Arc::new(Fake), None, 8, 4, None, tx);
        let items: Vec<usize> = (0..20).collect();
        p.request(&items, 0..20);
        let got = collect(&mut rx, 20);
        let mut seen = BTreeSet::new();
        let mut errors = 0;
        for l in got {
            match l {
                Loaded::Done(i, r) => {
                    assert!(seen.insert(i), "item {i} answered twice");
                    match r {
                        Ok(d) => assert_eq!(d.width, 8),
                        Err(_) => {
                            assert_eq!(i, 3);
                            errors += 1;
                        }
                    }
                }
                Loaded::Skipped(i) => panic!("item {i} skipped inside the window"),
            }
        }
        assert_eq!(seen.len(), 20);
        assert_eq!(errors, 1);
    }

    #[test]
    fn items_outside_the_window_are_skipped_not_decoded() {
        let (tx, mut rx) = mpsc::unbounded();
        // Queue before any worker exists so the window change is seen first.
        let p = Pipeline::new(paths(10), Arc::new(Fake), None, 8, 1, None, tx);
        {
            let mut q = p.shared.queue.lock().unwrap();
            q.stack.extend([0, 1, 2, 7, 8]);
            q.window = 7..10;
        }
        p.shared.wake.notify_all();
        let mut done = BTreeSet::new();
        let mut skipped = BTreeSet::new();
        for l in collect(&mut rx, 5) {
            match l {
                Loaded::Done(i, _) => done.insert(i),
                Loaded::Skipped(i) => skipped.insert(i),
            };
        }
        assert_eq!(done, BTreeSet::from([7, 8]));
        assert_eq!(skipped, BTreeSet::from([0, 1, 2]));
    }

    #[test]
    fn newest_request_is_served_first() {
        let (tx, mut rx) = mpsc::unbounded();
        let p = Pipeline::new(paths(10), Arc::new(Fake), None, 8, 1, None, tx);
        {
            let mut q = p.shared.queue.lock().unwrap();
            q.window = 0..10;
            // An older request for 0..3, then a newer one for 5, 6.
            q.stack.extend([2, 1, 0]);
            q.stack.extend([6, 5]);
        }
        p.shared.wake.notify_all();
        let order: Vec<usize> = collect(&mut rx, 5)
            .into_iter()
            .map(|l| match l {
                Loaded::Done(i, _) | Loaded::Skipped(i) => i,
            })
            .collect();
        assert_eq!(order, vec![5, 6, 0, 1, 2]);
    }

    /// Polls `f` for up to two seconds: a thread retires on its own schedule.
    fn eventually(mut f: impl FnMut() -> bool) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < until {
            if f() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        f()
    }

    #[test]
    fn the_pool_resizes_while_running_and_keeps_every_request() {
        let (tx, mut rx) = mpsc::unbounded();
        let p = Pipeline::new(paths(40), Arc::new(Fake), None, 8, 4, None, tx);
        assert_eq!(p.workers(), (4, 4));
        p.set_workers(1);
        assert_eq!(p.workers().0, 1);
        assert!(
            eventually(|| p.workers() == (1, 1)),
            "surplus threads retire: {:?}",
            p.workers()
        );
        // Requests made after the shrink are all still answered.
        p.request(&(0..20).collect::<Vec<_>>(), 0..40);
        assert_eq!(collect(&mut rx, 20).len(), 20);
        p.set_workers(6);
        assert_eq!(p.workers(), (6, 6));
        p.request(&(20..40).collect::<Vec<_>>(), 0..40);
        assert_eq!(collect(&mut rx, 20).len(), 20);
        // Zero is clamped to one thread, never none.
        p.set_workers(0);
        assert!(eventually(|| p.workers() == (1, 1)), "{:?}", p.workers());
    }

    use crate::edit::MetadataChoice;
    use fotella_edit::{EditStack, Op};

    /// A loader whose pixels are a gradient, so an edit visibly changes them.
    struct Gradient;
    impl Loader for Gradient {
        fn load(&self, _: &Path, _: u32) -> Result<Decoded, String> {
            let rgba = (0..4 * 4)
                .flat_map(|i| [(i * 16) as u8, 200, 30, 255])
                .collect();
            Ok(Decoded {
                width: 4,
                height: 4,
                rgba,
                source: None,
            })
        }
    }

    /// Holds one stack for every photo.
    struct Stored(EditStack);
    impl EditStore for Stored {
        fn load(&self, _: &Path) -> Result<EditStack, String> {
            Ok(self.0.clone())
        }
        fn save(&self, _: &Path, _: &EditStack) -> Result<(), String> {
            Ok(())
        }
        fn export(&self, _: &Path, _: &EditStack, _: MetadataChoice) -> Result<PathBuf, String> {
            Err("no export in this test".into())
        }
    }

    #[test]
    fn grid_thumbnail_renders_the_edit_stack() {
        let mut stack = EditStack::new();
        stack.set(Op::Saturation(0.0)).unwrap();
        let raw = Gradient.load(Path::new("p0"), 8).unwrap();
        let want = fotella_edit::apply(
            &stack,
            raw.width,
            raw.height,
            &raw.rgba,
            fotella_edit::source_fingerprint(Path::new("p0")).unwrap_or(0),
        );
        assert_ne!(want.2, raw.rgba, "the edit must change the pixels");

        let (tx, mut rx) = mpsc::unbounded();
        let store: Arc<dyn EditStore> = Arc::new(Stored(stack));
        let p = Pipeline::new(paths(1), Arc::new(Gradient), Some(store), 8, 1, None, tx);
        p.request(&[0], 0..1);
        match collect(&mut rx, 1).remove(0) {
            Loaded::Done(0, Ok(d)) => {
                assert_eq!((d.width, d.height), (want.0, want.1));
                assert_eq!(d.rgba, want.2, "the thumbnail is the export's render");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    struct Versioned {
        record: Mutex<fotella_edit::StackRecord>,
        hash: std::sync::atomic::AtomicU64,
    }
    impl EditStore for Versioned {
        fn load(&self, _: &Path) -> Result<EditStack, String> {
            Err("V1 unavailable".into())
        }
        fn load_record(&self, _: &Path) -> Result<fotella_edit::StackRecord, String> {
            Ok(self.record.lock().unwrap().clone())
        }
        fn record_hash(&self, _: &Path) -> Option<u64> {
            Some(self.hash.load(std::sync::atomic::Ordering::SeqCst))
        }
        fn save(&self, _: &Path, _: &EditStack) -> Result<(), String> {
            Ok(())
        }
        fn export(&self, _: &Path, _: &EditStack, _: MetadataChoice) -> Result<PathBuf, String> {
            Err("unused".into())
        }
    }

    fn float_record(version: u32, saturation: f32) -> fotella_edit::StackRecord {
        let ops = [Op::Saturation(saturation)];
        if version == 2 {
            fotella_edit::StackRecord::V2(fotella_edit::FloatStack::from_ops(ops).unwrap())
        } else {
            fotella_edit::StackRecord::V3(fotella_edit::FinalCropStack::from_ops(ops).unwrap())
        }
    }

    fn cache(governor: Option<MemoryGovernor>) -> RenderedCache {
        RenderedCache {
            governor,
            entries: Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn float_versions_render_pixels_and_empty_raw_record_preserves_decode() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let mut raw = Gradient.load(&path, 8).unwrap();
        raw.source = Some(Arc::new(SourceDecode {
            run: 3,
            detail: "source".into(),
        }));
        for version in [2, 3] {
            let record = float_record(version, 0.0);
            let store = Versioned {
                record: Mutex::new(record.clone()),
                hash: 1.into(),
            };
            let fotella_edit::Rendered::Float(reference) = fotella_edit::render(
                &record,
                raw.width,
                raw.height,
                &raw.rgba,
                fotella_edit::source_fingerprint(&path).unwrap_or(0),
            )
            .unwrap() else {
                panic!("float expected")
            };
            let expected = reference.to_srgb8();
            non_flat::assert_non_flat(&expected, reference.width(), reference.height(), 0.04);
            non_flat::assert_shift_fails(
                &expected,
                reference.width(),
                reference.height(),
                |a, b| a == b,
            );
            let actual = render_edits(&cache(None), Some(&store), &path, 8, raw.clone());
            assert_eq!(actual.rgba, expected);
            assert_eq!(actual.source, raw.source);
            assert_ne!(actual.rgba, raw.rgba);
        }
        let store = Versioned {
            record: Mutex::new(fotella_edit::StackRecord::V3(
                fotella_edit::FinalCropStack::default(),
            )),
            hash: 1.into(),
        };
        let actual = render_edits(
            &cache(Some(MemoryGovernor::new(1024).unwrap())),
            Some(&store),
            &path,
            8,
            raw.clone(),
        );
        assert_eq!(actual.rgba, raw.rgba);
        assert_eq!(actual.source, raw.source);
    }

    #[test]
    fn cache_hash_version_edge_and_forget_control_reuse() {
        use std::sync::atomic::Ordering;
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let store = Versioned {
            record: Mutex::new(float_record(2, 0.0)),
            hash: 1.into(),
        };
        let governed = cache(Some(MemoryGovernor::new(4096).unwrap()));
        let raw = Gradient.load(&path, 8).unwrap();
        let first = render_edits(&governed, Some(&store), &path, 8, raw.clone());
        let mut other = raw.clone();
        other.rgba.fill(0);
        assert_eq!(
            render_edits(&governed, Some(&store), &path, 8, other.clone()).rgba,
            first.rgba
        );
        store.hash.store(2, Ordering::SeqCst);
        assert_ne!(
            render_edits(&governed, Some(&store), &path, 8, other.clone()).rgba,
            first.rgba
        );
        assert_eq!(governed.entries.lock().unwrap().len(), 2);
        *store.record.lock().unwrap() = float_record(3, 0.0);
        render_edits(&governed, Some(&store), &path, 8, raw.clone());
        render_edits(&governed, Some(&store), &path, 9, raw.clone());
        assert_eq!(governed.entries.lock().unwrap().len(), 4);
        governed.forget(&path);
        assert!(governed.entries.lock().unwrap().is_empty());
        let ungoverned = cache(None);
        render_edits(&ungoverned, Some(&store), &path, 8, raw);
        assert!(ungoverned.entries.lock().unwrap().is_empty());
    }

    #[test]
    fn cache_evicts_lru_obeys_ceiling_and_relieves_pressure() {
        let governor = MemoryGovernor::new(1024).unwrap();
        let cache = Arc::new(cache(Some(governor.clone())));
        let relief: Arc<dyn PressureRelief> = cache.clone();
        governor.register_relief(&relief);
        let decoded = Gradient.load(Path::new("p"), 8).unwrap();
        let key = |n| RenderKey {
            path: format!("p{n}").into(),
            modified: SystemTime::UNIX_EPOCH,
            len: 1,
            edge: 8,
            version: 2,
            hash: 1,
        };
        cache.insert(key(1), &decoded);
        cache.insert(key(2), &decoded);
        assert!(cache.get(&key(1)).is_some());
        cache.insert(key(3), &decoded);
        assert!(cache.get(&key(2)).is_none());
        assert!(cache.get(&key(1)).is_some());
        let mut changed = key(1);
        changed.len += 1;
        assert!(cache.get(&changed).is_none());
        changed = key(1);
        changed.modified += std::time::Duration::from_secs(1);
        assert!(cache.get(&changed).is_none());
        assert!(cache.get(&key(4)).is_none());
        assert_eq!(governor.relieve_pressure(), 128);
        assert!(cache.entries.lock().unwrap().is_empty());
        assert_eq!(governor.snapshot().active_bytes, 0);
        let held = governor.try_acquire_thumbnail(128).unwrap();
        cache.insert(key(1), &decoded);
        assert!(cache.entries.lock().unwrap().is_empty());
        drop(held);
        governor.set_budget_bytes(512).unwrap();
        cache.insert(key(1), &decoded);
        cache.insert(key(2), &decoded);
        assert!(cache.get(&key(1)).is_none());
    }

    /// Blocks inside `load` until the test lets it go.
    struct Gated {
        decoded: Mutex<std::sync::mpsc::Sender<()>>,
        go: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl Loader for Gated {
        fn load(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
            self.decoded.lock().unwrap().send(()).unwrap();
            self.go.lock().unwrap().recv().unwrap();
            Gradient.load(path, max_edge)
        }
    }

    #[test]
    fn an_item_that_leaves_the_window_during_decode_is_skipped_not_rendered() {
        let (dtx, drx) = std::sync::mpsc::channel();
        let (gtx, grx) = std::sync::mpsc::channel();
        let gated = Gated {
            decoded: Mutex::new(dtx),
            go: Mutex::new(grx),
        };
        let mut stack = EditStack::new();
        stack.set(Op::Saturation(0.0)).unwrap();
        let (tx, mut rx) = mpsc::unbounded();
        let store: Arc<dyn EditStore> = Arc::new(Stored(stack));
        let p = Pipeline::new(paths(10), Arc::new(gated), Some(store), 8, 1, None, tx);
        p.request(&[0], 0..1);
        drx.recv().unwrap();
        // The user scrolls away while the decode is running.
        p.shared.queue.lock().unwrap().window = 5..6;
        gtx.send(()).unwrap();
        assert!(matches!(collect(&mut rx, 1).remove(0), Loaded::Skipped(0)));
    }

    #[test]
    fn an_answer_from_before_replace_paths_is_dropped_not_applied_to_the_new_index() {
        let (dtx, drx) = std::sync::mpsc::channel();
        let (gtx, grx) = std::sync::mpsc::channel();
        let gated = Gated {
            decoded: Mutex::new(dtx),
            go: Mutex::new(grx),
        };
        let (tx, mut rx) = mpsc::unbounded();
        let p = Pipeline::new(paths(10), Arc::new(gated), None, 8, 1, None, tx);
        p.request(&[0], 0..1);
        drx.recv().unwrap();
        // A new projection lands while index 0 decodes and reuses index 0 for
        // another photo, which is requested at once.
        p.replace_paths(vec![PathBuf::from("other")]);
        p.request(&[0], 0..1);
        gtx.send(()).unwrap();
        gtx.send(()).unwrap();
        drx.recv().unwrap();
        // One answer arrives: the new request's. The stale decode is gone.
        let got = collect(&mut rx, 1);
        assert!(matches!(got[0], Loaded::Done(0, Ok(_))));
        assert!(rx.try_recv().is_err(), "no second answer for index 0");
    }
}
