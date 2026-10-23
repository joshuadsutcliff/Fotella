//! Throughput and cache-behaviour benchmark for `fotella-thumb`.
//!
//! Usage: `cargo run --release --example bench -- <image-folder> <cache-dir> [box_edge] [workers] [budget_mb]`
//!
//! Run 1 (cold cache) generates every thumbnail off the UI thread and reports
//! images per second. Run 2 (warm cache, fresh handle) reports the cache hit
//! rate, which must be 100 percent for unchanged files. This is the number the
//! iteration 2 brief asks for.

use std::path::PathBuf;
use std::time::Instant;

use fotella_core::{ComputeBackend, PerformanceSettings};
use fotella_thumb::{ThumbCache, ThumbKey, ThumbPool};

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(
        args.next()
            .expect("usage: bench <folder> <cache-dir> [box_edge] [workers] [budget_mb]"),
    );
    let cache_dir = PathBuf::from(
        args.next()
            .expect("usage: bench <folder> <cache-dir> [box_edge] [workers] [budget_mb]"),
    );
    let box_edge: u32 = args.next().map(|s| s.parse().unwrap()).unwrap_or(256);
    let defaults = PerformanceSettings::default();
    let settings = PerformanceSettings {
        backend: ComputeBackend::Auto,
        worker_threads: args
            .next()
            .map(|s| s.parse().unwrap())
            .unwrap_or(defaults.worker_threads),
        memory_budget_mb: args
            .next()
            .map(|s| s.parse().unwrap())
            .unwrap_or(defaults.memory_budget_mb),
    };

    // Enumerate decodable images (JPEG/PNG) directly, so the number reflects
    // files this crate can actually rasterise today.
    let mut sources: Vec<(PathBuf, Option<std::time::SystemTime>)> = Vec::new();
    for entry in walk(&folder) {
        let ext = entry
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if fotella_image::is_decodable_extension(&ext) {
            let mtime = std::fs::metadata(&entry)
                .ok()
                .and_then(|m| m.modified().ok());
            sources.push((entry, mtime));
        }
    }
    println!("decodable images found: {}", sources.len());
    if sources.is_empty() {
        eprintln!("no decodable images in {}", folder.display());
        std::process::exit(1);
    }

    // Fresh cache for a clean cold run.
    let _ = std::fs::remove_dir_all(&cache_dir);

    // ---- Run 1: cold cache ----
    let pool = ThumbPool::from_settings(&settings);
    println!("worker threads: {}", pool.worker_count());
    println!("memory budget: {} MiB", settings.memory_budget_mb);
    let mut cache = ThumbCache::open_with_settings_diagnostic(&cache_dir, &settings).unwrap();

    let t0 = Instant::now();
    let mut outstanding = 0;
    for (path, mtime) in &sources {
        pool.submit_path(path.clone(), *mtime, box_edge).unwrap();
        outstanding += 1;
    }
    let mut ok = 0usize;
    let mut err = 0usize;
    let mut worker_time_ms = 0f64;
    for r in pool.drain(outstanding) {
        match r.outcome {
            Ok(thumb) => {
                cache.insert(r.key, &thumb).unwrap();
                ok += 1;
            }
            Err(e) => {
                err += 1;
                eprintln!("  decode error: {e}");
            }
        }
        worker_time_ms += r.elapsed.as_secs_f64() * 1000.0;
    }
    cache.flush().unwrap();
    let cold_usage = cache.usage();
    let cold = t0.elapsed();
    drop(pool);

    let imgs_per_sec = ok as f64 / cold.as_secs_f64();
    println!("--- COLD RUN ---");
    println!("generated ok: {ok}, errors: {err}");
    println!("wall time: {:.3} s", cold.as_secs_f64());
    println!("throughput: {:.1} images/sec", imgs_per_sec);
    println!(
        "mean per-image decode+scale (worker time): {:.2} ms",
        worker_time_ms / ok.max(1) as f64
    );

    // ---- Run 2: warm cache, fresh handle ----
    let mut cache = ThumbCache::open_with_settings_diagnostic(&cache_dir, &settings).unwrap();
    let t1 = Instant::now();
    let mut hits = 0usize;
    let mut misses = 0usize;
    for (path, mtime) in &sources {
        let key = ThumbKey::new(path, *mtime, box_edge);
        if cache.get(&key).unwrap().is_some() {
            hits += 1;
        } else {
            misses += 1;
        }
    }
    let warm = t1.elapsed();
    println!("--- WARM RUN (rescan) ---");
    println!("entries in cache: {}", cache.len());
    println!("hits: {hits}, misses: {misses}");
    println!(
        "hit rate: {:.1}%",
        100.0 * hits as f64 / (hits + misses).max(1) as f64
    );
    println!("warm lookup wall time: {:.3} s", warm.as_secs_f64());
    println!(
        "warm throughput: {:.0} lookups/sec",
        (hits + misses) as f64 / warm.as_secs_f64()
    );

    // Pack size on disk, to show the packed store is compact.
    if let Ok(m) = std::fs::metadata(cache_dir.join("thumbs.pack")) {
        println!("pack size: {:.1} MiB", m.len() as f64 / (1024.0 * 1024.0));
    }
    println!(
        "cold cache usage: live={:.1} MiB resident={:.1} MiB evictions={}",
        cold_usage.live_pack_bytes as f64 / (1024.0 * 1024.0),
        cold_usage.resident_bytes as f64 / (1024.0 * 1024.0),
        cold_usage.pack_evictions
    );
}

/// Recursive file walk without pulling walkdir into this crate (that lives in
/// fotella-catalog). Depth-first, follows no symlinks.
fn walk(root: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(ft) if ft.is_dir() => stack.push(p),
                Ok(ft) if ft.is_file() => out.push(p),
                _ => {}
            }
        }
    }
    out
}
