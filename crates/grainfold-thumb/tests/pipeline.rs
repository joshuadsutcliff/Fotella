//! Integration test for the full thumbnail pipeline: generate on first run,
//! hit on rescan. This is the behavioural proof the design asks for: "a rescan
//! does not regenerate".

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use grainfold_thumb::{ThumbCache, ThumbKey, ThumbPool};
use image::{DynamicImage, ImageFormat, RgbaImage};

fn tmp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "grainfold-thumb-it-{}-{}-{}",
        tag,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_png(dir: &Path, name: &str, w: u32, h: u32, color: [u8; 4]) -> PathBuf {
    let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, image::Rgba(color)));
    let path = dir.join(name);
    let mut buf = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    std::fs::write(&path, buf).unwrap();
    path
}

/// Build a folder of small images, run the pipeline once to populate the cache,
/// then run it a second time with a fresh cache handle and assert every lookup
/// is a hit and the pool is never asked to generate anything.
#[test]
fn second_run_is_all_hits_and_regenerates_nothing() {
    let photos_dir = tmp_dir("photos");
    let cache_dir = tmp_dir("cache");
    let box_edge = 128u32;

    // 40 photos of varied sizes.
    let mut sources: Vec<(PathBuf, Option<std::time::SystemTime>)> = Vec::new();
    for i in 0..40 {
        let w = 200 + (i % 5) * 60;
        let h = 150 + (i % 3) * 40;
        let p = write_png(
            &photos_dir,
            &format!("img{i:03}.png"),
            w as u32,
            h as u32,
            [(i * 6) as u8, 90, 180, 255],
        );
        let mtime = std::fs::metadata(&p).unwrap().modified().ok();
        sources.push((p, mtime));
    }

    // ---- First run: cold cache. Every key misses and is generated. ----
    let mut generated_first = 0usize;
    {
        let mut cache = ThumbCache::open(&cache_dir).unwrap();
        let pool = ThumbPool::new(4);
        let mut outstanding = 0;
        for (path, mtime) in &sources {
            let key = ThumbKey::new(path, *mtime, box_edge);
            if !cache.contains(&key) {
                pool.submit_path(path.clone(), *mtime, box_edge).unwrap();
                outstanding += 1;
            }
        }
        for result in pool.drain(outstanding) {
            let thumb = result.outcome.expect("first-run generation failed");
            cache.insert(result.key, &thumb).unwrap();
            generated_first += 1;
        }
        cache.flush().unwrap();
    }
    assert_eq!(generated_first, 40, "cold run must generate every thumbnail");

    // ---- Second run: fresh handle on the same cache dir, same files. ----
    let mut cache = ThumbCache::open(&cache_dir).unwrap();
    assert_eq!(cache.len(), 40, "persisted index must survive reopen");

    let pool = ThumbPool::new(4);
    let mut misses = 0;
    for (path, mtime) in &sources {
        let key = ThumbKey::new(path, *mtime, box_edge);
        if cache.get(&key).unwrap().is_none() {
            misses += 1;
            pool.submit_path(path.clone(), *mtime, box_edge).unwrap();
        }
    }
    assert_eq!(misses, 0, "rescan of unchanged files must regenerate nothing");

    let (hits, miss_stat) = cache.stats();
    assert_eq!((hits, miss_stat), (40, 0), "every lookup on rescan is a hit");

    std::fs::remove_dir_all(&photos_dir).ok();
    std::fs::remove_dir_all(&cache_dir).ok();
}

/// Touching a file (changing its mtime) must change its key and therefore miss,
/// proving the cache is correctly invalidated when a photo is edited.
#[test]
fn changed_mtime_misses_and_regenerates() {
    let photos_dir = tmp_dir("photos-edit");
    let cache_dir = tmp_dir("cache-edit");
    let box_edge = 96u32;

    let path = write_png(&photos_dir, "edit.png", 300, 200, [10, 20, 30, 255]);
    let mtime0 = std::fs::metadata(&path).unwrap().modified().ok();

    let mut cache = ThumbCache::open(&cache_dir).unwrap();
    let key0 = ThumbKey::new(&path, mtime0, box_edge);
    let thumb = grainfold_thumb::generate(&path, box_edge).unwrap();
    cache.insert(key0, &thumb).unwrap();
    assert!(cache.contains(&key0));

    // Rewrite the file with new content so its mtime advances.
    std::thread::sleep(std::time::Duration::from_millis(10));
    write_png(&photos_dir, "edit.png", 320, 210, [40, 50, 60, 255]);
    let mtime1 = std::fs::metadata(&path).unwrap().modified().ok();
    let key1 = ThumbKey::new(&path, mtime1, box_edge);

    assert_ne!(key0, key1, "new mtime must yield a new key");
    assert!(
        !cache.contains(&key1),
        "edited file must miss so a fresh thumbnail is produced"
    );

    std::fs::remove_dir_all(&photos_dir).ok();
    std::fs::remove_dir_all(&cache_dir).ok();
}
