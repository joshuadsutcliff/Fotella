use fotella_catalog::LosslessIni;
use fotella_core::{MemoryError, MemoryGovernor};
use fotella_edit::{
    apply, apply_v1_export_governed, intrinsic_source_fingerprint, migrate_final_crop, read_record,
    render, source_fingerprint, source_identity, write_record, CropRect, EditStack, FloatStack,
    FloatWork, Op, Output, RenderVersion, Rendered, StackRecord,
};
use fotella_image::float::geometry;
use fotella_image::linear::LinearImage;

fn fixture() -> (u32, u32, Vec<u8>) {
    let (width, height) = (8, 6);
    let mut rgba: Vec<u8> = (0..width * height * 4).map(|v| (v % 251) as u8).collect();
    // [claude-code 2026-10-31] as_chunks_mut::<4> (clippy::chunks_exact_to_as_chunks)
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    (width, height, rgba)
}

#[test]
fn governed_v1_render_refuses_before_allocation() {
    let (width, height, rgba) = fixture();
    let plan = fotella_edit::render::plan_v1_apply(&EditStack::new(), width, height).unwrap();
    let governor = MemoryGovernor::new(plan.peak_bytes - 1).unwrap();
    let result = apply_v1_export_governed(&EditStack::new(), width, height, &rgba, 7, &governor);
    assert!(matches!(
        result,
        Err(fotella_edit::render::V1RenderError::Refused {
            cause: MemoryError::BudgetExceeded { .. },
            ..
        })
    ));
    assert_eq!(governor.snapshot().active_bytes, 0);
}

#[test]
fn governed_v1_render_matches_frozen_apply() {
    let (width, height, rgba) = fixture();
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.25)).unwrap();
    let expected = apply(&stack, width, height, &rgba, 19);
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    let rendered = apply_v1_export_governed(&stack, width, height, &rgba, 19, &governor).unwrap();
    assert_eq!((rendered.width, rendered.height), (expected.0, expected.1));
    assert_eq!(rendered.rgba, expected.2);
    // Only the output frame stays leased once `apply` has returned.
    assert_eq!(governor.snapshot().active_bytes, rgba.len() as u64);
    drop(rendered);
    assert_eq!(governor.snapshot().active_bytes, 0);
}

