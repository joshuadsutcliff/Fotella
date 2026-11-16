//! Increment 7: the tiled float render path, its lease schedule, and the
//! executor that carries out an accepted plan.
//!
//! - `render_tiled` gives the same pixels as the contiguous v2 path on frames
//!   that span several tiles with partial tiles on the right and bottom.
//! - The planner's peak-live schedule equals the governor's measured peak for
//!   every operation, the full stack and its streamed export.
//! - The 512 MiB sharpen case is pinned at planning time.
//! - `execute_plan` performs each selected step: eviction before the first
//!   lease, serialization for the whole job, the plan's proxy size and tile
//!   geometry, and a typed refusal before allocation when the budget is short.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use fotella_core::{
    MemoryError, MemoryGovernor, MemoryLease, PixelPath, PressureRelief, PressureStep,
};
use fotella_edit::{
    execute_plan, neutral_balance_from_sample, plan_float_work, render_linear_diagnostic,
    render_tiled, tiled_cost, CropRect, EditError, ExportShape, ExportTarget, FilmGrain,
    FilteredBw, Flip, FloatStack, FloatWork, FocalBw, Frame, Glow, GraduatedTint, Levels, Op,
    OpKind, Output, Patch, RedEye, RetouchStack, Rotate, SoftFocus, StackRecord, TextBox,
    TileGeometry, Tint, Vignette,
};
use fotella_export::{export_linear, export_tiled, ExportFormat, MetadataPolicy};
use fotella_image::tiled::{FnTileSource, TileSource, TiledImage, TiledImageError};
use fotella_image::{LinearImage, SourceColour};

const SOURCE_ID: u64 = 0xF07E_11A6_0000_0007;

/// Every op variant with a non-identity value, in `OpKind::ALL` order.
fn every_op() -> Vec<Op> {
    vec![
        Op::Rotate(Rotate::Cw90),
        Op::Flip(Flip { h: true, v: false }),
        Op::Crop(CropRect {
            x: 0.09375,
            y: 0.125,
            w: 0.8125,
            h: 0.75,
        }),
        Op::Straighten(4.25),
        Op::RedEye(RedEye::new(0.85, &[[0.64, 0.23, 0.14, 0.22]]).unwrap()),
        Op::Retouch(
            RetouchStack::from_patches(vec![Patch::new(
                [0.67, 0.65],
                [0.28, 0.65],
                0.075,
                0.55,
                0.9,
            )
            .unwrap()])
            .unwrap(),
        ),
        Op::Levels(Levels::new(0.07, 0.91).unwrap()),
        Op::Exposure(0.65),
        Op::Contrast(1.28),
        Op::FillLight(0.31),
        Op::Highlights(-0.24),
        Op::Shadows(0.27),
        Op::WhiteBalance(24.0),
        Op::ColorTemperature(-0.22),
        Op::NeutralBalance(neutral_balance_from_sample([176, 121, 84])),
        Op::Saturation(1.36),
        Op::Sharpen(0.82),
        Op::FilteredBw(FilteredBw::new([220, 156, 86], 0.74).unwrap()),
        Op::FocalBw(FocalBw::new(0.68, 0.28, 0.66, 0.43, 0.57).unwrap()),
        Op::GraduatedTint(GraduatedTint::new([82, 138, 212], 0.47, 0.38, 0.54, 0.46).unwrap()),
        Op::Sepia(0.43),
        Op::Warmify(0.57),
        Op::Tint(Tint::new([196, 92, 144], 0.36).unwrap()),
        Op::SoftFocus(SoftFocus::new(0.42, 0.31, 0.62, 0.56, 0.48).unwrap()),
        Op::Glow(Glow::new(0.38, 0.44).unwrap()),
        Op::FilmGrain(FilmGrain::new(0.34, 0x6A09_E667_F3BC_C909).unwrap()),
        Op::Invert(0.64),
        Op::Posterize(6),
        Op::Pixelate(0.03),
        Op::Vignette(Vignette::new(0.72, 0.33, [20, 10, 40]).unwrap()),
        Op::Border(Frame::new(0.04, 0.02, 0.0, [12, 34, 56], [210, 190, 170]).unwrap()),
        Op::Polaroid(Frame::new(0.05, 0.02, 0.0, [250, 245, 240], [40, 60, 80]).unwrap()),
        Op::DropShadow(Frame::new(0.08, 0.03, 45.0, [10, 10, 20], [240, 235, 230]).unwrap()),
        Op::MuseumMatte(Frame::new(0.07, 0.02, 0.0, [90, 60, 30], [230, 220, 200]).unwrap()),
        Op::Cinemascope(0.8),
        Op::Infrared(0.7),
        Op::HeatMap(0.6),
        Op::DuoTone(0.5),
        Op::PencilSketch(0.9),
        Op::Neon(0.8),
        Op::ComicBook(0.7),
        Op::Lomo(0.9),
        Op::Holga(0.8),
        Op::Hdr(0.7),
        Op::Orton(0.6),
        Op::Sixties(0.5),
        Op::CrossProcess(0.4),
        Op::Boost(0.9),
        Op::Soften(0.8),
        Op::FocalZoom(0.7),
        Op::Text(
            TextBox::new("v2", "Andale Mono")
                .and_then(|t| t.with_position(0.5, 0.5))
                .and_then(|t| t.with_size(20.0))
                .and_then(|t| t.with_outline(0xFF00_0000))
                .and_then(|t| t.with_outline_width(0.05))
                .unwrap(),
        ),
    ]
}

