//! A packed, on-disk thumbnail cache keyed on path and modification time.
//!
//! The ratified design (section 10) cuts reading Picasa's legacy thumbnail
//! block store but keeps the idea that thumbnails are a rebuildable cache. This
//! is grainfold's own version of that store: one *pack* file holding every
//! thumbnail's PNG bytes concatenated, and one *index* file mapping a
//! [`ThumbKey`] to the byte range inside the pack plus the thumbnail
//! dimensions.
//!
//! Why packed rather than one file per thumbnail: a library of several hundred
//! thousand photos would otherwise create several hundred thousand tiny files,
//! which is slow to enumerate, wastes a filesystem block each, and hammers the
//! directory. One append-only pack plus a compact index is how Picasa did it
//! and is the right shape here too.
//!
//! The key folds in the source file's mtime (see [`ThumbKey`]), so a rescan of
//! unchanged files produces the same keys and every lookup is a hit: nothing is
//! regenerated. Editing a photo changes its mtime, which changes its key, which
//! misses and regenerates, leaving the stale entry as dead space to be reclaimed
//! by a future compaction (not implemented this iteration; recorded as a gap).
//!
//! File formats, both little-endian:
//!
//! * Pack (`thumbs.pack`): a 16-byte header `GRAINFOLD-TP\0` + u32 version,
//!   then raw PNG payloads back to back. Offsets in the index point past the
//!   header.
//! * Index (`thumbs.idx`): a 16-byte header `GRAINFOLD-TI\0` + u32 version +
//!   u32 entry count, then that many fixed 36-byte records:
//!   16-byte key, u64 offset, u32 len, u32 width, u32 height.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::error::{Result, ThumbError};
use crate::gen::{Thumbnail, ThumbKey};

const PACK_MAGIC: &[u8; 13] = b"GRAINFOLD-TP\0";
const IDX_MAGIC: &[u8; 13] = b"GRAINFOLD-TI\0";
const FORMAT_VERSION: u32 = 1;
const IDX_RECORD_LEN: usize = 16 + 8 + 4 + 4 + 4; // key + offset + len + w + h

/// Where a thumbnail lives inside the pack.
#[derive(Debug, Clone, Copy)]
struct Entry {
    offset: u64,
    len: u32,
    width: u32,
    height: u32,
}

/// A packed thumbnail cache backed by two files in a directory.
///
/// The in-memory index is the authority while open; it is flushed to the index
/// file on [`ThumbCache::flush`] and on drop. The pack file is appended as
/// thumbnails are inserted and is never rewritten in place, so a crash can at
/// worst lose the thumbnails inserted since the last flush, which are
/// rebuildable by definition.
pub struct ThumbCache {
    dir: PathBuf,
    pack_path: PathBuf,
    idx_path: PathBuf,
    index: HashMap<ThumbKey, Entry>,
    pack: File,
    /// Current end of the pack, where the next insert writes.
    pack_len: u64,
    /// Whether the in-memory index has unflushed changes.
    dirty: bool,
    /// Counters for reporting cache behaviour. Not persisted.
    hits: u64,
    misses: u64,
}

impl ThumbCache {
    /// Open (or create) a cache rooted at `dir`. A corrupt index or pack is not
    /// fatal: it is reported so the caller can discard and rebuild, matching the
    /// "thumbnails are a rebuildable cache" rule. This function instead treats a
    /// bad header as an error and leaves the files for inspection.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| ThumbError::io(&dir, e))?;
        let pack_path = dir.join("thumbs.pack");
        let idx_path = dir.join("thumbs.idx");

