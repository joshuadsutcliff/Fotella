//! Q11 thumbnail falsifiers through the application's real loader pipeline.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::raw::RawSources;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_edit::{EditStack, FinalCropStack, FloatStack, Op, StackRecord};
use fotella_ui::edit::EditStore;
use fotella_ui::loader::{Decoded, Loaded, Loader, Pipeline};
use iced::futures::{channel::mpsc, executor, StreamExt};

#[path = "../../fotella-edit/tests/support/non_flat.rs"]
mod non_flat;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;
const EDGE: u32 = 256;

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default settings provide a governor")
}

fn tempdir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "fotella-p4-i3-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path.canonicalize().unwrap()
}

fn fixture_rgba() -> Vec<u8> {
    let mut rgba = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            rgba.extend_from_slice(&[
                (24 + x * 3) as u8,
                (32 + y * 4) as u8,
                (48 + (x + y) * 2) as u8,
                255,
            ]);
        }
    }
    rgba
}

fn photo(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    image::RgbaImage::from_raw(WIDTH, HEIGHT, fixture_rgba())
        .unwrap()
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

fn thumbnail_loader(dir: &Path, governor: MemoryGovernor) -> Arc<ThumbLoader> {
    Arc::new(ThumbLoader::open_with_governor(dir, EDGE, governor).unwrap())
}

fn pipeline(
    path: &Path,
    loader: Arc<dyn Loader>,
    edits: Arc<dyn EditStore>,
    governor: Option<MemoryGovernor>,
) -> (Pipeline, mpsc::UnboundedReceiver<Loaded>) {
    let (tx, rx) = mpsc::unbounded();
    let pipeline = Pipeline::new(
        Arc::from([path.to_path_buf()]),
        loader,
        Some(edits),
        EDGE,
        1,
        governor,
        tx,
    );
    (pipeline, rx)
}

fn request(pipeline: &Pipeline, rx: &mut mpsc::UnboundedReceiver<Loaded>) -> Decoded {
    pipeline.request(&[0], 0..1);
    match executor::block_on(rx.next()).expect("pipeline result channel closed") {
        Loaded::Done(0, Ok(decoded)) => decoded,
        other => panic!("unexpected pipeline result: {other:?}"),
    }
}

fn expected_over(record: &StackRecord, path: &Path, base: &[u8]) -> Vec<u8> {
    match fotella_edit::render(
        record,
        WIDTH,
        HEIGHT,
        base,
        fotella_edit::source_fingerprint(path).unwrap_or(0),
    )
    .unwrap()
    {
        fotella_edit::Rendered::Byte { rgba, .. } => rgba,
        fotella_edit::Rendered::Float(image) => image.to_srgb8(),
    }
}

fn expected(record: &StackRecord, path: &Path) -> Vec<u8> {
    expected_over(record, path, &fixture_rgba())
}

fn passes(actual: &[u8], expected: &[u8]) -> bool {
    let mut max = 0u8;
    let mut sum = 0u64;
    let mut count = 0u64;
    for (a, b) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0.iter())
    {
        for (a, b) in a.iter().zip(b.iter()).take(3) {
            let delta = a.abs_diff(*b);
            max = max.max(delta);
            sum += u64::from(delta);
            count += 1;
        }
    }
    max <= 1 && sum as f64 / count as f64 <= 0.02
}

fn pixel_oracle(actual: &[u8], wanted: &[u8]) {
    non_flat::assert_non_flat(wanted, WIDTH, HEIGHT, 0.02);
    non_flat::assert_shift_fails(wanted, WIDTH, HEIGHT, passes);
    assert!(
        passes(actual, wanted),
        "thumbnail differs from fotella_edit::render"
    );
}

fn record(version: u8) -> StackRecord {
    let ops = [Op::Exposure(0.7), Op::Contrast(0.35)];
    match version {
        1 => StackRecord::V1(EditStack::from_ops(ops).unwrap()),
        2 => StackRecord::V2(FloatStack::from_ops(ops).unwrap()),
        3 => StackRecord::V3(FinalCropStack::from_ops(ops).unwrap()),
        _ => unreachable!(),
    }
}

#[test]
fn thumbnails_match_render_for_v1_v2_and_v3_non_flat_fixtures() {
    for version in [1, 2, 3] {
        let dir = tempdir(&format!("v{version}"));
        let path = photo(&dir, "gradient.png");
        let gov = governor();
        let store = Arc::new(SidecarEdits::with_governor(gov.clone()));
        let record = record(version);
        store.save_record(&path, &record).unwrap();
        let loader = thumbnail_loader(&dir.join("thumbs"), gov.clone());
        let (pipeline, mut rx) = pipeline(&path, loader, store, Some(gov));
        let actual = request(&pipeline, &mut rx);
        pixel_oracle(&actual.rgba, &expected(&record, &path));
    }
}