/// Every single-op case plus the full stack.
fn cases() -> Vec<(String, StackRecord)> {
    let ops = every_op();
    assert_eq!(ops.iter().map(Op::kind).collect::<Vec<_>>(), OpKind::ALL);
    let mut cases: Vec<(String, Vec<Op>)> = ops
        .iter()
        .map(|op| (op.kind().key().to_string(), vec![op.clone()]))
        .collect();
    cases.push(("full stack".to_string(), ops));
    cases
        .into_iter()
        .map(|(label, ops)| (label, StackRecord::V2(FloatStack::from_ops(ops).unwrap())))
        .collect()
}

/// A 61 x 43 source with gradients, a red disc for red-eye and a dark spot for
/// retouch, and partial alpha in one corner.
fn small_source() -> LinearImage {
    let (w, h) = (61u32, 43u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut rgb = [
                ((x * 37 + y * 11 + (x ^ y) * 3) & 255) as u8,
                ((x * 7 + y * 29 + (x.wrapping_mul(y)) % 31) & 255) as u8,
                ((x * 19 + y * 13 + (x ^ (y * 3)) * 5) & 255) as u8,
            ];
            let (ex, ey) = (x as i32 - 43, y as i32 - 14);
            if ex * ex + ey * ey <= 9 {
                rgb = [230, 28, 35];
            }
            let alpha = if x < 5 && y < 5 {
                ((x + y + 1) * 23).min(255) as u8
            } else {
                255
            };
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
        }
    }
    LinearImage::from_srgb8(w, h, &rgba).unwrap()
}

/// The small source as a tile source.
fn source_of(image: &LinearImage) -> FnTileSource<impl FnMut(u32, u32) -> [f32; 4] + '_> {
    let w = image.width();
    FnTileSource::new(w, image.height(), move |x, y| {
        image.pixels()[(y * w + x) as usize]
    })
}

fn assert_close(label: &str, got: &LinearImage, want: &LinearImage) {
    assert_eq!(
        (got.width(), got.height()),
        (want.width(), want.height()),
        "{label}: size"
    );
    for (i, (g, w)) in got.pixels().iter().zip(want.pixels()).enumerate() {
        for c in 0..4 {
            let diff = (g[c] - w[c]).abs();
            let limit = 1e-6f32.max(1e-5 * g[c].abs().max(w[c].abs()));
            assert!(
                diff <= limit,
                "{label}: pixel {i} channel {c}: tiled {} vs contiguous {} (diff {diff})",
                g[c],
                w[c]
            );
        }
    }
}

