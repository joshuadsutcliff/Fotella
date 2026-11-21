//! A byte-budgeted packed thumbnail cache.
//!
//! The pack stores PNG payloads while the index maps cache keys to byte ranges.
//! A configured share caps both live pack payload and the resident LRU. Each
//! resident payload also holds an exact lease from the shared pixel governor.
//! Pack holes are reused before the file grows, and [`ThumbCache::flush`]
//! compacts remaining holes so the file settles at header plus live bytes.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use fotella_core::{MemoryGovernor, MemoryLease, PerformanceSettings};

use crate::error::{Result, ThumbError};
use crate::gen::{ThumbKey, Thumbnail};

const PACK_MAGIC: &[u8; 11] = b"FOTELLA-TP\0";
const IDX_MAGIC: &[u8; 11] = b"FOTELLA-TI\0";
const PACK_VERSION: u32 = 1;
const IDX_VERSION: u32 = 2;
const PACK_HEADER_LEN: u64 = PACK_MAGIC.len() as u64 + 4;
const IDX_RECORD_LEN_V1: usize = 16 + 8 + 4 + 4 + 4;
const IDX_RECORD_LEN_V2: usize = IDX_RECORD_LEN_V1 + 8;

#[derive(Debug, Clone, Copy)]
struct Entry {
    offset: u64,
    len: u32,
    width: u32,
    height: u32,
    last_used: u64,
}

struct ResidentEntry {
    thumb: Thumbnail,
    last_used: u64,
    _lease: Option<MemoryLease>,
}

/// Observable cache state for diagnostics and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheUsage {
    /// Configured ceiling for live PNG bytes. `None` is the compatibility
    /// constructor; settings-aware constructors always set a ceiling.
    pub budget_bytes: Option<u64>,
    /// Bytes referenced by the on-disk index.
    pub live_pack_bytes: u64,
    /// PNG bytes currently retained in the in-memory LRU.
    pub resident_bytes: u64,
    /// Index entries removed to honour the pack budget.
    pub pack_evictions: u64,
    /// Resident entries dropped while the on-disk entry remained live.
    pub resident_evictions: u64,
    /// Inserts larger than the complete budget, returned successfully but not
    /// cached because retaining them would violate the ceiling.
    pub rejected_oversize: u64,
}

/// Packed on-disk thumbnails plus a resident LRU of recently used payloads.
pub struct ThumbCache {
    dir: PathBuf,
    pack_path: PathBuf,
    idx_path: PathBuf,
    index: HashMap<ThumbKey, Entry>,
    pack: Option<File>,
    pack_len: u64,
    free_ranges: Vec<(u64, u64)>,
    max_bytes: Option<u64>,
    governor: Option<MemoryGovernor>,
    live_bytes: u64,
    resident: HashMap<ThumbKey, ResidentEntry>,
    resident_bytes: u64,
    clock: u64,
    dirty: bool,
    hits: u64,
    misses: u64,
    pack_evictions: u64,
    resident_evictions: u64,
    rejected_oversize: u64,
}

impl ThumbCache {
    /// Diagnostic only: open with no ceiling and no governor, so resident
    /// thumbnails are unleased. Tests and the pipeline bench use it; the
    /// application opens through [`ThumbCache::open_with_governor`].
    pub fn open_unbounded_diagnostic(dir: impl AsRef<Path>) -> Result<Self> {
        Self::open_inner(dir.as_ref(), None, None)
    }

    /// Diagnostic only: open under a governor of its own, built from
    /// `settings`. A second governor beside the application's would be a
    /// second budget, so production code passes the one governor to
    /// [`ThumbCache::open_with_governor`] instead.
    pub fn open_with_settings_diagnostic(
        dir: impl AsRef<Path>,
        settings: &PerformanceSettings,
    ) -> Result<Self> {
        let governor = settings
            .memory_governor()
            .map_err(|error| ThumbError::CorruptCache(error.to_string()))?;
        Self::open_with_governor(dir, governor)
    }

    /// Open with a share of an application-wide governor.
    pub fn open_with_governor(dir: impl AsRef<Path>, governor: MemoryGovernor) -> Result<Self> {
        let share = governor.thumbnail_share_bytes();
        Self::open_inner(dir.as_ref(), Some(share), Some(governor))
    }