#[test]
fn outside_sidecar_write_and_normal_save_each_invalidate_rendered_thumbnail() {
    let dir = tempdir("invalidation");
    let path = photo(&dir, "gradient.png");
    let gov = governor();
    let store = Arc::new(SidecarEdits::with_governor(gov.clone()));
    let first = StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.7)]).unwrap());
    store.save_record(&path, &first).unwrap();
    let loader = thumbnail_loader(&dir.join("thumbs"), gov.clone());
    let (pipeline, mut rx) = pipeline(&path, loader.clone(), store.clone(), Some(gov.clone()));

    let baseline = request(&pipeline, &mut rx);
    pixel_oracle(&baseline.rgba, &expected(&first, &path));

    // Subsequent loads from the same loader hit the JPEG q85 thumbnail cache, so
    // the pipeline renders subsequent edits over that cached base.
    let cached_base = loader.load(&path, EDGE).unwrap().rgba;

    let outside = StackRecord::V2(FloatStack::from_ops([Op::Exposure(-0.6)]).unwrap());
    SidecarEdits::with_governor(gov.clone())
        .save_record(&path, &outside)
        .unwrap();
    let after_outside = request(&pipeline, &mut rx);
    pixel_oracle(
        &after_outside.rgba,
        &expected_over(&outside, &path, &cached_base),
    );
    assert_ne!(
        baseline.rgba, after_outside.rgba,
        "outside write reused stale pixels"
    );

    let saved = StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.2)]).unwrap());
    store.save_record(&path, &saved).unwrap();
    let after_save = request(&pipeline, &mut rx);
    pixel_oracle(
        &after_save.rgba,
        &expected_over(&saved, &path, &cached_base),
    );
    assert_ne!(
        after_outside.rgba, after_save.rgba,
        "save reused stale pixels"
    );
}

#[test]
fn option_b_raw_empty_v3_then_edit_renders_edited_thumbnail_pixels() {
    let dir = tempdir("raw-option-b");
    let path = dir.join("eos20d-raw.cr2");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/eos20d-raw.cr2"),
        &path,
    )
    .unwrap();
    let gov = governor();
    let worker = fotella_app::raw::worker_path();
    assert!(
        worker.is_file(),
        "missing RAW worker at {}",
        worker.display()
    );
    let raw = Arc::new(RawSources::new(worker, gov.clone()));
    let store = SidecarEdits::with_governor(gov.clone()).with_raw(raw.clone());
    assert_eq!(
        store.load_record(&path).unwrap(),
        StackRecord::V3(FinalCropStack::empty_parity()),
        "Option B must first open this copied RAW as empty V3"
    );
    let empty_loader = Arc::new(
        ThumbLoader::open_with_governor(&dir.join("thumbs"), EDGE, gov.clone())
            .unwrap()
            .with_raw(raw.clone()),
    );
    let empty = empty_loader.load(&path, EDGE).unwrap();

    let edited = StackRecord::V3(FinalCropStack::from_ops([Op::Exposure(0.8)]).unwrap());
    store.save_record(&path, &edited).unwrap();
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&dir.join("thumbs"), EDGE, gov.clone())
            .unwrap()
            .with_raw(raw),
    );
    let (pipeline, mut rx) = pipeline(&path, loader, Arc::new(store), Some(gov));
    let actual = request(&pipeline, &mut rx);
    let wanted = match fotella_edit::render(
        &edited,
        empty.width,
        empty.height,
        &empty.rgba,
        fotella_edit::source_fingerprint(&path).unwrap_or(0),
    )
    .unwrap()
    {
        fotella_edit::Rendered::Float(image) => image.to_srgb8(),
        fotella_edit::Rendered::Byte { rgba, .. } => rgba,
    };
    non_flat::assert_non_flat(&wanted, empty.width, empty.height, 0.02);
    non_flat::assert_shift_fails(&wanted, empty.width, empty.height, passes);
    assert_ne!(
        actual.rgba, empty.rgba,
        "edited RAW thumbnail stayed unedited"
    );
    assert_eq!((actual.width, actual.height), (empty.width, empty.height));
    assert_eq!(
        actual.rgba, wanted,
        "RAW thumbnail differs from render output"
    );
}
