//! An off-UI-thread thumbnail generation pool.
//!
//! The ratified design requires thumbnails to be generated off the UI thread so
//! decoding a slow or large image never stalls the 60 Hz grid. This pool owns a
//! fixed set of worker threads. The UI (or any caller) submits a [`ThumbJob`]
//! and later drains completed [`ThumbResult`] values from a channel without ever
//! blocking on a decode.
//!
//! Only generation runs on the workers. Cache reads and writes stay on the
//! owner thread so the pack file keeps a single writer and needs no locking:
//! the typical loop is "ask the cache; on a miss, submit a job; when the result
//! arrives, insert it". Generation is the expensive part and that is what is
//! parallelised.
//!
//! Built on `std::thread` and `std::sync::mpsc` only: no async runtime and no
//! new dependency, matching the crate's lean dependency set.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use grainfold_core::{resolve_backend, BackendSelection, ComputeBackend, PerformanceSettings};

use crate::error::Result;
use crate::gen::{generate, ThumbKey, Thumbnail};

/// A request to generate one thumbnail.
#[derive(Debug, Clone)]
pub struct ThumbJob {
    /// Cache key the result should be stored under. Carried through so the
    /// owner can insert without recomputing it.
    pub key: ThumbKey,
    /// Source image path.
    pub path: PathBuf,
    /// Square box edge in pixels the thumbnail must fit inside.
    pub box_edge: u32,
}

/// The outcome of one job.
pub struct ThumbResult {
    /// The key from the originating job.
    pub key: ThumbKey,
    /// The source path from the originating job.
    pub path: PathBuf,
    /// The generated thumbnail, or the error that generation produced. A bad
    /// image is reported here per item; it never takes down a worker or the
    /// pool, satisfying the "a malformed image cannot crash the app" rule.
    pub outcome: Result<Thumbnail>,
    /// Wall-clock time the worker spent decoding and scaling this image.
    pub elapsed: Duration,
}

/// A fixed-size pool of worker threads generating thumbnails off the UI thread.
pub struct ThumbPool {
    job_tx: Option<Sender<ThumbJob>>,
    result_rx: Option<Receiver<ThumbResult>>,
    workers: Vec<JoinHandle<()>>,
    backend_selection: BackendSelection,
}

impl ThumbPool {
    /// Spawn a pool with `n` worker threads. `n` is clamped to at least 1.
    pub fn new(n: usize) -> Self {
        Self::new_with_selection(n, resolve_backend(ComputeBackend::Cpu))
    }

    /// Spawn a pool using the configured thread count and resolved backend.
    pub fn from_settings(settings: &PerformanceSettings) -> Self {
        Self::new_with_selection(settings.worker_threads, settings.backend_selection())
    }