        // Open or initialise the pack.
        let mut pack = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&pack_path)
            .map_err(|e| ThumbError::io(&pack_path, e))?;
        let pack_meta_len = pack
            .metadata()
            .map_err(|e| ThumbError::io(&pack_path, e))?
            .len();
        let pack_len = if pack_meta_len == 0 {
            // Fresh pack: write header.
            pack.write_all(PACK_MAGIC)
                .and_then(|_| pack.write_all(&FORMAT_VERSION.to_le_bytes()))
                .map_err(|e| ThumbError::io(&pack_path, e))?;
            (PACK_MAGIC.len() + 4) as u64
        } else {
            // Validate header.
            let mut hdr = [0u8; 13];
            pack.seek(SeekFrom::Start(0))
                .and_then(|_| pack.read_exact(&mut hdr))
                .map_err(|e| ThumbError::io(&pack_path, e))?;
            if &hdr != PACK_MAGIC {
                return Err(ThumbError::CorruptCache("pack magic mismatch".into()));
            }
            pack_meta_len
        };
        pack.seek(SeekFrom::Start(pack_len))
            .map_err(|e| ThumbError::io(&pack_path, e))?;

        // Load the index if present.
        let index = if idx_path.exists() {
            Self::load_index(&idx_path)?
        } else {
            HashMap::new()
        };

        Ok(ThumbCache {
            dir,
            pack_path,
            idx_path,
            index,
            pack,
            pack_len,
            dirty: false,
            hits: 0,
            misses: 0,
        })
    }

    fn load_index(idx_path: &Path) -> Result<HashMap<ThumbKey, Entry>> {
        let mut f = File::open(idx_path).map_err(|e| ThumbError::io(idx_path, e))?;
        let mut hdr = [0u8; 13];
        f.read_exact(&mut hdr).map_err(|e| ThumbError::io(idx_path, e))?;
        if &hdr != IDX_MAGIC {
            return Err(ThumbError::CorruptCache("index magic mismatch".into()));
        }
        let mut u32buf = [0u8; 4];
        f.read_exact(&mut u32buf).map_err(|e| ThumbError::io(idx_path, e))?;
        let version = u32::from_le_bytes(u32buf);
        if version != FORMAT_VERSION {
            return Err(ThumbError::CorruptCache(format!(
                "index version {version} unsupported"
            )));
        }
        f.read_exact(&mut u32buf).map_err(|e| ThumbError::io(idx_path, e))?;
        let count = u32::from_le_bytes(u32buf) as usize;

        let mut map = HashMap::with_capacity(count);
        let mut rec = [0u8; IDX_RECORD_LEN];
        for _ in 0..count {
            f.read_exact(&mut rec).map_err(|e| ThumbError::io(idx_path, e))?;
            let key = ThumbKey::from_bytes(rec[0..16].try_into().unwrap());
            let offset = u64::from_le_bytes(rec[16..24].try_into().unwrap());
            let len = u32::from_le_bytes(rec[24..28].try_into().unwrap());
            let width = u32::from_le_bytes(rec[28..32].try_into().unwrap());
            let height = u32::from_le_bytes(rec[32..36].try_into().unwrap());
            map.insert(key, Entry { offset, len, width, height });
        }
        Ok(map)
    }

    /// Number of thumbnails currently in the cache.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether the cache holds no thumbnails.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Hits and misses observed on this handle since it was opened.
    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }

    /// True if a thumbnail for this key is already cached. Does not count as a
    /// hit or miss; use [`ThumbCache::get`] for that.
    pub fn contains(&self, key: &ThumbKey) -> bool {
        self.index.contains_key(key)
    }

    /// Fetch a cached thumbnail, reading its bytes from the pack. Returns
    /// `Ok(None)` on a miss. Updates hit/miss counters.
    pub fn get(&mut self, key: &ThumbKey) -> Result<Option<Thumbnail>> {
        let entry = match self.index.get(key).copied() {
            Some(e) => {
                self.hits += 1;
                e
            }
            None => {
                self.misses += 1;
                return Ok(None);
            }
        };
        let mut buf = vec![0u8; entry.len as usize];
        self.pack
            .seek(SeekFrom::Start(entry.offset))
            .and_then(|_| self.pack.read_exact(&mut buf))
            .map_err(|e| ThumbError::io(&self.pack_path, e))?;
        Ok(Some(Thumbnail {
            width: entry.width,
            height: entry.height,
            png: buf,
        }))
    }

    /// Insert a thumbnail under `key`, appending its bytes to the pack. If the
    /// key already exists the new bytes are still appended and the index is
    /// repointed; the old bytes become dead space (compaction is a future gap).
    pub fn insert(&mut self, key: ThumbKey, thumb: &Thumbnail) -> Result<()> {
        let offset = self.pack_len;
        self.pack
            .seek(SeekFrom::Start(offset))
            .and_then(|_| self.pack.write_all(&thumb.png))
            .map_err(|e| ThumbError::io(&self.pack_path, e))?;
        self.pack_len += thumb.png.len() as u64;
        self.index.insert(
            key,
            Entry {
                offset,
                len: thumb.png.len() as u32,
                width: thumb.width,
                height: thumb.height,
            },
        );
        self.dirty = true;
        Ok(())
    }

    /// Convenience: return the cached thumbnail for `key`, or run `make` to
    /// produce one, insert it, and return it. This is the hit/miss path the
    /// pipeline uses so a rescan of unchanged files never calls `make`.
    pub fn get_or_insert_with<F>(&mut self, key: ThumbKey, make: F) -> Result<Thumbnail>
    where
        F: FnOnce() -> Result<Thumbnail>,
    {
        if let Some(t) = self.get(&key)? {
            return Ok(t);
        }
        let thumb = make()?;
        self.insert(key, &thumb)?;
        Ok(thumb)
    }

    /// Flush the in-memory index to disk and sync the pack. Rewrites the whole
    /// index file, which is cheap: 36 bytes per entry.
    pub fn flush(&mut self) -> Result<()> {
        self.pack.flush().map_err(|e| ThumbError::io(&self.pack_path, e))?;
        if !self.dirty {
            return Ok(());
        }
        // Write to a temp file then rename, so a crash mid-write cannot leave a
        // half-written index that would be read as corrupt.
        let tmp = self.idx_path.with_extension("idx.tmp");
        let mut f = File::create(&tmp).map_err(|e| ThumbError::io(&tmp, e))?;
        f.write_all(IDX_MAGIC).map_err(|e| ThumbError::io(&tmp, e))?;
        f.write_all(&FORMAT_VERSION.to_le_bytes())
            .map_err(|e| ThumbError::io(&tmp, e))?;
        f.write_all(&(self.index.len() as u32).to_le_bytes())
            .map_err(|e| ThumbError::io(&tmp, e))?;
        for (key, entry) in &self.index {
            let mut rec = [0u8; IDX_RECORD_LEN];
            rec[0..16].copy_from_slice(&key.to_bytes());
            rec[16..24].copy_from_slice(&entry.offset.to_le_bytes());
            rec[24..28].copy_from_slice(&entry.len.to_le_bytes());
            rec[28..32].copy_from_slice(&entry.width.to_le_bytes());
            rec[32..36].copy_from_slice(&entry.height.to_le_bytes());
            f.write_all(&rec).map_err(|e| ThumbError::io(&tmp, e))?;
        }
        f.flush().map_err(|e| ThumbError::io(&tmp, e))?;
        drop(f);
        std::fs::rename(&tmp, &self.idx_path).map_err(|e| ThumbError::io(&self.idx_path, e))?;
        self.dirty = false;
        Ok(())
    }

    /// The directory backing this cache.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for ThumbCache {
    fn drop(&mut self) {
        // Best effort: persist on drop so a caller that forgets to flush does
        // not silently lose work. Errors are swallowed because Drop cannot
        // return them; a caller that cares calls flush() explicitly.
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen::Thumbnail;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn tmp_cache_dir() -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "grainfold-thumb-cache-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn fake_thumb(byte: u8, n: usize) -> Thumbnail {
        Thumbnail { width: 10, height: 8, png: vec![byte; n] }
    }

    #[test]
    fn insert_then_get_round_trips_bytes() {
        let dir = tmp_cache_dir();
        let mut c = ThumbCache::open(&dir).unwrap();
        let k = ThumbKey { hi: 1, lo: 2 };
        let t = fake_thumb(0xAB, 64);
        c.insert(k, &t).unwrap();
        let got = c.get(&k).unwrap().unwrap();
        assert_eq!(got, t);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn miss_on_absent_key() {
        let dir = tmp_cache_dir();
        let mut c = ThumbCache::open(&dir).unwrap();
        assert!(c.get(&ThumbKey { hi: 9, lo: 9 }).unwrap().is_none());
        let (hits, misses) = c.stats();
        assert_eq!((hits, misses), (0, 1));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn survives_reopen_as_hits() {
        let dir = tmp_cache_dir();
        let k1 = ThumbKey { hi: 1, lo: 1 };
        let k2 = ThumbKey { hi: 2, lo: 2 };
        {
            let mut c = ThumbCache::open(&dir).unwrap();
            c.insert(k1, &fake_thumb(1, 10)).unwrap();
            c.insert(k2, &fake_thumb(2, 20)).unwrap();
            c.flush().unwrap();
        }
        // Second run: both keys must be present and read back correctly,
        // proving the "do not regenerate on rescan" property across process
        // restarts, not just within one handle.
        let mut c = ThumbCache::open(&dir).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c.get(&k1).unwrap().unwrap().png, vec![1u8; 10]);
        assert_eq!(c.get(&k2).unwrap().unwrap().png, vec![2u8; 20]);
        let (hits, misses) = c.stats();
        assert_eq!((hits, misses), (2, 0), "reopened entries must be hits");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_or_insert_with_only_makes_on_miss() {
        let dir = tmp_cache_dir();
        let mut c = ThumbCache::open(&dir).unwrap();
        let k = ThumbKey { hi: 7, lo: 7 };
        let mut calls = 0;
        let t1 = c
            .get_or_insert_with(k, || {
                calls += 1;
                Ok(fake_thumb(5, 32))
            })
            .unwrap();
        assert_eq!(calls, 1);
        // Second call hits the cache; the closure must not run again.
        let mut calls2 = 0;
        let t2 = c
            .get_or_insert_with(k, || {
                calls2 += 1;
                Ok(fake_thumb(9, 99))
            })
            .unwrap();
        assert_eq!(calls2, 0, "closure ran on a cache hit");
        assert_eq!(t1, t2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_pack_header_is_reported_not_panicked() {
        let dir = tmp_cache_dir();
        std::fs::write(dir.join("thumbs.pack"), b"not a grainfold pack at all").unwrap();
        match ThumbCache::open(&dir) {
            Err(ThumbError::CorruptCache(_)) => {}
            other => panic!("expected CorruptCache, got {:?}", other.map(|_| "Ok")),
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
