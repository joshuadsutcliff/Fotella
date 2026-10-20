//! Ignored bench: what a 1000-photo folder costs the grid when every
//! thumbnail also loads its edit stack from the folder's one `.picasa.ini`.
//!
//! `cargo test -p fotella-app --release -- --ignored --nocapture thumb_bench`

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fotella_catalog::PicasaIni;
use fotella_core::PerformanceSettings;
use fotella_edit::{EditStack, Op};
use fotella_ui::edit::EditStore;
use fotella_ui::loader::{Loaded, Pipeline};
use iced::futures::channel::mpsc;

use crate::edits::SidecarEdits;
use crate::thumbs::ThumbLoader;

const PHOTOS: usize = 1000;
const WORKERS: usize = 9;
const EDGE: u32 = 128;

fn folder() -> (PathBuf, Vec<PathBuf>) {
    let dir = std::env::temp_dir().join(format!("gf-thumb-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut ini = PicasaIni::parse("");
    let mut paths = Vec::new();
    for i in 0..PHOTOS {
        let name = format!("p{i:04}.jpg");
        let img = image::RgbImage::from_fn(200, 150, |x, y| {
            image::Rgb([(x + i as u32) as u8, y as u8, (x ^ y) as u8])
        });
        img.save(dir.join(&name)).unwrap();
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.5)).unwrap();
        fotella_edit::write_stack(&mut ini, &name, &stack);
        paths.push(dir.join(&name));
    }
    // Picasa's own keys beside the edit stacks.
    let mut text = String::new();
    for i in 0..PHOTOS {
        text.push_str(&format!("[p{i:04}.jpg]\r\nstar=yes\r\n"));
    }
    text.push_str(&ini.to_string_lossless());
    std::fs::write(dir.join(".picasa.ini"), text).unwrap();
    (dir, paths)
}

fn through_pipeline(
    paths: &Arc<[PathBuf]>,
    loader: &Arc<ThumbLoader>,
    edits: &Arc<SidecarEdits>,
) -> Duration {
    let (tx, mut rx) = mpsc::unbounded();
    let t = Instant::now();
    let pipeline = Pipeline::new(
        paths.clone(),
        loader.clone(),
        Some(edits.clone() as Arc<dyn EditStore>),
        EDGE,
        WORKERS,
        tx,
    );
    let all: Vec<usize> = (0..PHOTOS).collect();
    pipeline.request(&all, 0..PHOTOS);
    let mut loaded = 0;
    while loaded < PHOTOS {
        match rx.try_recv() {
            Ok(Loaded::Done(_, r)) => {
                r.unwrap();
                loaded += 1;
            }
            Ok(Loaded::Skipped(_)) => panic!("skipped"),
            Err(mpsc::TryRecvError::Empty) => std::thread::sleep(Duration::from_micros(200)),
            Err(mpsc::TryRecvError::Closed) => panic!("channel closed"),
        }
        assert!(t.elapsed() < Duration::from_secs(300), "timed out");
    }
    t.elapsed()
}

#[test]
#[ignore = "bench"]
fn thumb_bench() {
    let (dir, paths) = folder();
    let paths: Arc<[PathBuf]> = paths.into();

    let edits = Arc::new(SidecarEdits::new());
    let t = Instant::now();
    for p in paths.iter() {
        assert!(!edits.load(p).unwrap().is_empty());
    }
    println!(
        "BENCH (1) {PHOTOS} serial loads: {:.1} ms, parses {}",
        t.elapsed().as_secs_f64() * 1e3,
        edits.parses()
    );

    let edits = Arc::new(SidecarEdits::new());
    let cache = dir.join("thumbs");
    std::fs::create_dir_all(&cache).unwrap();
    let loader =
        Arc::new(ThumbLoader::open(&cache, EDGE, &PerformanceSettings::default()).unwrap());
    for run in ["cold", "warm"] {
        let d = through_pipeline(&paths, &loader, &edits);
        loader.finish().unwrap();
        println!(
            "BENCH (2) {PHOTOS} thumbnails, {WORKERS} workers, {run} thumb cache: {:.1} ms, parses so far {}",
            d.as_secs_f64() * 1e3,
            edits.parses()
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