    /// Diagnostic only: open with an exact byte ceiling under a governor of
    /// its own, for deterministic tests.
    pub fn open_with_budget_bytes_diagnostic(
        dir: impl AsRef<Path>,
        budget_bytes: u64,
    ) -> Result<Self> {
        let governor = MemoryGovernor::new(budget_bytes)
            .map_err(|error| ThumbError::CorruptCache(error.to_string()))?;
        Self::open_inner(dir.as_ref(), Some(budget_bytes), Some(governor))
    }

    fn open_inner(
        dir: &Path,
        max_bytes: Option<u64>,
        governor: Option<MemoryGovernor>,
    ) -> Result<Self> {
        let dir = dir.to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| ThumbError::io(&dir, e))?;
        let pack_path = dir.join("thumbs.pack");
        let idx_path = dir.join("thumbs.idx");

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
            pack.write_all(PACK_MAGIC)
                .and_then(|_| pack.write_all(&PACK_VERSION.to_le_bytes()))
                .map_err(|e| ThumbError::io(&pack_path, e))?;
            PACK_HEADER_LEN
        } else {
            Self::validate_pack_header(&mut pack, &pack_path)?;
            pack_meta_len
        };

        let index = if idx_path.exists() {
            Self::load_index(&idx_path)?
        } else {
            HashMap::new()
        };
        let live_bytes = index.values().map(|entry| u64::from(entry.len)).sum();
        let clock = index
            .values()
            .map(|entry| entry.last_used)
            .max()
            .unwrap_or(0);
        let free_ranges = Self::find_free_ranges(&index, pack_len)?;

        let mut cache = Self {
            dir,
            pack_path,
            idx_path,
            index,
            pack: Some(pack),
            pack_len,
            free_ranges,
            max_bytes,
            governor,
            live_bytes,
            resident: HashMap::new(),
            resident_bytes: 0,
            clock,
            dirty: false,
            hits: 0,
            misses: 0,
            pack_evictions: 0,
            resident_evictions: 0,
            rejected_oversize: 0,
        };

        cache.evict_to_fit(0);
        if cache
            .max_bytes
            .is_some_and(|max| cache.pack_len > PACK_HEADER_LEN.saturating_add(max))
        {
            cache.compact()?;
        }
        Ok(cache)
    }

    fn validate_pack_header(pack: &mut File, path: &Path) -> Result<()> {
        let mut magic = [0u8; 11];
        let mut version = [0u8; 4];
        pack.seek(SeekFrom::Start(0))
            .and_then(|_| pack.read_exact(&mut magic))
            .and_then(|_| pack.read_exact(&mut version))
            .map_err(|e| ThumbError::io(path, e))?;
        if &magic != PACK_MAGIC {
            return Err(ThumbError::CorruptCache("pack magic mismatch".into()));
        }
        let version = u32::from_le_bytes(version);
        if version != PACK_VERSION {
            return Err(ThumbError::CorruptCache(format!(
                "pack version {version} unsupported"
            )));
        }
        Ok(())
    }

    fn load_index(path: &Path) -> Result<HashMap<ThumbKey, Entry>> {
        let mut file = File::open(path).map_err(|e| ThumbError::io(path, e))?;
        let mut magic = [0u8; 11];
        let mut number = [0u8; 4];
        file.read_exact(&mut magic)
            .map_err(|e| ThumbError::io(path, e))?;
        if &magic != IDX_MAGIC {
            return Err(ThumbError::CorruptCache("index magic mismatch".into()));
        }
        file.read_exact(&mut number)
            .map_err(|e| ThumbError::io(path, e))?;
        let version = u32::from_le_bytes(number);
        if version != 1 && version != IDX_VERSION {
            return Err(ThumbError::CorruptCache(format!(
                "index version {version} unsupported"
            )));
        }
        file.read_exact(&mut number)
            .map_err(|e| ThumbError::io(path, e))?;
        let count = u32::from_le_bytes(number) as usize;
        let record_len = if version == 1 {
            IDX_RECORD_LEN_V1
        } else {
            IDX_RECORD_LEN_V2
        };

        let mut index = HashMap::with_capacity(count);
        let mut record = vec![0u8; record_len];
        for ordinal in 0..count {
            file.read_exact(&mut record)
                .map_err(|e| ThumbError::io(path, e))?;
            let key = ThumbKey::from_bytes(record[0..16].try_into().unwrap());
            let last_used = if version == 1 {
                ordinal as u64 + 1
            } else {
                u64::from_le_bytes(record[36..44].try_into().unwrap())
            };
            index.insert(
                key,
                Entry {
                    offset: u64::from_le_bytes(record[16..24].try_into().unwrap()),
                    len: u32::from_le_bytes(record[24..28].try_into().unwrap()),
                    width: u32::from_le_bytes(record[28..32].try_into().unwrap()),
                    height: u32::from_le_bytes(record[32..36].try_into().unwrap()),
                    last_used,
                },
            );
        }
        Ok(index)
    }

    fn find_free_ranges(
        index: &HashMap<ThumbKey, Entry>,
        pack_len: u64,
    ) -> Result<Vec<(u64, u64)>> {
        let mut entries: Vec<Entry> = index.values().copied().collect();
        entries.sort_by_key(|entry| entry.offset);
        let mut free = Vec::new();
        let mut cursor = PACK_HEADER_LEN;
        for entry in entries {
            let end = entry.offset.saturating_add(u64::from(entry.len));
            if entry.offset < PACK_HEADER_LEN || end > pack_len || entry.offset < cursor {
                return Err(ThumbError::CorruptCache(
                    "index contains an invalid or overlapping pack range".into(),
                ));
            }
            if entry.offset > cursor {
                free.push((cursor, entry.offset - cursor));
            }
            cursor = end;
        }
        if cursor < pack_len {
            free.push((cursor, pack_len - cursor));
        }
        Ok(free)
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }

    pub fn usage(&self) -> CacheUsage {
        CacheUsage {
            budget_bytes: self.max_bytes,
            live_pack_bytes: self.live_bytes,
            resident_bytes: self.resident_bytes,
            pack_evictions: self.pack_evictions,
            resident_evictions: self.resident_evictions,
            rejected_oversize: self.rejected_oversize,
        }
    }

    pub fn contains(&self, key: &ThumbKey) -> bool {
        self.index.contains_key(key)
    }

    pub fn get(&mut self, key: &ThumbKey) -> Result<Option<Thumbnail>> {
        let entry = match self.index.get(key).copied() {
            Some(entry) => entry,
            None => {
                self.misses += 1;
                return Ok(None);
            }
        };
        self.hits += 1;
        let tick = self.next_tick();
        if let Some(index_entry) = self.index.get_mut(key) {
            index_entry.last_used = tick;
        }
        self.dirty = true;

        if let Some(thumb) = self.resident.get(key).map(|entry| entry.thumb.clone()) {
            if let Some(resident) = self.resident.get_mut(key) {
                resident.last_used = tick;
            }
            return Ok(Some(thumb));
        }

        let mut png = vec![0u8; entry.len as usize];
        let pack_path = self.pack_path.clone();
        let pack = self.pack_mut()?;
        pack.seek(SeekFrom::Start(entry.offset))
            .and_then(|_| pack.read_exact(&mut png))
            .map_err(|e| ThumbError::io(&pack_path, e))?;
        let thumb = Thumbnail {
            width: entry.width,
            height: entry.height,
            png,
        };
        self.retain_resident(*key, thumb.clone(), tick);
        Ok(Some(thumb))
    }

    pub fn insert(&mut self, key: ThumbKey, thumb: &Thumbnail) -> Result<()> {
        let len = u64::try_from(thumb.png.len())
            .map_err(|_| ThumbError::CorruptCache("thumbnail length exceeds u64".into()))?;
        if len > u64::from(u32::MAX) {
            return Err(ThumbError::CorruptCache(
                "thumbnail is too large for the pack format".into(),
            ));
        }
        if self.max_bytes.is_some_and(|max| len > max) {
            self.rejected_oversize += 1;
            return Ok(());
        }

        if let Some(old) = self.index.remove(&key) {
            self.live_bytes = self.live_bytes.saturating_sub(u64::from(old.len));
            self.add_free_range(old.offset, u64::from(old.len));
            self.remove_resident(&key, false);
        }
        self.evict_to_fit(len);

        let offset = self.allocate_range(len)?;
        let pack_path = self.pack_path.clone();
        let pack = self.pack_mut()?;
        pack.seek(SeekFrom::Start(offset))
            .and_then(|_| pack.write_all(&thumb.png))
            .map_err(|e| ThumbError::io(&pack_path, e))?;
        self.pack_len = self.pack_len.max(offset.saturating_add(len));
        self.live_bytes = self.live_bytes.saturating_add(len);
        let tick = self.next_tick();
        self.index.insert(
            key,
            Entry {
                offset,
                len: len as u32,
                width: thumb.width,
                height: thumb.height,
                last_used: tick,
            },
        );
        self.retain_resident(key, thumb.clone(), tick);
        self.dirty = true;
        Ok(())
    }

    pub fn get_or_insert_with<F>(&mut self, key: ThumbKey, make: F) -> Result<Thumbnail>
    where
        F: FnOnce() -> Result<Thumbnail>,
    {
        if let Some(thumb) = self.get(&key)? {
            return Ok(thumb);
        }
        let thumb = make()?;
        self.insert(key, &thumb)?;
        Ok(thumb)
    }

    /// [`Self::get_or_insert_with`] for a [`crate::gen::Generated`] result:
    /// a result with `persist == false` (a decoder-missing stand-in) is
    /// returned but not stored, so it is made again on the next request.
    /// An `Err` (for example a HEIC whose codec is missing) is never stored.
    pub fn get_or_generate<F>(&mut self, key: ThumbKey, make: F) -> Result<Thumbnail>
    where
        F: FnOnce() -> Result<crate::gen::Generated>,
    {
        if let Some(thumb) = self.get(&key)? {
            return Ok(thumb);
        }
        let made = make()?;
        if made.persist {
            self.insert(key, &made.thumb)?;
        }
        Ok(made.thumb)
    }

    fn allocate_range(&mut self, len: u64) -> Result<u64> {
        if let Some((index, &(offset, available))) = self
            .free_ranges
            .iter()
            .enumerate()
            .find(|(_, (_, available))| *available >= len)
        {
            if available == len {
                self.free_ranges.remove(index);
            } else {
                self.free_ranges[index] = (offset + len, available - len);
            }
            return Ok(offset);
        }

        if self
            .max_bytes
            .is_none_or(|max| self.pack_len.saturating_add(len) <= PACK_HEADER_LEN + max)
        {
            return Ok(self.pack_len);
        }

        self.compact()?;
        Ok(self.pack_len)
    }

    fn evict_to_fit(&mut self, additional: u64) {
        let Some(max) = self.max_bytes else {
            return;
        };
        while self.live_bytes.saturating_add(additional) > max {
            let Some((&key, _)) = self.index.iter().min_by_key(|(_, entry)| entry.last_used) else {
                break;
            };
            self.evict_key(&key);
        }
    }

    fn evict_key(&mut self, key: &ThumbKey) {
        if let Some(entry) = self.index.remove(key) {
            self.live_bytes = self.live_bytes.saturating_sub(u64::from(entry.len));
            self.add_free_range(entry.offset, u64::from(entry.len));
            self.remove_resident(key, false);
            self.pack_evictions += 1;
            self.dirty = true;
        }
    }

    fn retain_resident(&mut self, key: ThumbKey, thumb: Thumbnail, tick: u64) {
        let Some(max) = self.max_bytes else {
            return;
        };
        let len = thumb.png.len() as u64;
        if len > max {
            return;
        }
        self.remove_resident(&key, false);
        while self.resident_bytes.saturating_add(len) > max {
            let Some((&oldest, _)) = self
                .resident
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
            else {
                return;
            };
            self.remove_resident(&oldest, true);
        }
        let lease = loop {
            let acquired = self.governor.as_ref().map(|governor| {
                if max == governor.thumbnail_share_bytes() {
                    governor.try_acquire_thumbnail(len)
                } else {
                    governor.try_acquire(fotella_core::MemoryKind::ResidentThumbnail, len)
                }
            });
            match acquired {
                None => break None,
                Some(Ok(lease)) => break Some(lease),
                Some(Err(_)) => {
                    let Some((&oldest, _)) = self
                        .resident
                        .iter()
                        .min_by_key(|(_, entry)| entry.last_used)
                    else {
                        return;
                    };
                    self.remove_resident(&oldest, true);
                }
            }
        };
        self.resident_bytes = self.resident_bytes.saturating_add(len);
        self.resident.insert(
            key,
            ResidentEntry {
                thumb,
                last_used: tick,
                _lease: lease,
            },
        );
    }

    fn remove_resident(&mut self, key: &ThumbKey, count_eviction: bool) {
        if let Some(entry) = self.resident.remove(key) {
            self.resident_bytes = self
                .resident_bytes
                .saturating_sub(entry.thumb.png.len() as u64);
            if count_eviction {
                self.resident_evictions += 1;
            }
        }
    }

    /// Drop every resident payload and its lease, counting each as an
    /// eviction, and return the bytes released. The packed entries stay on
    /// disk. This is the cache's pressure relief.
    pub fn evict_resident(&mut self) -> u64 {
        let released = self.resident_bytes;
        let keys: Vec<ThumbKey> = self.resident.keys().copied().collect();
        for key in keys {
            self.remove_resident(&key, true);
        }
        released
    }

    fn add_free_range(&mut self, offset: u64, len: u64) {
        if len == 0 {
            return;
        }
        self.free_ranges.push((offset, len));
        self.free_ranges.sort_by_key(|range| range.0);
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(self.free_ranges.len());
        for (start, range_len) in self.free_ranges.drain(..) {
            if let Some((last_start, last_len)) = merged.last_mut() {
                let last_end = last_start.saturating_add(*last_len);
                if start <= last_end {
                    *last_len = last_end.max(start.saturating_add(range_len)) - *last_start;
                    continue;
                }
            }
            merged.push((start, range_len));
        }
        self.free_ranges = merged;
    }

    fn compact(&mut self) -> Result<()> {
        let tmp = self.pack_path.with_extension("pack.tmp");
        let mut output = File::create(&tmp).map_err(|e| ThumbError::io(&tmp, e))?;
        output
            .write_all(PACK_MAGIC)
            .and_then(|_| output.write_all(&PACK_VERSION.to_le_bytes()))
            .map_err(|e| ThumbError::io(&tmp, e))?;

        let mut ordered: Vec<(ThumbKey, Entry)> = self
            .index
            .iter()
            .map(|(&key, &entry)| (key, entry))
            .collect();
        ordered.sort_by_key(|(_, entry)| entry.offset);
        let mut cursor = PACK_HEADER_LEN;
        let mut offsets = Vec::with_capacity(ordered.len());
        for (key, entry) in ordered {
            let mut bytes = vec![0u8; entry.len as usize];
            let pack_path = self.pack_path.clone();
            let pack = self.pack_mut()?;
            pack.seek(SeekFrom::Start(entry.offset))
                .and_then(|_| pack.read_exact(&mut bytes))
                .map_err(|e| ThumbError::io(&pack_path, e))?;
            output
                .write_all(&bytes)
                .map_err(|e| ThumbError::io(&tmp, e))?;
            offsets.push((key, cursor));
            cursor += u64::from(entry.len);
        }
        output.flush().map_err(|e| ThumbError::io(&tmp, e))?;
        drop(output);
        drop(self.pack.take());

        #[cfg(target_os = "windows")]
        std::fs::remove_file(&self.pack_path).map_err(|e| ThumbError::io(&self.pack_path, e))?;
        if let Err(error) = std::fs::rename(&tmp, &self.pack_path) {
            self.reopen_pack().ok();
            return Err(ThumbError::io(&self.pack_path, error));
        }
        self.reopen_pack()?;
        for (key, offset) in offsets {
            if let Some(entry) = self.index.get_mut(&key) {
                entry.offset = offset;
            }
        }
        self.pack_len = cursor;
        self.free_ranges.clear();
        self.dirty = true;
        Ok(())
    }

    fn reopen_pack(&mut self) -> Result<()> {
        self.pack = Some(
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.pack_path)
                .map_err(|e| ThumbError::io(&self.pack_path, e))?,
        );
        Ok(())
    }

    fn pack_mut(&mut self) -> Result<&mut File> {
        self.pack
            .as_mut()
            .ok_or_else(|| ThumbError::CorruptCache("pack handle is closed".into()))
    }

    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.saturating_add(1);
        self.clock
    }

    pub fn flush(&mut self) -> Result<()> {
        if !self.free_ranges.is_empty() {
            self.compact()?;
        }
        let pack_path = self.pack_path.clone();
        self.pack_mut()?
            .flush()
            .map_err(|e| ThumbError::io(&pack_path, e))?;
        if !self.dirty {
            return Ok(());
        }
        let tmp = self.idx_path.with_extension("idx.tmp");
        let mut file = File::create(&tmp).map_err(|e| ThumbError::io(&tmp, e))?;
        file.write_all(IDX_MAGIC)
            .and_then(|_| file.write_all(&IDX_VERSION.to_le_bytes()))
            .and_then(|_| file.write_all(&(self.index.len() as u32).to_le_bytes()))
            .map_err(|e| ThumbError::io(&tmp, e))?;
        for (key, entry) in &self.index {
            let mut record = [0u8; IDX_RECORD_LEN_V2];
            record[0..16].copy_from_slice(&key.to_bytes());
            record[16..24].copy_from_slice(&entry.offset.to_le_bytes());
            record[24..28].copy_from_slice(&entry.len.to_le_bytes());
            record[28..32].copy_from_slice(&entry.width.to_le_bytes());
            record[32..36].copy_from_slice(&entry.height.to_le_bytes());
            record[36..44].copy_from_slice(&entry.last_used.to_le_bytes());
            file.write_all(&record)
                .map_err(|e| ThumbError::io(&tmp, e))?;
        }
        file.flush().map_err(|e| ThumbError::io(&tmp, e))?;
        drop(file);
        #[cfg(target_os = "windows")]
        if self.idx_path.exists() {
            std::fs::remove_file(&self.idx_path).map_err(|e| ThumbError::io(&self.idx_path, e))?;
        }
        std::fs::rename(&tmp, &self.idx_path).map_err(|e| ThumbError::io(&self.idx_path, e))?;
        self.dirty = false;
        Ok(())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The thumbnail-cache capability: core's `probe_cache_dir` (create,
    /// write and remove one probe file) on the directory this open cache
    /// keeps its pack and index in. [claude-code 2026-10-31]
    pub fn capability(
        &self,
    ) -> fotella_core::platform_capability::CapabilityReport<
        fotella_core::platform_capability::CacheDir,
    > {
        fotella_core::platform_capability::probe_cache_dir(self.dir())
    }

    /// Apply a new cache share, evicting both resident and packed entries.
    pub fn set_budget_bytes(&mut self, budget_bytes: u64) {
        self.max_bytes = Some(budget_bytes);
        self.evict_to_fit(0);
        while self.resident_bytes > budget_bytes {
            let Some((&oldest, _)) = self
                .resident
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
            else {
                break;
            };
            self.remove_resident(&oldest, true);
        }
    }

    /// The shared governor, when this cache was opened with a budget.
    pub fn governor(&self) -> Option<MemoryGovernor> {
        self.governor.clone()
    }
}