fn assert_settled(label: &str, governor: &MemoryGovernor) {
    let s = governor.snapshot();
    assert_eq!(s.active_bytes, 0, "{label}: bytes outstanding");
    assert_eq!(
        s.granted_bytes, s.returned_bytes,
        "{label}: granted != returned"
    );
    assert_eq!(s.active_leases, 0, "{label}: leases outstanding");
}

/// A directory of its own for files a test writes.
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "fotella-inc7-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn render_tiled_matches_the_contiguous_path_for_every_op_and_the_full_stack() {
    // Halo 5 admits the widest pass here: Focal Zoom's reach on this source.
    let source = small_source();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let tiles = TileGeometry { edge: 16, halo: 5 };
    for (label, record) in cases() {
        let want = render_linear_diagnostic(&record, source.clone(), SOURCE_ID).unwrap();
        assert_ne!(want, source, "{label}: a vacuous case proves nothing");
        for spill in [false, true] {
            let tiled = if spill {
                TiledImage::spill_from_linear(&source, 16, 5, &governor).unwrap()
            } else {
                TiledImage::from_linear(&source, 16, 5, &governor).unwrap()
            };
            assert!(tiled.tile_grid().0 > 1 && tiled.tile_grid().1 > 1);
            let out = render_tiled(&record, tiled, SOURCE_ID, &governor, tiles).unwrap();
            assert_eq!(out.is_spilled(), spill, "{label}: storage kind kept");
            let got = out.to_linear_diagnostic().unwrap();
            drop(out);
            assert_close(&format!("{label} (spill {spill})"), &got, &want);
            assert_settled(&label, &governor);
        }
    }
}

/// The schedule the planner admits is the peak the governor measures. Each
/// case builds its spilled source, renders, and streams a PNG on 16-pixel
/// tiles under a fresh governor; the measured peak must equal
/// `tiled_cost(.., 16)` exactly, so no lease is missing from the schedule and
/// none is counted that is not taken.
#[test]
fn tiled_schedule_equals_the_measured_peak_for_every_op_and_the_export() {
    let image = small_source();
    let scratch = Scratch::new("schedule");
    // Under Strip the metadata lease still holds the output profile copies
    // the PNG writer makes, so the shape comes from the export's own figure.
    let shape = ExportShape {
        format: ExportFormat::Png,
        metadata_bytes: fotella_export::metadata_lease_bytes(
            MetadataPolicy::Strip(scratch.0.as_path()),
            ExportFormat::Png,
        )
        .unwrap(),
    };
    for (label, record) in cases() {
        let source = source_of(&image);
        let work = FloatWork {
            record: &record,
            source: &source,
            retained_bytes: 0,
            interactive: false,
            export: Some(shape),
            available_temporary_bytes: u64::MAX,
        };
        let planned = tiled_cost(&work, 16).unwrap().unwrap();
        let governor = MemoryGovernor::new(64 << 20).unwrap();
        let mut source = source_of(&image);
        let frame = TiledImage::from_source(&mut source, 16, 5, true, &governor).unwrap();
        let tiles = TileGeometry { edge: 16, halo: 5 };
        let out = render_tiled(&record, frame, SOURCE_ID, &governor, tiles).unwrap();
        let path = scratch.0.join(format!("{}.png", label.replace(' ', "-")));
        export_tiled(
            &out,
            &SourceColour::AssumedSrgb,
            ExportFormat::Png,
            &path,
            MetadataPolicy::Strip(&path),
            &governor,
        )
        .unwrap();
        drop(out);
        let measured = governor.snapshot().peak_bytes;
        assert_eq!(
            measured, planned.peak_bytes,
            "{label}: measured peak {measured}, planned {}",
            planned.peak_bytes
        );
        assert_settled(&label, &governor);
    }
}

