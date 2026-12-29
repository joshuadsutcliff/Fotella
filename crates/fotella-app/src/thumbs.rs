//! The gallery's [`Loader`], backed by the `fotella-thumb` packed cache.
//!
//! Thumbnail requests at the cache edge are answered from the pack when the
//! photo's path and mtime match, and generated, inserted and returned when
//! they do not, so a second launch over an unchanged folder decodes no JPEGs.
//! Any other edge (the lightbox) bypasses the cache: the pack has no eviction,
//! and full-screen images would grow it without bound.
//!
//! The cache is one `ThumbCache` behind a mutex, so the pack keeps a single
//! writer while the gallery's own worker threads do the decoding. The lock is
//! held for one pack read or one pack append, never across a decode. We use
//! the gallery's `Pipeline` threads rather than `ThumbPool`, because the
//! pipeline serves the newest request first and skips cells the user has
//! scrolled past, and `ThumbPool` is a plain FIFO. The pipeline's thread
//! count comes from the same `PerformanceSettings::worker_threads` that
//! `ThumbPool::from_settings` reads (see `main.rs`).
//!
//! The cache receives one eighth of the settings' shared pixel budget through
//! the same [`MemoryGovernor`] used by the rest of the pipeline. Changing the
//! setting evicts the least recently used thumbnails before lowering the one
//! ceiling, so the change takes effect at once.
//!
//! On a miss, and for every edge outside the cache, the source goes through
//! [`decode_governed`]: `fotella_image::decode_file_governed` leases the
//! decode against the same governor and returns display-order pixels with
//! the EXIF orientation applied, and this module shrinks them with `image`'s
//! area filter and stores a fast-compressed PNG. That is not `fotella_thumb::thumbnail_from_rgba`'s Lanczos3 pass,
//! which measured about 45 percent slower on the 1,127-photo corpus.
//!
//! A RAW photo is never decoded here. Its thumbnail and lightbox image come
//! from the RAW route's shared worker decode (src/raw.rs), the one its export
//! also uses, and carry that decode's note in [`Decoded::source`].

mod jpeg_fast;

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(test)]
use fotella_core::PerformanceSettings;
use fotella_core::{MemoryGovernor, MIB};
use fotella_thumb::{ThumbCache, ThumbError, ThumbKey, Thumbnail};
use fotella_ui::loader::{CacheStatus, Decoded, Loader, PhotoInfo};

use crate::raw::{is_raw, RawSources};

/// Inserts between index flushes, so a crash mid-way through a cold run loses
/// at most this many thumbnails. Each flush rewrites 36 bytes per entry.
const FLUSH_EVERY: usize = 256;

pub struct ThumbLoader {
    edge: u32,
    governor: MemoryGovernor,
    state: Mutex<State>,
    /// The RAW route, which thumbnails and lightbox images of RAW files come
    /// from. Without it a RAW is refused with that reason.
    raw: Option<Arc<RawSources>>,
    /// The banner line for a video whose OS decoder is missing (HEVC), set by
    /// the first such poster request. The play-triangle tile is a normal
    /// result, so the grid never sees an error; this is how the hint shows.
    video_notice: Mutex<Option<String>>,
}

struct State {
    cache: ThumbCache,
    unflushed: usize,
    generated: u64,
    failed: u64,
    /// Hits, misses and evictions counted by caches since replaced by a
    /// budget change, so the run's totals survive the reopen.
    carried: Carried,
}

#[derive(Debug, Clone, Copy, Default)]
struct Carried {
    hits: u64,
    misses: u64,
    evictions: u64,
    resident_evictions: u64,
}

/// What the cache did over one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub hits: u64,
    pub misses: u64,
    pub generated: u64,
    pub failed: u64,
    pub entries: usize,
    pub status: CacheStatus,
}

/// Pressure relief: drop every resident thumbnail and its lease. The packed
/// copies stay on disk and serve the next read. The governor calls this before
/// a pressured job takes its first lease and before it takes the job lock, so
/// a worker holding the cache across a decode only delays it.
impl fotella_core::PressureRelief for ThumbLoader {
    fn relieve(&self) -> u64 {
        self.lock().cache.evict_resident()
    }
}

impl ThumbLoader {
    /// The thumbnail-cache capability for the directory this loader's open
    /// cache actually uses (`ThumbCache::capability`), not a path rebuilt by
    /// the caller. [claude-code 2026-10-31]
    pub fn cache_capability(
        &self,
    ) -> fotella_core::platform_capability::CapabilityReport<
        fotella_core::platform_capability::CacheDir,
    > {
        self.lock().cache.capability()
    }

    /// Open the cache in `dir` for thumbnails of `edge` pixels, held to the
    /// settings' memory budget. A cache whose files are corrupt is deleted and
    /// started again: it is rebuildable. Only the test bench reaches the cache
    /// through `PerformanceSettings`; the application wires its governor in by
    /// hand, so this convenience is test-only.
    #[cfg(test)]
    pub fn open(
        dir: &Path,
        edge: u32,
        settings: &PerformanceSettings,
    ) -> Result<ThumbLoader, ThumbError> {
        let governor = settings
            .memory_governor()
            .map_err(|error| ThumbError::CorruptCache(error.to_string()))?;
        Self::open_with_governor(dir, edge, governor)
    }

    /// Open against the application-wide governor.
    pub fn open_with_governor(
        dir: &Path,
        edge: u32,
        governor: MemoryGovernor,
    ) -> Result<ThumbLoader, ThumbError> {
        Ok(ThumbLoader {
            edge,
            governor: governor.clone(),
            state: Mutex::new(State {
                cache: open_cache(dir, governor)?,
                unflushed: 0,
                generated: 0,
                failed: 0,
                carried: Carried::default(),
            }),
            raw: None,
            video_notice: Mutex::new(None),
        })
    }