impl Drop for ThumbCache {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn tmp_cache_dir() -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "fotella-thumb-cache-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_thumb(byte: u8, len: usize) -> Thumbnail {
        Thumbnail {
            width: 10,
            height: 8,
            png: vec![byte; len],
        }
    }

    #[test]
    fn insert_then_get_round_trips_bytes() {
        let dir = tmp_cache_dir();
        let mut cache = ThumbCache::open_unbounded_diagnostic(&dir).unwrap();
        let capability = cache.capability();
        assert!(capability.is_available(), "{capability:?}");
        assert_eq!(cache.dir(), dir);
        // [claude-code 2026-10-31] the probe ran on the cache's own directory.
        match &capability.status {
            fotella_core::platform_capability::CapabilityStatus::Available(c) => {
                assert_eq!(c.path, dir.display().to_string())
            }
            other => panic!("{other:?}"),
        }
        let key = ThumbKey { hi: 1, lo: 2 };
        let thumb = fake_thumb(0xab, 64);
        cache.insert(key, &thumb).unwrap();
        assert_eq!(cache.get(&key).unwrap().unwrap(), thumb);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn miss_on_absent_key() {
        let dir = tmp_cache_dir();
        let mut cache = ThumbCache::open_unbounded_diagnostic(&dir).unwrap();
        assert!(cache.get(&ThumbKey { hi: 9, lo: 9 }).unwrap().is_none());
        assert_eq!(cache.stats(), (0, 1));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn survives_reopen_as_hits() {
        let dir = tmp_cache_dir();
        let key1 = ThumbKey { hi: 1, lo: 1 };
        let key2 = ThumbKey { hi: 2, lo: 2 };
        {
            let mut cache = ThumbCache::open_unbounded_diagnostic(&dir).unwrap();
            cache.insert(key1, &fake_thumb(1, 10)).unwrap();
            cache.insert(key2, &fake_thumb(2, 20)).unwrap();
            cache.flush().unwrap();
        }
        let mut cache = ThumbCache::open_unbounded_diagnostic(&dir).unwrap();
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&key1).unwrap().unwrap().png, vec![1u8; 10]);
        assert_eq!(cache.get(&key2).unwrap().unwrap().png, vec![2u8; 20]);
        assert_eq!(cache.stats(), (2, 0));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_or_generate_skips_storing_decoder_missing_results() {
        let dir = tmp_cache_dir();
        let key = ThumbKey { hi: 11, lo: 11 };
        {
            let mut cache = ThumbCache::open_unbounded_diagnostic(&dir).unwrap();
            let shown = cache
                .get_or_generate(key, || {
                    Ok(crate::gen::Generated {
                        thumb: fake_thumb(3, 16),
                        persist: false,
                    })
                })
                .unwrap();
            assert_eq!(shown, fake_thumb(3, 16));
            assert!(!cache.contains(&key));
            // A HEIC whose codec is missing fails; nothing is stored.
            let heic = cache.get_or_generate(key, || {
                Err(ThumbError::Decode {
                    path: PathBuf::from("/p/a.heic"),
                    source: Box::new(fotella_image::ImageError::HeifDecoderUnavailable {
                        path: PathBuf::from("/p/a.heic"),
                        hint: "install".into(),
                    }),
                })
            });
            assert!(heic.is_err());
            assert!(!cache.contains(&key));
            cache.flush().unwrap();
        }
        // The next launch makes it again, and a real result is stored.
        let mut cache = ThumbCache::open_unbounded_diagnostic(&dir).unwrap();
        assert!(cache.is_empty());
        let mut calls = 0;
        cache
            .get_or_generate(key, || {
                calls += 1;
                Ok(crate::gen::Generated {
                    thumb: fake_thumb(4, 16),
                    persist: true,
                })
            })
            .unwrap();
        assert_eq!(calls, 1);
        assert!(cache.contains(&key));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_or_insert_with_only_makes_on_miss() {
        let dir = tmp_cache_dir();
        let mut cache = ThumbCache::open_unbounded_diagnostic(&dir).unwrap();
        let key = ThumbKey { hi: 7, lo: 7 };
        let mut calls = 0;
        let first = cache
            .get_or_insert_with(key, || {
                calls += 1;
                Ok(fake_thumb(5, 32))
            })
            .unwrap();
        assert_eq!(calls, 1);
        let mut second_calls = 0;
        let second = cache
            .get_or_insert_with(key, || {
                second_calls += 1;
                Ok(fake_thumb(9, 99))
            })
            .unwrap();
        assert_eq!(second_calls, 0);
        assert_eq!(first, second);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn budget_evicts_lru_and_caps_resident_and_pack_bytes() {
        let dir = tmp_cache_dir();
        let key1 = ThumbKey { hi: 1, lo: 1 };
        let key2 = ThumbKey { hi: 2, lo: 2 };
        let key3 = ThumbKey { hi: 3, lo: 3 };
        let mut cache = ThumbCache::open_with_budget_bytes_diagnostic(&dir, 128).unwrap();
        cache.insert(key1, &fake_thumb(1, 64)).unwrap();
        cache.insert(key2, &fake_thumb(2, 64)).unwrap();
        cache.get(&key1).unwrap();
        cache.insert(key3, &fake_thumb(3, 64)).unwrap();

        assert!(cache.contains(&key1));
        assert!(!cache.contains(&key2), "least-recently-used entry survived");
        assert!(cache.contains(&key3));
        assert_eq!(cache.len(), 2);
        assert_eq!(
            cache.usage(),
            CacheUsage {
                budget_bytes: Some(128),
                live_pack_bytes: 128,
                resident_bytes: 128,
                pack_evictions: 1,
                resident_evictions: 0,
                rejected_oversize: 0,
            }
        );
        cache.flush().unwrap();
        assert_eq!(
            std::fs::metadata(dir.join("thumbs.pack")).unwrap().len(),
            PACK_HEADER_LEN + 128
        );
        drop(cache);

        let cache = ThumbCache::open_with_budget_bytes_diagnostic(&dir, 128).unwrap();
        assert!(cache.contains(&key1));
        assert!(!cache.contains(&key2));
        assert!(cache.contains(&key3));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn thumbnail_larger_than_budget_is_not_cached() {
        let dir = tmp_cache_dir();
        let key = ThumbKey { hi: 1, lo: 1 };
        let mut cache = ThumbCache::open_with_budget_bytes_diagnostic(&dir, 32).unwrap();
        cache.insert(key, &fake_thumb(1, 64)).unwrap();
        assert!(!cache.contains(&key));
        assert_eq!(cache.usage().rejected_oversize, 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resident_entries_hold_exact_shared_governor_leases() {
        let dir = tmp_cache_dir();
        let governor = MemoryGovernor::new(1024).unwrap();
        {
            let mut cache = ThumbCache::open_with_governor(&dir, governor.clone()).unwrap();
            cache
                .insert(ThumbKey { hi: 4, lo: 2 }, &fake_thumb(7, 64))
                .unwrap();
            assert_eq!(cache.usage().resident_bytes, 64);
            assert_eq!(governor.snapshot().active_bytes, 64);
        }
        let accounting = governor.snapshot();
        assert_eq!(accounting.active_bytes, 0);
        assert_eq!(accounting.granted_bytes, accounting.returned_bytes);
        assert_eq!(accounting.active_leases, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Pressure relief drops every resident payload and its lease, and the
    /// packed copy still serves the next read.
    #[test]
    fn evict_resident_returns_every_resident_lease() {
        let dir = tmp_cache_dir();
        let governor = MemoryGovernor::new(1024).unwrap();
        let mut cache = ThumbCache::open_with_governor(&dir, governor.clone()).unwrap();
        let (a, b) = (ThumbKey { hi: 4, lo: 2 }, ThumbKey { hi: 5, lo: 3 });
        cache.insert(a, &fake_thumb(7, 40)).unwrap();
        cache.insert(b, &fake_thumb(8, 24)).unwrap();
        assert_eq!(governor.snapshot().active_bytes, 64);
        assert_eq!(cache.evict_resident(), 64);
        assert_eq!(cache.usage().resident_bytes, 0);
        assert_eq!(cache.usage().resident_evictions, 2);
        assert_eq!(governor.snapshot().active_bytes, 0);
        assert_eq!(governor.snapshot().active_leases, 0);
        assert!(cache.get(&a).unwrap().is_some(), "the packed copy remains");
        drop(cache);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_pack_header_is_reported_not_panicked() {
        let dir = tmp_cache_dir();
        std::fs::write(dir.join("thumbs.pack"), b"not a fotella pack at all").unwrap();
        match ThumbCache::open_unbounded_diagnostic(&dir) {
            Err(ThumbError::CorruptCache(_)) => {}
            other => panic!("expected CorruptCache, got {:?}", other.map(|_| "Ok")),
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