/// The verifier's 512 MiB case: 10000 x 10000, exposure then sharpen,
/// streamed to PNG. On the default 2560 edge the schedule is the 577,003,584
/// bytes the verifier added up by hand, which does not fit 512 MiB, so the
/// planner moves to the 2048 edge. With no edge fitting, planning returns the
/// typed budget error. Nothing here allocates pixels.
#[test]
fn sharpen_at_512_mib_selects_a_smaller_edge_at_planning_time() {
    let record =
        StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.3), Op::Sharpen(0.8)]).unwrap());
    let source = FnTileSource::new(10_000, 10_000, |_, _| [0.5, 0.5, 0.5, 1.0]);
    let work = FloatWork {
        record: &record,
        source: &source,
        retained_bytes: 0,
        interactive: false,
        export: Some(ExportShape {
            format: ExportFormat::Png,
            metadata_bytes: 0,
        }),
        available_temporary_bytes: u64::MAX,
    };
    let default_edge = tiled_cost(&work, 2560).unwrap().unwrap();
    println!("512 MiB case: schedule on the 2560 edge {default_edge:?}");
    assert_eq!(default_edge.peak_bytes, 577_003_584);
    assert_eq!(default_edge.halo, 1);

    let mib_512 = MemoryGovernor::new(512 << 20).unwrap();
    let plan = plan_float_work(&work, &mib_512).unwrap();
    println!("512 MiB case: plan {plan:?}");
    assert_eq!(
        plan.path,
        PixelPath::Tiled {
            edge: 2048,
            halo: 1
        }
    );
    assert_eq!(plan.peak_bytes, 369_328_192);
    assert!(plan.peak_bytes <= 512 << 20);
    assert!(plan
        .steps
        .contains(&PressureStep::StreamFullResolutionExport));

    let gib = MemoryGovernor::new(1 << 30).unwrap();
    let plan = plan_float_work(&work, &gib).unwrap();
    println!("1 GiB case: plan {plan:?}");
    assert_eq!(
        plan.path,
        PixelPath::Tiled {
            edge: 2560,
            halo: 1
        }
    );
    assert_eq!(plan.peak_bytes, 577_003_584);

    let tiny = MemoryGovernor::new(1 << 20).unwrap();
    let refused = plan_float_work(&work, &tiny);
    println!("1 MiB case: {refused:?}");
    let smallest = tiled_cost(&work, 128).unwrap().unwrap().peak_bytes;
    assert_eq!(
        refused.unwrap_err(),
        EditError::Memory(MemoryError::BudgetExceeded {
            requested_bytes: smallest,
            active_bytes: 0,
            budget_bytes: 1 << 20,
        })
    );
}

/// A tile frame whose geometry is not the plan's is refused.
#[test]
fn render_tiled_refuses_a_frame_the_plan_did_not_describe() {
    let source = small_source();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let record = StackRecord::V2(FloatStack::from_ops([Op::Sharpen(0.5)]).unwrap());
    let frame = TiledImage::spill_from_linear(&source, 16, 3, &governor).unwrap();
    let err = render_tiled(
        &record,
        frame,
        SOURCE_ID,
        &governor,
        TileGeometry { edge: 16, halo: 1 },
    )
    .unwrap_err();
    assert!(matches!(err, EditError::PlanMismatch(_)), "{err:?}");
    assert_settled("mismatch", &governor);
}

/// A resident cache that gives its lease back when the governor asks.
struct ThumbCacheStub(Mutex<Option<MemoryLease>>);

impl PressureRelief for ThumbCacheStub {
    fn relieve(&self) -> u64 {
        self.0.lock().unwrap().take().map_or(0, |lease| {
            let bytes = lease.bytes();
            drop(lease);
            bytes
        })
    }
}

/// A source that records whether other decode or render jobs were locked out
/// while it was read.
type PixelFn<'a> = Box<dyn FnMut(u32, u32) -> [f32; 4] + 'a>;

struct WatchedSource<'a> {
    inner: FnTileSource<PixelFn<'a>>,
    governor: &'a MemoryGovernor,
    excluded: &'a AtomicBool,
}