    /// Take RAW thumbnails and lightbox images from `raw`'s shared decodes.
    pub fn with_raw(mut self, raw: Arc<RawSources>) -> ThumbLoader {
        self.raw = Some(raw);
        self
    }

    /// Pixels for `path` at most `max_edge` on a side: a RAW through the
    /// shared worker decode, JPEG thumbnails through the fast JPEG paths
    /// when applicable, and anything else through the governed decode.
    fn decode(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
        if is_video(path) {
            return self.video(path, max_edge).map(|(d, _)| d);
        }
        if !is_raw(path) {
            if max_edge <= self.edge.max(512) {
                if let Some(d) = jpeg_fast::try_decode(path, max_edge, &self.governor) {
                    return Ok(d);
                }
            }
            return decode_governed(path, max_edge, &self.governor);
        }
        match &self.raw {
            Some(raw) => raw.screen(path, max_edge),
            None => Err(format!(
                "{}: a RAW photo needs the isolated RAW worker, which this loader was not given",
                path.display()
            )),
        }
    }

    /// A video's poster frame, or the play-triangle tile when the OS has no
    /// decoder. The flag says whether the cache may keep the result: false
    /// for a missing or absent decoder, so installing the codec takes effect
    /// on the next request. A missing decoder also sets the banner notice.
    fn video(&self, path: &Path, max_edge: u32) -> Result<(Decoded, bool), String> {
        match fotella_video::poster_frame(path, max_edge) {
            Ok(f) => {
                let d = if f.width <= max_edge && f.height <= max_edge {
                    Decoded {
                        width: f.width,
                        height: f.height,
                        rgba: f.rgba,
                        source: None,
                    }
                } else {
                    downscale(f.width, f.height, f.rgba, max_edge)?
                };
                Ok((d, true))
            }
            Err(e) => {
                let persist = !matches!(
                    e,
                    fotella_video::PosterError::DecoderMissing { .. }
                        | fotella_video::PosterError::Unavailable
                );
                if let fotella_video::PosterError::DecoderMissing { hint, .. } = &e {
                    let mut n = self.video_notice.lock().unwrap_or_else(|e| e.into_inner());
                    n.get_or_insert_with(|| format!("Some videos cannot show a preview. {hint}"));
                }
                let t = fotella_thumb::gen::video_placeholder(max_edge, path)
                    .map_err(|e| e.to_string())?;
                Ok((from_png(&t.png, path)?, persist))
            }
        }
    }

    /// [`decode`](Self::decode), and whether the result may be cached.
    fn decode_persist(&self, path: &Path, max_edge: u32) -> Result<(Decoded, bool), String> {
        if is_video(path) {
            return self.video(path, max_edge);
        }
        self.decode(path, max_edge).map(|d| (d, true))
    }