    fn new_with_selection(n: usize, backend_selection: BackendSelection) -> Self {
        let n = n.max(1);
        // The job channel is shared across workers behind a mutex; each worker
        // locks only long enough to pull one job, so contention is tiny
        // relative to the decode that follows.
        let (job_tx, job_rx) = mpsc::channel::<ThumbJob>();
        // Keep completed PNGs bounded as well as active decodes. An unbounded
        // result channel can retain a full scan if cache insertion is slower
        // than generation, defeating the configured resident-cache budget.
        let (result_tx, result_rx) = mpsc::sync_channel::<ThumbResult>(n.saturating_mul(2).max(1));
        let job_rx = Arc::new(Mutex::new(job_rx));

        let mut workers = Vec::with_capacity(n);
        for _ in 0..n {
            let job_rx = Arc::clone(&job_rx);
            let result_tx = result_tx.clone();
            workers.push(std::thread::spawn(move || {
                loop {
                    // Pull one job. Dropping the lock before generating lets the
                    // other workers proceed in parallel.
                    let job = {
                        let guard = match job_rx.lock() {
                            Ok(g) => g,
                            Err(_) => return, // poisoned: shut this worker down
                        };
                        match guard.recv() {
                            Ok(j) => j,
                            Err(_) => return, // all senders dropped: time to exit
                        }
                    };

                    let started = Instant::now();
                    let outcome = generate(&job.path, job.box_edge);
                    let elapsed = started.elapsed();
                    // If the owner has hung up the result channel, stop.
                    if result_tx
                        .send(ThumbResult {
                            key: job.key,
                            path: job.path,
                            outcome,
                            elapsed,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }));
        }

        ThumbPool {
            job_tx: Some(job_tx),
            result_rx: Some(result_rx),
            workers,
            backend_selection,
        }
    }

    /// Spawn a pool sized to the machine's available parallelism, which on this
    /// Apple M4 is the full core count. Falls back to 4 if the query fails.
    pub fn with_default_threads() -> Self {
        let n = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        Self::new(n)
    }

    /// Number of worker threads in the pool.
    pub fn worker_count(&self) -> usize {
        self.workers.len()
    }

    /// Requested backend, active backend, and any fallback reason.
    pub fn backend_selection(&self) -> BackendSelection {
        self.backend_selection
    }

    /// Submit a job. Returns an error only if every worker has already exited.
    pub fn submit(&self, job: ThumbJob) -> std::result::Result<(), ThumbJob> {
        match &self.job_tx {
            Some(tx) => tx.send(job).map_err(|e| e.0),
            None => Err(job),
        }
    }

    /// Submit a job built from a path, mtime and box edge, computing the key.
    pub fn submit_path(
        &self,
        path: impl Into<PathBuf>,
        modified: Option<std::time::SystemTime>,
        box_edge: u32,
    ) -> std::result::Result<(), ThumbJob> {
        let path = path.into();
        let key = ThumbKey::new(&path, modified, box_edge);
        self.submit(ThumbJob {
            key,
            path,
            box_edge,
        })
    }

    /// Try to receive one completed result without blocking.
    pub fn try_recv(&self) -> Option<ThumbResult> {
        self.result_rx.as_ref()?.try_recv().ok()
    }

    /// Block until the next result arrives, or return `None` if all workers have
    /// finished and no more results will come.
    pub fn recv(&self) -> Option<ThumbResult> {
        self.result_rx.as_ref()?.recv().ok()
    }

    /// Signal that no more jobs will be submitted. After this, [`recv`] drains
    /// the remaining results and then returns `None` once the workers exit.
    ///
    /// [`recv`]: ThumbPool::recv
    pub fn finish(&mut self) {
        self.job_tx = None;
    }

    /// Drain exactly `expected` results, blocking as needed. Convenience for a
    /// batch where the caller knows how many jobs it submitted. Returns them in
    /// completion order, not submission order.
    pub fn drain(&self, expected: usize) -> Vec<ThumbResult> {
        let mut out = Vec::with_capacity(expected);
        let Some(receiver) = self.result_rx.as_ref() else {
            return out;
        };
        for _ in 0..expected {
            match receiver.recv() {
                Ok(r) => out.push(r),
                Err(_) => break,
            }
        }
        out
    }
}

impl Drop for ThumbPool {
    fn drop(&mut self) {
        // Drop the job sender so workers see the channel close and exit, then
        // drop the result receiver to release a worker blocked on a full bounded
        // channel. Join afterward so no thread outlives the pool.
        self.job_tx = None;
        self.result_rx = None;
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

/// Submit the keys for a path with a known cache miss. Helper kept here so the
/// owner-thread loop reads cleanly. Returns the key it submitted under.
pub fn key_for(path: &Path, modified: Option<std::time::SystemTime>, box_edge: u32) -> ThumbKey {
    ThumbKey::new(path, modified, box_edge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, RgbaImage};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn tmp_dir() -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "grainfold-thumb-pool-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_png(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([120, 60, 200, 255]),
        ));
        let path = dir.join(name);
        let mut buf = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, buf).unwrap();
        path
    }

    #[test]
    fn pool_generates_all_submitted_thumbnails() {
        let dir = tmp_dir();
        let mut paths = Vec::new();
        for i in 0..8 {
            paths.push(write_png(&dir, &format!("p{i}.png"), 300, 200));
        }
        let pool = ThumbPool::new(4);
        assert_eq!(pool.worker_count(), 4);
        for p in &paths {
            pool.submit_path(p.clone(), None, 128).unwrap();
        }
        let results = pool.drain(paths.len());
        assert_eq!(results.len(), 8);
        for r in &results {
            let thumb = r.outcome.as_ref().unwrap();
            // 300x200 into a 128 box -> 128x85 (fits inside, aspect preserved).
            assert!(thumb.width <= 128 && thumb.height <= 128);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bad_image_is_reported_per_item_not_fatal() {
        let dir = tmp_dir();
        let good = write_png(&dir, "good.png", 100, 100);
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"this is not a png").unwrap();

        let pool = ThumbPool::new(2);
        pool.submit_path(good, None, 64).unwrap();
        pool.submit_path(bad, None, 64).unwrap();
        let results = pool.drain(2);
        assert_eq!(results.len(), 2);
        let oks = results.iter().filter(|r| r.outcome.is_ok()).count();
        let errs = results.iter().filter(|r| r.outcome.is_err()).count();
        assert_eq!((oks, errs), (1, 1), "one good, one bad, pool survived");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn settings_thread_count_and_gpu_fallback_are_honoured() {
        let settings = PerformanceSettings {
            backend: ComputeBackend::Gpu,
            memory_budget_mb: 64,
            worker_threads: 3,
        };
        let pool = ThumbPool::from_settings(&settings);
        assert_eq!(pool.worker_count(), 3);
        assert_eq!(pool.backend_selection(), settings.backend_selection());
        assert_eq!(pool.backend_selection().active, ComputeBackend::Cpu);
        assert!(pool.backend_selection().fallback_reason.is_some());
    }
}