impl TileSource for WatchedSource<'_> {
    fn dimensions(&self) -> (u32, u32) {
        self.inner.dimensions()
    }
    fn scratch_bytes(&self, edge: u32) -> Result<u64, TiledImageError> {
        self.inner.scratch_bytes(edge)
    }
    fn fill_tile(
        &mut self,
        edge: u32,
        tx: u32,
        ty: u32,
        iw: usize,
        ih: usize,
        tile: &mut [[f32; 4]],
    ) -> Result<(), TiledImageError> {
        if self.governor.try_shared_job().is_none() {
            self.excluded.store(true, Ordering::SeqCst);
        }
        self.inner.fill_tile(edge, tx, ty, iw, ih, tile)
    }
}

fn watched<'a>(
    image: &'a LinearImage,
    governor: &'a MemoryGovernor,
    excluded: &'a AtomicBool,
) -> WatchedSource<'a> {
    let w = image.width();
    WatchedSource {
        inner: FnTileSource::new(
            w,
            image.height(),
            Box::new(move |x, y| image.pixels()[(y * w + x) as usize]),
        ),
        governor,
        excluded,
    }
}

/// The contiguous path renders and exports the same bytes as the unleased
/// contiguous oracle, inside the plan's peak, and without serializing.
#[test]
fn executor_contiguous_path_matches_the_oracle_and_its_schedule() {
    let image = small_source();
    let scratch = Scratch::new("contiguous");
    let record = StackRecord::V2(FloatStack::from_ops(every_op()).unwrap());
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let out = scratch.0.join("executed.png");
    let target = ExportTarget {
        format: ExportFormat::Png,
        path: &out,
        source_colour: &SourceColour::AssumedSrgb,
        metadata: MetadataPolicy::Strip(&out),
    };
    let excluded = AtomicBool::new(false);
    let mut source = watched(&image, &governor, &excluded);
    let work = FloatWork {
        record: &record,
        source: &source,
        retained_bytes: 0,
        interactive: false,
        export: Some(target.shape().unwrap()),
        available_temporary_bytes: u64::MAX,
    };
    let plan = plan_float_work(&work, &governor).unwrap();
    assert_eq!(plan.path, PixelPath::Contiguous);
    let done = execute_plan(
        &record,
        &plan,
        &mut source,
        SOURCE_ID,
        &governor,
        Some(target),
    )
    .unwrap();
    assert!(matches!(done.output, Output::Exported(_)));
    assert!(done.performed.is_empty());
    assert!(
        !excluded.load(Ordering::SeqCst),
        "an unpressured job must not serialize"
    );
    assert_eq!(governor.snapshot().peak_bytes, plan.peak_bytes);
    assert_settled("contiguous", &governor);

    let oracle = scratch.0.join("oracle.png");
    let rendered = render_linear_diagnostic(&record, image.clone(), SOURCE_ID).unwrap();
    let oracle_governor = MemoryGovernor::new(64 << 20).unwrap();
    export_linear(
        &rendered,
        &SourceColour::AssumedSrgb,
        ExportFormat::Png,
        &oracle,
        MetadataPolicy::Strip(&oracle),
        &oracle_governor,
    )
    .unwrap();
    assert!(
        std::fs::read(&out).unwrap() == std::fs::read(&oracle).unwrap(),
        "executed contiguous export differs from the oracle"
    );
}