    /// Flush the cache index and report what happened.
    pub fn finish(&self) -> Result<Summary, ThumbError> {
        let mut s = self.lock();
        s.cache.flush()?;
        s.unflushed = 0;
        let status = status(&s);
        Ok(Summary {
            hits: status.hits,
            misses: status.misses,
            generated: s.generated,
            failed: s.failed,
            entries: status.entries,
            status,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic elsewhere cannot leave the cache half-updated in a way that
        // matters: the worst case is one thumbnail missing from the index.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cached(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
        let modified = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .map_err(|e| e.to_string())?;
        let key = ThumbKey::new(path, Some(modified), self.edge);

        // A pack read error or undecodable bytes count as a miss and regenerate.
        // The lookup is its own statement so the guard drops before the PNG
        // decode: in edition 2021 an `if let` scrutinee's temporaries live to
        // the end of the block, which serialised every hit on the lock.
        let hit = self.lock().cache.get(&key);
        if let Ok(Some(t)) = hit {
            if let Ok(d) = from_png(&t.png, path) {
                return Ok(d);
            }
        }

        let made = self
            .decode_persist(path, max_edge)
            .and_then(|(d, persist)| {
                let png = encode_cached_thumb(&d)?;
                Ok((
                    Thumbnail {
                        width: d.width,
                        height: d.height,
                        png,
                    },
                    d,
                    persist,
                ))
            });
        let (thumb, out, persist) = match made {
            Ok(t) => t,
            Err(e) => {
                self.lock().failed += 1;
                return Err(e);
            }
        };

        let mut s = self.lock();
        s.generated += 1;
        if !persist {
            return Ok(out);
        }
        match s.cache.insert(key, &thumb) {
            Ok(()) => s.unflushed += 1,
            Err(e) => eprintln!("thumbnail cache insert failed for {}: {e}", path.display()),
        }
        if s.unflushed >= FLUSH_EVERY {
            if let Err(e) = s.cache.flush() {
                eprintln!("thumbnail cache flush failed: {e}");
            }
            s.unflushed = 0;
        }
        Ok(out)
    }
}

impl Loader for ThumbLoader {
    fn load(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
        if max_edge == self.edge {
            self.cached(path, max_edge)
        } else {
            self.decode(path, max_edge)
        }
    }

    fn info(&self, path: &Path) -> PhotoInfo {
        photo_info(path)
    }

    fn cache_status(&self) -> Option<CacheStatus> {
        Some(status(&self.lock()))
    }

    /// WI-34: a RAW file cannot be opened when the worker failed its
    /// startup handshake, and the row says why.
    fn refusal(&self, path: &Path) -> Option<String> {
        if !is_raw(path) {
            return None;
        }
        self.raw.as_ref().and_then(|raw| raw.unavailable())
    }

    /// WI-34: the persistent `RAW support unavailable: <reason>` notice.
    fn notices(&self) -> Vec<String> {
        let video = self
            .video_notice
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.raw
            .as_ref()
            .and_then(|raw| raw.unavailable())
            .into_iter()
            .chain(video)
            .collect()
    }

    /// Flush, then reopen the same directory with the new ceiling. Opening
    /// evicts least recently used thumbnails until the pack fits, and the old
    /// handle is dropped only once the new one is open, so a failed reopen
    /// leaves the cache as it was.
    fn set_memory_budget_mb(&self, mb: u64) -> Result<(), String> {
        let mut s = self.lock();
        s.cache.flush().map_err(|e| e.to_string())?;
        s.unflushed = 0;
        let budget = mb
            .max(1)
            .checked_mul(MIB)
            .ok_or_else(|| "memory budget overflows bytes".to_string())?;
        let share = budget / fotella_core::THUMBNAIL_SHARE_DIVISOR;
        let old_budget = self.governor.budget_bytes();
        if budget < old_budget {
            let old_share = s.cache.usage().budget_bytes.unwrap_or(0);
            s.cache.set_budget_bytes(share);
            if let Err(error) = self.governor.set_budget_bytes(budget) {
                s.cache.set_budget_bytes(old_share);
                return Err(error.to_string());
            }
        } else {
            self.governor
                .set_budget_bytes(budget)
                .map_err(|error| error.to_string())?;
            s.cache.set_budget_bytes(share);
        }
        Ok(())
    }
}

/// Open the cache with the settings' ceiling, rebuilding a corrupt one.
fn open_cache(dir: &Path, governor: MemoryGovernor) -> Result<ThumbCache, ThumbError> {
    match ThumbCache::open_with_governor(dir, governor.clone()) {
        Err(ThumbError::CorruptCache(why)) => {
            eprintln!(
                "thumbnail cache in {} is corrupt ({why}); rebuilding",
                dir.display()
            );
            for f in ["thumbs.pack", "thumbs.idx"] {
                let _ = std::fs::remove_file(dir.join(f));
            }
            ThumbCache::open_with_governor(dir, governor)
        }
        r => r,
    }
}

/// The cache's state, with the counts of any caches it replaced.
fn status(s: &State) -> CacheStatus {
    let (hits, misses) = s.cache.stats();
    let u = s.cache.usage();
    CacheStatus {
        budget_bytes: u.budget_bytes,
        live_bytes: u.live_pack_bytes,
        resident_bytes: u.resident_bytes,
        entries: s.cache.len(),
        evictions: s.carried.evictions + u.pack_evictions,
        resident_evictions: s.carried.resident_evictions + u.resident_evictions,
        hits: s.carried.hits + hits,
        misses: s.carried.misses + misses,
    }
}

/// The photo's display-order pixel size from its header and its camera
/// fields from its EXIF block. Reads headers only; nothing is decoded.
pub fn photo_info(path: &Path) -> PhotoInfo {
    let exif = std::fs::File::open(path).ok().and_then(|f| {
        exif::Reader::new()
            .read_from_container(&mut std::io::BufReader::new(f))
            .ok()
    });
    // A quarter-turned orientation swaps the stored width and height.
    let turned = exif
        .as_ref()
        .and_then(|e| e.get_field(exif::Tag::Orientation, exif::In::PRIMARY))
        .and_then(|f| f.value.get_uint(0))
        .is_some_and(|o| (5..=8).contains(&o));
    let dimensions = image::image_dimensions(path)
        .ok()
        .map(|(w, h)| if turned { (h, w) } else { (w, h) });
    let camera = exif.map(|e| {
        const SHOWN: [(exif::Tag, &str); 7] = [
            (exif::Tag::Make, "Make"),
            (exif::Tag::Model, "Model"),
            (exif::Tag::DateTimeOriginal, "Taken"),
            (exif::Tag::ExposureTime, "Exposure"),
            (exif::Tag::FNumber, "Aperture"),
            (exif::Tag::PhotographicSensitivity, "ISO"),
            (exif::Tag::FocalLength, "Focal length"),
        ];
        SHOWN
            .iter()
            .filter_map(|&(tag, label)| {
                // The capture date shows only in the canonical form (contract
                // section 2); a value that does not normalise shows no row.
                let v = if tag == exif::Tag::DateTimeOriginal {
                    crate::capture::exif_taken(&e)?
                } else {
                    let f = e.get_field(tag, exif::In::PRIMARY)?;
                    let v = f.display_value().with_unit(&e).to_string();
                    v.trim_matches('"').trim().to_owned()
                };
                (!v.is_empty()).then(|| (label.to_owned(), v))
            })
            .collect()
    });
    PhotoInfo { dimensions, camera }
}

/// [`decode`] under the application's governor. The decode leases its file
/// bytes, native frame, orientation copy and RGBA8 result before allocating
/// them (`decode_file_governed`), and the lease grows by the downscaled
/// buffer before the downscale allocates it. The lease returns when this
/// function does: the pixels then belong to the gallery.
///
/// A refusal waits once for the jobs in flight to finish, by taking the job
/// lock exclusively and letting it go, and retries. A second refusal is the
/// error: the photo is too large for the budget on its own.
fn decode_governed(
    path: &Path,
    max_edge: u32,
    governor: &MemoryGovernor,
) -> Result<Decoded, String> {
    let attempt = || fotella_image::decode_file_governed(path, governor);
    let (d, mut lease) = match attempt() {
        Err(fotella_image::ImageError::Memory { .. }) => {
            drop(governor.exclusive_job());
            attempt()
        }
        other => other,
    }
    .map_err(|e| e.to_string())?;
    if d.width <= max_edge && d.height <= max_edge {
        return Ok(Decoded {
            width: d.width,
            height: d.height,
            rgba: d.rgba,
            source: None,
        });
    }
    let small_bytes = u64::from(d.width.min(max_edge)) * u64::from(d.height.min(max_edge)) * 4;
    lease
        .upgrade_to(lease.bytes() + small_bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    downscale(d.width, d.height, d.rgba, max_edge)
}

/// Decode `path` to display-order RGBA8 no larger than `max_edge` on either
/// side. Smaller images are not upscaled. Outside the governor; the version
/// 1 export path now decodes governed, so only tests call this.
#[cfg(test)]
pub fn decode(path: &Path, max_edge: u32) -> Result<Decoded, String> {
    let d = fotella_image::decode_file(path).map_err(|e| e.to_string())?;
    if d.width <= max_edge && d.height <= max_edge {
        return Ok(Decoded {
            width: d.width,
            height: d.height,
            rgba: d.rgba,
            source: None,
        });
    }
    downscale(d.width, d.height, d.rgba, max_edge)
}

fn downscale(width: u32, height: u32, rgba: Vec<u8>, max_edge: u32) -> Result<Decoded, String> {
    let img = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or("decoded buffer has the wrong length")?;
    // DynamicImage::thumbnail keeps the aspect ratio; imageops::thumbnail does not.
    let small = image::DynamicImage::ImageRgba8(img)
        .thumbnail(max_edge, max_edge)
        .into_rgba8();
    Ok(Decoded {
        width: small.width(),
        height: small.height(),
        rgba: small.into_raw(),
        source: None,
    })
}

/// Whether `path` is a video by the shared media classifier.
fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .and_then(fotella_image::media_kind_for_extension)
        == Some(fotella_image::MediaKind::Video)
}

fn encode_cached_thumb(d: &Decoded) -> Result<Vec<u8>, String> {
    let pixels = d.rgba.as_chunks::<4>().0;
    if pixels.iter().all(|p| p[3] == 255) {
        use image::codecs::jpeg::JpegEncoder;
        use image::ImageEncoder;
        let pixel_count = (d.width as usize).saturating_mul(d.height as usize);
        let mut rgb = Vec::with_capacity(pixel_count.saturating_mul(3));
        for p in pixels {
            rgb.extend_from_slice(&p[..3]);
        }
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 85)
            .write_image(&rgb, d.width, d.height, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?;
        Ok(jpeg)
    } else {
        to_png(d)
    }
}

fn to_png(d: &Decoded) -> Result<Vec<u8>, String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(&d.rgba, d.width, d.height, image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(png)
}

fn from_png(png: &[u8], path: &Path) -> Result<Decoded, String> {
    let d = fotella_image::decode_bytes(png, path).map_err(|e| e.to_string())?;
    Ok(Decoded {
        width: d.width,
        height: d.height,
        rgba: d.rgba,
        source: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-thumbs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn settings() -> PerformanceSettings {
        PerformanceSettings::default()
    }

    /// The counts the tests compare; the cache status is checked on its own.
    fn summary(l: &ThumbLoader) -> Summary {
        Summary {
            status: CacheStatus::default(),
            ..l.finish().unwrap()
        }
    }

    #[test]
    fn a_miss_generates_and_a_reopened_cache_hits() {
        let dir = tempdir("hit");
        let photo = dir.join("wide.png");
        image::RgbaImage::from_pixel(1000, 500, image::Rgba([10, 20, 30, 255]))
            .save(&photo)
            .unwrap();
        let cache = dir.join("cache");

        let l = ThumbLoader::open(&cache, 256, &settings()).unwrap();
        let d = l.load(&photo, 256).unwrap();
        assert_eq!((d.width, d.height), (256, 128));
        assert_eq!(
            summary(&l),
            Summary {
                hits: 0,
                misses: 1,
                generated: 1,
                failed: 0,
                entries: 1,
                status: CacheStatus::default(),
            }
        );
        drop(l);

        let l = ThumbLoader::open(&cache, 256, &settings()).unwrap();
        let again = l.load(&photo, 256).unwrap();
        assert_eq!((again.width, again.height), (256, 128));
        assert_eq!(again.rgba.len(), d.rgba.len());
        let max_diff = again
            .rgba
            .iter()
            .zip(d.rgba.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 4,
            "opaque cache hit uses JPEG q85 within tolerance <= 4, got {max_diff}"
        );
        assert!(
            again.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
            "opaque cache hit stays opaque"
        );
        assert_eq!(
            summary(&l),
            Summary {
                hits: 1,
                misses: 0,
                generated: 0,
                failed: 0,
                entries: 1,
                status: CacheStatus::default(),
            }
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn transparent_thumbnail_uses_png_and_round_trips_exact_alpha() {
        let dir = tempdir("alpha-png");
        let photo = dir.join("alpha.png");
        let mut img = image::RgbaImage::from_pixel(600, 400, image::Rgba([20, 100, 200, 255]));
        for y in 0..200 {
            for x in 0..300 {
                img.put_pixel(x, y, image::Rgba([220, 40, 80, 120]));
            }
        }
        img.save(&photo).unwrap();
        let cache = dir.join("cache");

        let l = ThumbLoader::open(&cache, 256, &settings()).unwrap();
        let d = l.load(&photo, 256).unwrap();
        assert_eq!((d.width, d.height), (256, 171));
        assert!(d.rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 255));
        let encoded = encode_cached_thumb(&d).unwrap();
        assert!(
            encoded.starts_with(b"\x89PNG\r\n\x1a\n"),
            "alpha < 255 must encode as PNG"
        );
        assert_eq!(summary(&l).entries, 1);
        drop(l);

        let l = ThumbLoader::open(&cache, 256, &settings()).unwrap();
        let again = l.load(&photo, 256).unwrap();
        assert_eq!(
            again.rgba, d.rgba,
            "PNG cache hit must round-trip exact alpha and RGB"
        );
        assert_eq!(summary(&l).hits, 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_file_regenerates() {
        let dir = tempdir("mtime");
        let photo = dir.join("a.png");
        image::RgbaImage::new(300, 300).save(&photo).unwrap();
        let l = ThumbLoader::open(&dir.join("cache"), 256, &settings()).unwrap();
        l.load(&photo, 256).unwrap();
        let later = std::fs::metadata(&photo).unwrap().modified().unwrap()
            + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&photo)
            .unwrap()
            .set_modified(later)
            .unwrap();
        l.load(&photo, 256).unwrap();
        let s = summary(&l);
        assert_eq!((s.misses, s.generated, s.entries), (2, 2, 2));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn other_edges_bypass_the_cache_and_failures_are_errors() {
        let dir = tempdir("bypass");
        let photo = dir.join("big.png");
        image::RgbaImage::new(3000, 1500).save(&photo).unwrap();
        let bad = dir.join("bad.jpg");
        std::fs::write(&bad, b"not a jpeg").unwrap();
        let l = ThumbLoader::open(&dir.join("cache"), 256, &settings()).unwrap();

        let full = l.load(&photo, 2560).unwrap();
        assert_eq!((full.width, full.height), (2560, 1280));
        assert!(l.load(&bad, 256).is_err());
        assert!(l.load(&dir.join("missing.jpg"), 256).is_err());
        assert_eq!(
            summary(&l),
            Summary {
                hits: 0,
                misses: 1,
                generated: 0,
                failed: 1,
                entries: 0,
                status: CacheStatus::default(),
            }
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn exif_orientation_is_applied_before_caching() {
        let dir = tempdir("orient");
        let photo = dir.join("rotated.jpg");
        let mut jpeg = Vec::new();
        image::RgbImage::new(64, 32)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        // APP1 Exif with one big-endian IFD0 entry: Orientation (0x0112) = 6,
        // rotate 90 degrees clockwise to display.
        let tiff: &[u8] = &[
            b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0,
            0, 0, 0,
        ];
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(tiff);
        let len = (app1.len() + 2) as u16;
        let mut out = jpeg[..2].to_vec();
        out.extend_from_slice(&[0xff, 0xe1]);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        std::fs::write(&photo, out).unwrap();

        let cache = dir.join("cache");
        let l = ThumbLoader::open(&cache, 256, &settings()).unwrap();
        let d = l.load(&photo, 256).unwrap();
        assert_eq!((d.width, d.height), (32, 64), "portrait after rotation");
        drop(l);
        let d = ThumbLoader::open(&cache, 256, &settings())
            .unwrap()
            .load(&photo, 256)
            .unwrap();
        assert_eq!(
            (d.width, d.height),
            (32, 64),
            "the cached thumbnail is already rotated"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn decode_downscales_to_the_edge_and_reports_failures() {
        let dir = tempdir("decode");
        let p = dir.join("wide.png");
        image::RgbaImage::new(1000, 500).save(&p).unwrap();
        let d = decode(&p, 256).unwrap();
        assert_eq!((d.width, d.height), (256, 128));
        assert_eq!(d.rgba.len(), 256 * 128 * 4);
        // Small images are not upscaled, and u32::MAX means full size.
        let d = decode(&p, 4096).unwrap();
        assert_eq!((d.width, d.height), (1000, 500));
        assert_eq!((decode(&p, u32::MAX).unwrap().width), 1000);

        let bad = dir.join("bad.jpg");
        std::fs::write(&bad, b"not a jpeg").unwrap();
        assert!(decode(&bad, 256).is_err());
        assert!(decode(&dir.join("missing.jpg"), 256).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Thumbnail and lightbox decodes lease from the shared governor: a
    /// photo whose decode does not fit the budget is refused, after one wait
    /// for jobs in flight, and counted as a failure; one that fits returns
    /// every decode byte once its pixels are handed over.
    #[test]
    fn decodes_lease_from_the_shared_governor() {
        let dir = tempdir("governed");
        let photo = dir.join("big.png");
        image::RgbaImage::new(3000, 1500).save(&photo).unwrap();

        // 3000 x 1500 RGBA: 18,000,000 bytes of result alone, over 8 MiB.
        let tight = MemoryGovernor::new(8 << 20).unwrap();
        let l = ThumbLoader::open_with_governor(&dir.join("tight"), 256, tight.clone()).unwrap();
        let refused = l.load(&photo, 256).unwrap_err();
        assert!(refused.contains("budget"), "{refused}");
        assert!(
            l.load(&photo, 2560).is_err(),
            "the lightbox edge is governed too"
        );
        assert_eq!(summary(&l).failed, 1);
        let s = tight.snapshot();
        assert_eq!((s.active_bytes, s.active_leases), (0, 0), "{s:?}");

        let roomy = MemoryGovernor::new(1 << 30).unwrap();
        let l = ThumbLoader::open_with_governor(&dir.join("roomy"), 256, roomy.clone()).unwrap();
        let full = l.load(&photo, 2560).unwrap();
        assert_eq!((full.width, full.height), (2560, 1280));
        let s = roomy.snapshot();
        assert!(
            s.peak_bytes >= 3000 * 1500 * 4,
            "the decode was leased: {s:?}"
        );
        assert_eq!((s.active_bytes, s.active_leases), (0, 0), "{s:?}");
        assert_eq!(s.granted_bytes, s.returned_bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_corrupt_cache_is_rebuilt() {
        let dir = tempdir("corrupt");
        std::fs::write(dir.join("thumbs.pack"), b"garbage, not a pack header").unwrap();
        let l = ThumbLoader::open(&dir, 256, &settings()).unwrap();
        assert_eq!(summary(&l).entries, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn photo_info_reads_the_header_size_and_the_camera_fields() {
        let dir = tempdir("info");
        let jpeg = crate::fixtures::write_photo(&dir, "cam.jpg").unwrap();
        let info = photo_info(&jpeg);
        assert_eq!(info.dimensions, Some((64, 48)));
        let camera = info.camera.expect("the fixture carries EXIF");
        assert!(
            camera.contains(&("Make".to_owned(), "FotellaCam".to_owned())),
            "{camera:?}"
        );
        let taken =
            |c: &[(String, String)]| c.iter().find(|(l, _)| l == "Taken").map(|(_, v)| v.clone());
        assert_eq!(taken(&camera), None, "the fixture has no DateTimeOriginal");
        let t = crate::fixtures::write_photo_taken(&dir, "t.jpg", b"2019:05:05 10:00:00").unwrap();
        let camera = photo_info(&t).camera.expect("EXIF");
        assert_eq!(taken(&camera).as_deref(), Some("2019-05-05T10:00:00"));
        let z = crate::fixtures::write_photo_taken(&dir, "z.jpg", b"0000:00:00 00:00:00").unwrap();
        assert_eq!(taken(&photo_info(&z).camera.expect("EXIF")), None);
        // A plain PNG has no EXIF block at all, which the camera box reports.
        let plain = dir.join("plain.png");
        image::RgbaImage::new(5, 3).save(&plain).unwrap();
        assert_eq!(
            photo_info(&plain),
            PhotoInfo {
                dimensions: Some((5, 3)),
                camera: None
            }
        );
        assert_eq!(photo_info(&dir.join("missing.jpg")), PhotoInfo::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_budget_caps_the_cache_and_a_live_change_evicts_to_fit() {
        let dir = tempdir("budget");
        // Noise compresses badly, so each thumbnail is a known large size.
        let mut seed = 1u32;
        let photos: Vec<_> = (0..6)
            .map(|n| {
                let p = dir.join(format!("noise{n}.png"));
                image::RgbaImage::from_fn(256, 256, |_, _| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    image::Rgba([
                        (seed >> 24) as u8,
                        (seed >> 16) as u8,
                        (seed >> 8) as u8,
                        // Sub-opaque alpha keeps the cache on lossless PNG so each
                        // noise tile stays ~256 KiB and 6 tiles exceed the 1 MiB share.
                        254,
                    ])
                })
                .save(&p)
                .unwrap();
                p
            })
            .collect();
        let tight = PerformanceSettings {
            memory_budget_mb: 8,
            ..settings()
        };
        let l = ThumbLoader::open(&dir.join("cache"), 256, &tight).unwrap();
        for p in &photos {
            l.load(p, 256).unwrap();
        }
        let s = l.cache_status().unwrap();
        assert_eq!(s.budget_bytes, Some(1 << 20));
        assert!(s.live_bytes <= 1 << 20, "{s:?}");
        assert!(
            s.evictions > 0 && s.entries < 6,
            "six 256 KiB thumbnails cannot fit 1 MiB: {s:?}"
        );

        // Raising the budget keeps what is there; every photo then fits.
        l.set_memory_budget_mb(64).unwrap();
        for p in &photos {
            l.load(p, 256).unwrap();
        }
        let roomy = l.cache_status().unwrap();
        assert_eq!(
            (roomy.budget_bytes, roomy.entries),
            (Some(8 << 20), 6),
            "{roomy:?}"
        );
        assert!(
            roomy.evictions >= s.evictions,
            "counts carry across the reopen"
        );

        // Lowering it again evicts at once, before any further insert.
        l.set_memory_budget_mb(8).unwrap();
        let shrunk = l.cache_status().unwrap();
        assert!(
            shrunk.live_bytes <= 1 << 20 && shrunk.entries < 6,
            "{shrunk:?}"
        );
        assert!(shrunk.evictions > roomy.evictions);
        drop(l);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn video_paths_take_the_poster_route() {
        assert!(is_video(Path::new("/p/a.MOV")));
        assert!(is_video(Path::new("/p/a.mp4")));
        assert!(!is_video(Path::new("/p/a.heic")));
        // A file that is not there is a failed poster: the placeholder tile
        // comes back as a normal result, not an error. (Off the cache edge,
        // because the cache edge reads the file's mtime first.)
        let dir = tempdir("video-missing");
        let l = ThumbLoader::open(&dir.join("cache"), 256, &settings()).unwrap();
        let d = l
            .load(&dir.join("gone.mov"), 128)
            .expect("placeholder tile");
        assert_eq!((d.width, d.height), (128, 128));
        drop(l);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Real HEVC .mov through the app path. Needs `FOTELLA_TEST_MOV`.
    #[test]
    #[ignore = "needs FOTELLA_TEST_MOV (an HEVC .mov) and an OS video decoder"]
    fn real_hevc_mov_poster_through_the_app_path() {
        let mov = PathBuf::from(std::env::var("FOTELLA_TEST_MOV").expect("FOTELLA_TEST_MOV"));
        let dir = tempdir("real-mov");
        let l = ThumbLoader::open(&dir.join("cache"), 256, &settings()).unwrap();
        let d = l.load(&mov, 256).expect("poster or placeholder");
        println!(
            "mov thumb {}x{} notices={:?}",
            d.width,
            d.height,
            l.notices()
        );
        assert!(l.notices().is_empty(), "decoder present, no notice");
        assert_eq!((d.width, d.height), (256, 192), "320x240 fitted to 256");
        // A real poster is persisted: the second load is a pack hit.
        let _ = l.load(&mov, 256).unwrap();
        assert!(l.cache_status().unwrap().hits >= 1);
        drop(l);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Real HEIC through `decode_file` and the app path. Needs `FOTELLA_TEST_HEIC`.
    #[test]
    #[ignore = "needs FOTELLA_TEST_HEIC (a .heic) and an OS HEIF decoder"]
    fn real_heic_through_decode_file_and_the_app_path() {
        let heic = PathBuf::from(std::env::var("FOTELLA_TEST_HEIC").expect("FOTELLA_TEST_HEIC"));
        let full = fotella_image::decode_file(&heic).expect("decode_file");
        println!("heic full {}x{}", full.width, full.height);
        assert!(full.width > 0 && full.rgba.len() == (full.width * full.height * 4) as usize);
        let dir = tempdir("real-heic");
        let l = ThumbLoader::open(&dir.join("cache"), 256, &settings()).unwrap();
        let d = l.load(&heic, 256).expect("app thumbs path");
        println!("heic thumb {}x{}", d.width, d.height);
        assert!(d.width.max(d.height) <= 256 && d.width > 0);
        drop(l);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn quadrant_jpeg(w: u32, h: u32, orientation: Option<u16>) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            match (x < w / 2, y < h / 2) {
                (true, true) => image::Rgb([220, 30, 30]), // top-left: red
                (false, true) => image::Rgb([30, 220, 30]), // top-right: green
                (true, false) => image::Rgb([30, 30, 220]), // bottom-left: blue
                (false, false) => image::Rgb([220, 220, 30]), // bottom-right: yellow
            }
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
            .encode_image(&img)
            .unwrap();
        let Some(orient) = orientation else {
            return jpeg;
        };
        let mut tiff = b"MM\x00\x2a\x00\x00\x00\x08\x00\x01".to_vec();
        tiff.extend_from_slice(&0x0112u16.to_be_bytes());
        tiff.extend_from_slice(&3u16.to_be_bytes());
        tiff.extend_from_slice(&1u32.to_be_bytes());
        tiff.extend_from_slice(&orient.to_be_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let len = (app1.len() + 2) as u16;
        let mut out = jpeg[..2].to_vec();
        out.extend_from_slice(&[0xff, 0xe1]);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    #[test]
    fn fast_dc_jpeg_applies_all_eight_exif_orientations_and_leases_governor() {
        let dir = tempdir("dc-orient");
        let cache = dir.join("cache");
        let gov = MemoryGovernor::new(1 << 30).unwrap();
        let loader = ThumbLoader::open_with_governor(&cache, 128, gov.clone()).unwrap();

        for orient in 1u16..=8 {
            let p = dir.join(format!("q_{orient}.jpg"));
            // 1024x512 -> 1/8 DC is 128x64, so DC-only serves max_edge = 128.
            std::fs::write(&p, quadrant_jpeg(1024, 512, Some(orient))).unwrap();

            let fast = jpeg_fast::try_decode(&p, 128, &gov)
                .unwrap_or_else(|| panic!("DC fast path should handle orientation {orient}"));
            let ref_img = decode_governed(&p, 128, &gov).unwrap();
            assert_eq!(
                (fast.width, fast.height),
                (ref_img.width, ref_img.height),
                "dimensions mismatch for orientation {orient}"
            );

            // Sample centers of all 4 quadrants and verify colors match reference.
            let sample = |d: &Decoded, x: u32, y: u32| -> [u8; 3] {
                let idx = ((y * d.width + x) * 4) as usize;
                [d.rgba[idx], d.rgba[idx + 1], d.rgba[idx + 2]]
            };
            for (qx, qy) in [
                (fast.width / 4, fast.height / 4),
                (fast.width * 3 / 4, fast.height / 4),
                (fast.width / 4, fast.height * 3 / 4),
                (fast.width * 3 / 4, fast.height * 3 / 4),
            ] {
                let a = sample(&fast, qx, qy);
                let b = sample(&ref_img, qx, qy);
                let diff = a[0]
                    .abs_diff(b[0])
                    .max(a[1].abs_diff(b[1]))
                    .max(a[2].abs_diff(b[2]));
                assert!(
                    diff <= 20,
                    "orientation {orient} quadrant ({qx},{qy}) fast={a:?} ref={b:?}"
                );
            }

            // Full load at thumbnail edge succeeds and leaves governor balanced.
            let loaded = loader.load(&p, 128).unwrap();
            assert_eq!(
                (loaded.width, loaded.height),
                (ref_img.width, ref_img.height)
            );
        }

        // Lightbox edge (> edge.max(512)) must bypass fast paths cleanly.
        let p = dir.join("q_6.jpg");
        let full = loader.load(&p, 2560).unwrap();
        assert_eq!((full.width, full.height), (512, 1024));

        drop(loader);
        let snap = gov.snapshot();
        assert_eq!((snap.active_bytes, snap.active_leases), (0, 0), "{snap:?}");
        assert_eq!(snap.granted_bytes, snap.returned_bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn build_mpf_jpeg(
        main_w: u32,
        main_h: u32,
        main_orient: u16,
        preview: &[u8],
        kind: u32,
    ) -> Vec<u8> {
        let main = quadrant_jpeg(main_w, main_h, None);
        let mut tiff = b"MM\x00\x2a\x00\x00\x00\x08\x00\x01".to_vec();
        tiff.extend_from_slice(&0x0112u16.to_be_bytes());
        tiff.extend_from_slice(&3u16.to_be_bytes());
        tiff.extend_from_slice(&1u32.to_be_bytes());
        tiff.extend_from_slice(&main_orient.to_be_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let app1_seg_len = (app1.len() + 2) as u16;

        let mut mpf = b"II\x2a\0\x08\0\0\0".to_vec();
        mpf.extend_from_slice(&1u16.to_le_bytes());
        mpf.extend_from_slice(&0xB002u16.to_le_bytes());
        mpf.extend_from_slice(&7u16.to_le_bytes());
        mpf.extend_from_slice(&32u32.to_le_bytes());
        mpf.extend_from_slice(&26u32.to_le_bytes());
        mpf.extend_from_slice(&0u32.to_le_bytes());
        let seg_len = 2 + 4 + mpf.len() + 32;
        let mpf_base = 2 + 2 + app1_seg_len as usize + 8;
        let preview_at = 2 + 2 + app1_seg_len as usize + 2 + seg_len + (main.len() - 2);
        for (k, size, offset) in [
            (0x03_0000u32, main.len() as u32, 0u32),
            (kind, preview.len() as u32, (preview_at - mpf_base) as u32),
        ] {
            mpf.extend_from_slice(&k.to_le_bytes());
            mpf.extend_from_slice(&size.to_le_bytes());
            mpf.extend_from_slice(&offset.to_le_bytes());
            mpf.extend_from_slice(&0u32.to_le_bytes());
        }

        let mut file = vec![0xFF, 0xD8, 0xFF, 0xE1];
        file.extend_from_slice(&app1_seg_len.to_be_bytes());
        file.extend_from_slice(&app1);
        file.extend_from_slice(&[0xFF, 0xE2]);
        file.extend_from_slice(&(seg_len as u16).to_be_bytes());
        file.extend_from_slice(b"MPF\0");
        file.extend_from_slice(&mpf);
        file.extend_from_slice(&main[2..]);
        assert_eq!(file.len(), preview_at);
        file.extend_from_slice(preview);
        file
    }

    #[test]
    fn fast_embedded_mpf_preview_uses_preview_and_respects_shape_and_orientation() {
        let dir = tempdir("mpf-preview");
        let gov = MemoryGovernor::new(1 << 30).unwrap();

        // Preview has no EXIF orientation of its own (NoTransforms), so main IFD0 (6) applies.
        let preview = quadrant_jpeg(600, 400, None);
        let p_main_orient = dir.join("mpf_main_orient.jpg");
        std::fs::write(
            &p_main_orient,
            build_mpf_jpeg(1200, 800, 6, &preview, 0x01_0002),
        )
        .unwrap();
        let d = jpeg_fast::try_decode(&p_main_orient, 256, &gov).expect("MPF preview fits");
        assert_eq!((d.width, d.height), (171, 256));
        // Red (top-left before Rotate90) moves to top-right after Rotate90.
        let tr = ((d.height / 4) * d.width + (d.width * 3 / 4)) as usize * 4;
        assert!(
            d.rgba[tr] > 170 && d.rgba[tr + 1] < 80,
            "top-right should be red: {:?}",
            &d.rgba[tr..tr + 4]
        );

        // Preview carries its own EXIF orientation (8 = Rotate270); preview's own takes precedence.
        let preview_own = quadrant_jpeg(600, 400, Some(8));
        let p_prev_orient = dir.join("mpf_prev_orient.jpg");
        std::fs::write(
            &p_prev_orient,
            build_mpf_jpeg(1200, 800, 6, &preview_own, 0x01_0002),
        )
        .unwrap();
        let d2 = jpeg_fast::try_decode(&p_prev_orient, 256, &gov).expect("MPF preview fits");
        assert_eq!((d2.width, d2.height), (171, 256));
        // Red (top-left before Rotate270) moves to bottom-left after Rotate270.
        let bl = ((d2.height * 3 / 4) * d2.width + (d2.width / 4)) as usize * 4;
        assert!(
            d2.rgba[bl] > 170 && d2.rgba[bl + 1] < 80,
            "bottom-left should be red: {:?}",
            &d2.rgba[bl..bl + 4]
        );

        // Mismatched shape preview and small main image (< 8 * 256) must skip fast paths.
        let bad_shape = quadrant_jpeg(400, 400, None);
        let p_mismatch = dir.join("mpf_mismatch.jpg");
        std::fs::write(
            &p_mismatch,
            build_mpf_jpeg(1200, 800, 1, &bad_shape, 0x01_0002),
        )
        .unwrap();
        assert!(jpeg_fast::try_decode(&p_mismatch, 256, &gov).is_none());

        let snap = gov.snapshot();
        assert_eq!((snap.active_bytes, snap.active_leases), (0, 0), "{snap:?}");
        assert_eq!(snap.granted_bytes, snap.returned_bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
