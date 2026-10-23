//! Integration test for the full thumbnail pipeline: generate on first run,
//! hit on rescan. This is the behavioural proof the design asks for: "a rescan
//! does not regenerate".

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fotella_thumb::{ThumbCache, ThumbKey, ThumbPool};
use image::{DynamicImage, ImageFormat, RgbaImage};

fn tmp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "fotella-thumb-it-{}-{}-{}",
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
        let mut cache = ThumbCache::open_unbounded_diagnostic(&cache_dir).unwrap();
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
    assert_eq!(
        generated_first, 40,
        "cold run must generate every thumbnail"
    );

    // ---- Second run: fresh handle on the same cache dir, same files. ----
    let mut cache = ThumbCache::open_unbounded_diagnostic(&cache_dir).unwrap();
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
    assert_eq!(
        misses, 0,
        "rescan of unchanged files must regenerate nothing"
    );

    let (hits, miss_stat) = cache.stats();
    assert_eq!(
        (hits, miss_stat),
        (40, 0),
        "every lookup on rescan is a hit"
    );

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

    let mut cache = ThumbCache::open_unbounded_diagnostic(&cache_dir).unwrap();
    let key0 = ThumbKey::new(&path, mtime0, box_edge);
    let thumb = fotella_thumb::generate(&path, box_edge).unwrap();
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

// ---- EXIF orientation matrix for the thumbnail pipeline ----
//
// Eight asymmetric fixtures, one per EXIF orientation value 1..=8, all the same
// scene stored under a different orientation tag. `fotella_thumb::generate`
// decodes through `fotella-image` (which applies orientation) and scales, so
// a correct pipeline produces the identical display-order thumbnail for every
// fixture. These tests fail on a pipeline that forwards raw stored pixels: the
// 2..=8 fixtures come out rotated or flipped. The box edge is chosen larger
// than the image so `fit_box` does not scale, which keeps pixels exact and lets
// us assert corners and whole-image equality rather than fuzzy colours.

/// Canonical display-order scene: an asymmetric, non-square gradient where
/// every pixel encodes its own `(x, y)`.
fn canonical_display(w: u32, h: u32) -> Vec<[u8; 4]> {
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            px.push([(x * 37 + 5) as u8, (y * 37 + 5) as u8, 150, 255]);
        }
    }
    px
}

/// A stored-coordinate mapping: `(display_x, display_y, W, H) ->
/// (stored_x, stored_y)`. Aliased so clippy's `type_complexity` lint stays
/// quiet under `-D warnings`.
type CoordMap = fn(u32, u32, u32, u32) -> (u32, u32);

/// Display -> stored coordinate map and stored dimensions for EXIF orientation
/// `n`, written out from the EXIF definition (independent of the image crate).
fn stored_dims_and_map(n: u8, w: u32, h: u32) -> (u32, u32, CoordMap) {
    match n {
        1 => (w, h, |x, y, _w, _h| (x, y)),
        2 => (w, h, |x, y, w, _h| (w - 1 - x, y)),
        3 => (w, h, |x, y, w, h| (w - 1 - x, h - 1 - y)),
        4 => (w, h, |x, y, _w, h| (x, h - 1 - y)),
        5 => (h, w, |x, y, _w, _h| (y, x)),
        6 => (h, w, |x, y, w, _h| (y, w - 1 - x)),
        7 => (h, w, |x, y, w, h| (h - 1 - y, w - 1 - x)),
        8 => (h, w, |x, y, _w, h| (h - 1 - y, x)),
        other => panic!("orientation out of range: {other}"),
    }
}

/// Minimal little-endian TIFF EXIF chunk with a single orientation entry.
fn exif_orientation_chunk(n: u16) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&[0x49, 0x49, 42, 0]);
    v.extend_from_slice(&8u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&0x0112u16.to_le_bytes());
    v.extend_from_slice(&3u16.to_le_bytes());
    v.extend_from_slice(&1u32.to_le_bytes());
    v.extend_from_slice(&n.to_le_bytes());
    v.extend_from_slice(&0u16.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v
}

/// Write one orientation fixture PNG to `dir` and return its path.
fn write_fixture(dir: &Path, n: u8, w: u32, h: u32) -> PathBuf {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder};

    let display = canonical_display(w, h);
    let (sw, sh, map) = stored_dims_and_map(n, w, h);
    let mut stored = vec![0u8; (sw * sh * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = map(x, y, w, h);
            let si = ((sy * sw + sx) * 4) as usize;
            stored[si..si + 4].copy_from_slice(&display[(y * w + x) as usize]);
        }
    }
    let mut buf = Vec::new();
    let mut enc = PngEncoder::new(&mut buf);
    enc.set_exif_metadata(exif_orientation_chunk(n as u16))
        .unwrap();
    enc.write_image(&stored, sw, sh, ExtendedColorType::Rgba8)
        .unwrap();
    let path = dir.join(format!("orient_{n}.png"));
    std::fs::write(&path, buf).unwrap();
    path
}

#[test]
fn thumbnails_are_correctly_oriented_for_all_eight_values() {
    let dir = tmp_dir("orient");
    // 3x5 scene, box edge 16 so fit_box never scales (both sides <= 16): the
    // thumbnail keeps full resolution and exact pixels.
    let (w, h) = (3u32, 5u32);
    let box_edge = 16u32;
    let expected = canonical_display(w, h);

    for n in 1u8..=8 {
        let path = write_fixture(dir.as_path(), n, w, h);
        let thumb = fotella_thumb::generate(&path, box_edge).unwrap();

        // Dimensions must be display-order even though 5..=8 store transposed.
        assert_eq!(
            (thumb.width, thumb.height),
            (w, h),
            "orientation {n}: thumbnail dimensions must be display-order"
        );

        // Decode the thumbnail PNG back. It carries no EXIF tag, so this returns
        // exactly the pixels the pipeline produced, in display order.
        let back = fotella_image::decode_bytes(&thumb.png, "thumb.png").unwrap();
        assert_eq!((back.width, back.height), (w, h));

        let got: Vec<[u8; 4]> = back.rgba.as_chunks::<4>().0.to_vec();
        assert_eq!(
            got, expected,
            "orientation {n}: thumbnail pixels not in display order"
        );
        // Explicit corner pixel assertion the task calls for: display (0,0).
        assert_eq!(
            &back.rgba[0..4],
            &expected[0][..],
            "orientation {n}: thumbnail top-left corner wrong"
        );
    }

    std::fs::remove_dir_all(dir.as_path()).ok();
}