/// Under pressure the executor evicts first, holds the job lock exclusively,
/// builds the source on the plan's tile geometry and streams the export. The
/// budget leaves room only once the cache's lease is gone, so the run passes
/// only because eviction ran before the first acquisition.
#[test]
fn executor_tiled_path_evicts_serializes_and_uses_the_plan_geometry() {
    // Large enough that contiguous sharpen scratch outweighs a few tiles.
    let (w, h) = (900u32, 700u32);
    let pixels: Vec<[f32; 4]> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            [
                (x % 97) as f32 / 97.0,
                (y % 61) as f32 / 61.0,
                ((x ^ y) % 31) as f32 / 31.0,
                1.0,
            ]
        })
        .collect();
    let image = LinearImage::from_linear_rgba(w, h, pixels).unwrap();
    let scratch = Scratch::new("tiled");
    let record = StackRecord::V2(FloatStack::from_ops(every_op()).unwrap());
    let out = scratch.0.join("executed.png");
    let target = ExportTarget {
        format: ExportFormat::Png,
        path: &out,
        source_colour: &SourceColour::AssumedSrgb,
        metadata: MetadataPolicy::Strip(&out),
    };
    // Size a budget from the 128 edge's schedule: too small for the
    // contiguous job, enough for tiles once the cache is evicted.
    let probe = source_of(&image);
    let work = FloatWork {
        record: &record,
        source: &probe,
        retained_bytes: 0,
        interactive: false,
        export: Some(target.shape().unwrap()),
        available_temporary_bytes: u64::MAX,
    };
    let peak = tiled_cost(&work, 128).unwrap().unwrap().peak_bytes;
    let budget = peak + peak / 16;
    let governor = MemoryGovernor::new(budget).unwrap();
    let plan = plan_float_work(&work, &governor).unwrap();
    println!("pressured plan: {plan:?}");
    let Some(TileGeometry { edge, halo }) = TileGeometry::of(&plan) else {
        panic!("expected tiles, got {plan:?}");
    };
    // The largest candidate edge whose schedule fits the budget.
    let expected = fotella_image::tiled::TILE_EDGE_CANDIDATES
        .into_iter()
        .find(|&e| {
            tiled_cost(&work, e)
                .unwrap()
                .is_some_and(|c| c.peak_bytes <= budget)
        })
        .unwrap();
    assert_eq!(edge, expected);

    let cache: Arc<dyn PressureRelief> = Arc::new(ThumbCacheStub(Mutex::new(Some(
        governor.try_acquire_thumbnail(budget / 8).unwrap(),
    ))));
    governor.register_relief(&cache);
    let excluded = AtomicBool::new(false);
    let mut source = watched(&image, &governor, &excluded);
    let done = execute_plan(
        &record,
        &plan,
        &mut source,
        SOURCE_ID,
        &governor,
        Some(target),
    )
    .unwrap();
    assert_eq!(done.relieved_bytes, budget / 8);
    assert_eq!(
        done.performed,
        vec![
            PressureStep::EvictDecodedPreviewsAndResidentThumbnails,
            PressureStep::SerializeDecodeAndRender,
            PressureStep::UseTiles { edge, halo },
            plan.steps[3].clone(),
            PressureStep::StreamFullResolutionExport,
        ]
    );
    assert!(
        excluded.load(Ordering::SeqCst),
        "the serialized job must lock others out"
    );
    assert_eq!(governor.snapshot().peak_bytes, plan.peak_bytes);
    assert_settled("tiled", &governor);
    drop(cache);

    // Without anything to evict, the same plan is refused before allocation.
    let governor = MemoryGovernor::new(budget).unwrap();
    let _held = governor.try_acquire_thumbnail(budget / 8).unwrap();
    let mut source = source_of(&image);
    let out2 = scratch.0.join("refused.png");
    let target = ExportTarget {
        path: &out2,
        ..target
    };
    let err = execute_plan(
        &record,
        &plan,
        &mut source,
        SOURCE_ID,
        &governor,
        Some(target),
    )
    .unwrap_err();
    assert!(
        matches!(err, EditError::Memory(MemoryError::BudgetExceeded { .. })),
        "{err:?}"
    );
    assert_eq!(
        governor.snapshot().peak_bytes,
        budget / 8,
        "nothing was allocated"
    );
    assert!(!out2.exists());
}

