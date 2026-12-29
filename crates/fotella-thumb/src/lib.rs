//! `fotella-thumb`: off-UI-thread thumbnail generation with a packed cache.
//!
//! Iteration 2 deliverable from the ratified design (sections 2, 10, 13):
//!
//! * [`gen`]: generate a thumbnail by decoding (via `fotella-image`), scaling
//!   to fit a square box with Lanczos3, and encoding to PNG. Also defines the
//!   [`ThumbKey`], hashed over path, modification time, box edge and
//!   [`THUMB_CACHE_VERSION`].
//! * [`cache`]: a packed on-disk cache. One pack file holds every thumbnail's
//!   bytes; one index file maps a [`ThumbKey`] to its byte range. Because the
//!   key folds in mtime, a rescan of unchanged files hits every time and
//!   regenerates nothing. This is fotella's rebuildable replacement for
//!   the legacy app's legacy thumbnail block store, which the design cut from the
//!   reader side.
//! * [`pool`]: a `std::thread` worker pool that runs generation off the UI
//!   thread. The UI submits jobs and drains results without ever blocking on a
//!   decode, so a slow image cannot stall the 60 Hz grid.
//!
//! Typical pipeline on the owner thread:
//!
//! ```no_run
//! use fotella_thumb::{ThumbCache, ThumbPool, ThumbKey};
//! # fn run() -> fotella_thumb::Result<()> {
//! let mut cache = ThumbCache::open_unbounded_diagnostic("/tmp/fotella-thumbs")?;
//! let pool = ThumbPool::with_default_threads();
//! let photos: Vec<(std::path::PathBuf, Option<std::time::SystemTime>)> = vec![];
//! let box_edge = 256;
//!
//! // Ask the cache first; only submit misses to the pool.
//! let mut outstanding = 0;
//! for (path, mtime) in &photos {
//!     let key = ThumbKey::new(path, *mtime, box_edge);
//!     if !cache.contains(&key) {
//!         pool.submit_path(path.clone(), *mtime, box_edge).ok();
//!         outstanding += 1;
//!     }
//! }
//! // Insert completed results on the owner thread (single writer to the pack).
//! for result in pool.drain(outstanding) {
//!     if let Ok(thumb) = result.outcome {
//!         cache.insert(result.key, &thumb)?;
//!     }
//! }
//! cache.flush()?;
//! # Ok(()) }
//! ```
//!
//! Core crate: no UI dependency (design section 2).

pub mod cache;
pub mod error;
pub mod gen;
pub mod pool;

pub use cache::{CacheUsage, ThumbCache};
pub use error::{Result, ThumbError};
pub use gen::{
    generate, generate_for_cache, thumbnail_from_rgba, Generated, ThumbKey, Thumbnail,
    THUMB_CACHE_VERSION,
};
pub use pool::{key_for, ThumbJob, ThumbPool, ThumbResult};