#[test]
fn intrinsic_identity_survives_a_folder_move_while_v1_stays_path_derived() {
    let root = std::env::temp_dir().join(format!(
        "fotella-phase0-identity-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));
    let before_dir = root.join("before");
    let after_dir = root.join("after");
    std::fs::create_dir_all(&before_dir).unwrap();
    let before = before_dir.join("photo.bin");
    std::fs::write(&before, b"intrinsic photo bytes").unwrap();
    let intrinsic_before = intrinsic_source_fingerprint(&before).unwrap();
    let legacy_before = source_fingerprint(&before).unwrap();
    std::fs::rename(&before_dir, &after_dir).unwrap();
    let after = after_dir.join("photo.bin");
    assert_eq!(intrinsic_source_fingerprint(&after), Some(intrinsic_before));
    assert_ne!(source_fingerprint(&after), Some(legacy_before));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn record_keyed_source_identity_preserves_v1_and_moves_v2_v3() {
    let root = std::env::temp_dir().join(format!(
        "fotella-phase0-record-identity-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));
    let before_dir = root.join("before");
    let after_dir = root.join("after");
    std::fs::create_dir_all(&before_dir).unwrap();
    let before = before_dir.join("photo.bin");
    std::fs::write(&before, b"intrinsic photo bytes").unwrap();
    let v1 = StackRecord::V1(EditStack::new());
    let v2 = StackRecord::V2(FloatStack::default());
    let v3 = migrate_final_crop(&v2, 1, 1).unwrap();
    let v1_before = source_identity(&v1, &before).unwrap();
    let v2_before = source_identity(&v2, &before).unwrap();
    let v3_before = source_identity(&v3, &before).unwrap();
    assert_eq!(v1_before, source_fingerprint(&before).unwrap());
    assert_eq!(v2_before, intrinsic_source_fingerprint(&before).unwrap());
    assert_eq!(v3_before, v2_before);

    std::fs::rename(&before_dir, &after_dir).unwrap();
    let after = after_dir.join("photo.bin");
    assert_ne!(source_identity(&v1, &after), Some(v1_before));
    assert_eq!(source_identity(&v2, &after), Some(v2_before));
    assert_eq!(source_identity(&v3, &after), Some(v3_before));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn v3_migration_is_explicit_idempotent_and_reopens_with_final_crop() {
    let (width, height, rgba) = fixture();
    let crop = CropRect {
        x: 0.375,
        y: 0.333_333_34,
        w: 0.25,
        h: 0.333_333_34,
    };
    let old =
        StackRecord::V2(FloatStack::from_ops([Op::Crop(crop), Op::Straighten(12.0)]).unwrap());

    let Rendered::Float(old_render) = render(&old, width, height, &rgba, 0).unwrap() else {
        panic!("v2 must render float");
    };
    let source = LinearImage::from_srgb8(width, height, &rgba).unwrap();
    let old_crop = geometry::crop(&source, 3, 2, 2, 2).unwrap();
    let old_oracle = geometry::straighten(&old_crop, 12.0).unwrap();
    assert_eq!(old_render, old_oracle, "v2 remains crop before straighten");

    let migrated = migrate_final_crop(&old, width, height).unwrap();
    assert_eq!(migrated.render_version(), RenderVersion::V3);
    assert_eq!(
        migrate_final_crop(&migrated, width, height).unwrap(),
        migrated
    );
    let Rendered::Float(final_render) = render(&migrated, width, height, &rgba, 0).unwrap() else {
        panic!("v3 must render float");
    };
    let final_dimensions = (final_render.width(), final_render.height());
    for &index in &[
        0,
        final_render.width() as usize - 1,
        (final_render.height() as usize - 1) * final_render.width() as usize,
        final_render.pixels().len() - 1,
    ] {
        assert!(
            final_render.pixels()[index][3] > 0.99,
            "final crop corner {index} is opaque"
        );
    }

    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "photo.jpg", &migrated);
    let text = ini.to_string_lossless();
    assert!(text.contains("schema_version=3") && text.contains("render_version=3"));
    let reopened = read_record(&LosslessIni::parse(&text), "photo.jpg").unwrap();
    assert_eq!(reopened, migrated);
    let Rendered::Float(reopened_render) = render(&reopened, width, height, &rgba, 0).unwrap()
    else {
        panic!("reopened v3 must render float");
    };
    assert_eq!(
        (reopened_render.width(), reopened_render.height()),
        final_dimensions
    );
    assert_eq!(reopened_render, final_render);
}

#[test]
fn planned_v3_render_executes_straighten_before_final_crop() {
    let (width, height, rgba) = fixture();
    let old = StackRecord::V2(
        FloatStack::from_ops([
            Op::Crop(CropRect {
                x: 0.375,
                y: 0.333_333_34,
                w: 0.25,
                h: 0.333_333_34,
            }),
            Op::Straighten(12.0),
        ])
        .unwrap(),
    );
    let v3 = migrate_final_crop(&old, width, height).unwrap();
    let Rendered::Float(expected) = render(&v3, width, height, &rgba, 0).unwrap() else {
        panic!("v3 must render float");
    };
    let mut source = fotella_image::tiled::Srgb8TileSource::new(width, height, &rgba).unwrap();
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    let work = FloatWork {
        record: &v3,
        source: &source,
        retained_bytes: 0,
        interactive: true,
        export: None,
        available_temporary_bytes: u64::MAX,
    };
    let plan = fotella_edit::plan_float_work(&work, &governor).unwrap();
    let execution = fotella_edit::execute_plan(&v3, &plan, &mut source, 0, &governor, None)
        .expect("planned V3 render must execute");
    match execution.output {
        Output::Image(actual) => {
            assert_eq!(actual.image(), &expected);
            assert!(governor.snapshot().active_bytes > 0);
        }
        Output::Tiled(actual) => {
            assert_eq!(actual.to_linear_diagnostic().unwrap(), expected);
            assert!(governor.snapshot().active_bytes > 0);
        }
        other => panic!("preview plan returned unexpected output: {other:?}"),
    }
    assert_eq!(governor.snapshot().active_bytes, 0);
}