/// An interactive plan under pressure renders the proxy at the plan's size,
/// inside the plan's peak.
#[test]
fn executor_proxy_path_renders_at_the_plan_size() {
    let image = small_source();
    let record = StackRecord::V2(FloatStack::from_ops(every_op()).unwrap());
    let probe = source_of(&image);
    let work = FloatWork {
        record: &record,
        source: &probe,
        retained_bytes: 0,
        interactive: true,
        export: None,
        available_temporary_bytes: u64::MAX,
    };
    // A budget the full frame misses and a half-size proxy fits.
    let roomy = MemoryGovernor::new(1 << 30).unwrap();
    let full = plan_float_work(&work, &roomy).unwrap().peak_bytes;
    let governor = MemoryGovernor::new(full - 1).unwrap();
    let plan = plan_float_work(&work, &governor).unwrap();
    println!("proxy plan: {plan:?}, label {:?}", plan.preview_label());
    let PixelPath::Proxy { width, height } = plan.path else {
        panic!("expected a proxy, got {plan:?}");
    };
    let mut source = source_of(&image);
    let done = execute_plan(&record, &plan, &mut source, SOURCE_ID, &governor, None).unwrap();
    let Output::Image(proxy) = done.output else {
        panic!("expected an image");
    };
    // The stack turns the frame a quarter and crops it.
    let want = render_linear_diagnostic(
        &record,
        LinearImage::from_linear_rgba(
            width,
            height,
            vec![[0.5, 0.5, 0.5, 1.0]; (width * height) as usize],
        )
        .unwrap(),
        SOURCE_ID,
    )
    .unwrap();
    assert_eq!(
        (proxy.image().width(), proxy.image().height()),
        (want.width(), want.height())
    );
    assert!(done
        .performed
        .contains(&PressureStep::LowerInteractiveProxy { width, height }));
    assert!(governor.snapshot().peak_bytes <= plan.peak_bytes);
    drop(proxy);
    assert_settled("proxy", &governor);
}

/// Render version 5 Soft Focus (the Picasa-parity kernel): the tiled render
/// writes the same pixels as the contiguous one, and its planned schedule is
/// the governor's measured peak, as for every v2 op above.
#[test]
fn parity_soft_focus_tiled_matches_contiguous_and_its_schedule() {
    let source = small_source();
    let stack = fotella_edit::EditStack::from_ops([Op::SoftFocus(
        SoftFocus::new(0.9, 0.1, 0.3, 0.45, 0.55).unwrap(),
    )])
    .unwrap()
    .with_parity(true);
    let record =
        fotella_edit::promote_v1_to_final_crop(&stack, source.width(), source.height()).unwrap();
    assert_eq!(record.render_version(), fotella_edit::RenderVersion::V5);
    let want = render_linear_diagnostic(&record, source.clone(), SOURCE_ID).unwrap();
    assert_ne!(want, source);
    let tiles = TileGeometry { edge: 16, halo: 5 };
    for spill in [false, true] {
        let governor = MemoryGovernor::new(64 << 20).unwrap();
        let tiled = if spill {
            TiledImage::spill_from_linear(&source, 16, 5, &governor).unwrap()
        } else {
            TiledImage::from_linear(&source, 16, 5, &governor).unwrap()
        };
        let out = render_tiled(&record, tiled, SOURCE_ID, &governor, tiles).unwrap();
        assert_eq!(out.to_linear_diagnostic().unwrap(), want, "spill {spill}");
        drop(out);
        assert_settled("parity soft focus", &governor);
    }
    let scratch = Scratch::new("parity-sf");
    let shape = ExportShape {
        format: ExportFormat::Png,
        metadata_bytes: fotella_export::metadata_lease_bytes(
            MetadataPolicy::Strip(scratch.0.as_path()),
            ExportFormat::Png,
        )
        .unwrap(),
    };
    let src = source_of(&source);
    let work = FloatWork {
        record: &record,
        source: &src,
        retained_bytes: 0,
        interactive: false,
        export: Some(shape),
        available_temporary_bytes: u64::MAX,
    };
    let planned = tiled_cost(&work, 16).unwrap().unwrap();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let mut src = source_of(&source);
    let frame = TiledImage::from_source(&mut src, 16, 5, true, &governor).unwrap();
    let out = render_tiled(&record, frame, SOURCE_ID, &governor, tiles).unwrap();
    let path = scratch.0.join("parity-sf.png");
    export_tiled(
        &out,
        &SourceColour::AssumedSrgb,
        ExportFormat::Png,
        &path,
        MetadataPolicy::Strip(&path),
        &governor,
    )
    .unwrap();
    drop(out);
    assert_eq!(governor.snapshot().peak_bytes, planned.peak_bytes);
}
