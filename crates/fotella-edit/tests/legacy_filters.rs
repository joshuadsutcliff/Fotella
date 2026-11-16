//! E18: the legacy `filters=` import for `warm` and the tab 4 and 5 ids.
//!
//! The fixture is the real `.picasa.ini` the Picasa run wrote when each tile of
//! tabs 3 to 5 was used once at its default (dossier
//! `06-feature-sweep-behaviour.md`, evidence `sweep/effects-tab4-tab5.picasa.ini`).

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_catalog::LosslessIni;
use fotella_edit::{
    edit_section, read_filters, read_record, seed_edits_from_legacy, seed_metadata_from_legacy,
    Frame, Op, RenderVersion, StackRecord, Vignette,
};
use picasa_parity::{assert_dmean_within, load_fixture, render_at, FIXTURE_H, FIXTURE_W};

const FIXTURE: &[u8] = include_bytes!("fixtures/picasa_parity/effects-tab4-tab5.picasa.ini");

fn legacy() -> LosslessIni {
    LosslessIni::parse_bytes(Some(FIXTURE)).expect("the fixture parses")
}

/// Every id the import reads, with the op it must become.
fn expected() -> Vec<(&'static str, Op)> {
    vec![
        ("warm", Op::Warmify(1.0)),
        ("IR", Op::Infrared(1.0)),
        ("Lomo", Op::Lomo(1.0)),
        ("Holga", Op::Holga(1.0)),
        ("HDR", Op::Hdr(1.0)),
        ("Cinemascope", Op::Cinemascope(1.0)),
        ("Orton", Op::Orton(1.0)),
        ("Sixties", Op::Sixties(1.0)),
        ("Invert", Op::Invert(1.0)),
        ("HeatMap", Op::HeatMap(1.0)),
        ("CrossProcess", Op::CrossProcess(1.0)),
        ("QuantizePalette", Op::Posterize(8)),
        ("TwoTone", Op::DuoTone(1.0)),
        ("Boost", Op::Boost(1.0)),
        ("Soften", Op::Soften(1.0)),
        ("Vignette", Op::Vignette(Vignette::DEFAULT)),
        ("Pixelate", Op::Pixelate(0.02)),
        ("FocalZoom", Op::FocalZoom(1.0)),
        ("PencilSketch", Op::PencilSketch(1.0)),
        ("Neon", Op::Neon(1.0)),
        ("Comicize", Op::ComicBook(1.0)),
        ("Border", Op::Border(Frame::BORDER)),
        ("DropShadow", Op::DropShadow(Frame::DROP_SHADOW)),
        ("MuseumMatte", Op::MuseumMatte(Frame::MUSEUM_MATTE)),
        ("Polaroid", Op::Polaroid(Frame::POLAROID)),
    ]
}

/// The photo sections of the fixture and their raw `filters=` values.
fn sections(ini: &LosslessIni) -> Vec<(String, String)> {
    ini.section_names()
        .into_iter()
        .filter_map(|n| {
            let raw = ini.section(n)?.get("filters")?.to_string();
            Some((n.to_string(), raw))
        })
        .collect()
}

#[test]
fn every_id_of_the_real_picasa_run_becomes_its_op_at_picasas_default_line() {
    let ini = legacy();
    let mut seen = std::collections::BTreeMap::new();
    for (name, raw) in sections(&ini) {
        let read = read_filters(&raw);
        for f in read.imported {
            assert!(
                f.exact,
                "{name}: {} was written at Picasa's default, so it is exact",
                f.id
            );
            seen.insert(f.id.clone(), f.op);
        }
    }
    for (id, op) in expected() {
        assert_eq!(seen.get(id), Some(&op), "{id}");
    }
    assert_eq!(
        seen.len(),
        25,
        "warm and the 24 ids of tabs 4 and 5, no more"
    );
}

#[test]
fn tab_one_to_three_ids_and_geometry_are_skipped_by_name_and_the_rest_still_import() {
    let read = read_filters(
        "crop64=1,40404055c03fc055;tilt=1,0.509821,0.000000;redeye=1;enhance=1;\
         unsharp2=1,0.600000;warm=1;PicnikGrain=1,10.000000,0;Vignette=1,35.000000,1.400000,0.000000,00000000;",
    );
    let ids: Vec<&str> = read.imported.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["warm", "Vignette"]);
    assert_eq!(
        read.skipped,
        [
            "crop64",
            "tilt",
            "redeye",
            "enhance",
            "unsharp2",
            "PicnikGrain"
        ]
    );
}

#[test]
fn other_arguments_still_import_the_tile_default_but_are_not_exact() {
    let read =
        read_filters("Lomo=1,80.000000,10.000000;Boost=1,50.000000;Holga=0,70,30,0;warm=1,2;");
    let lomo = &read.imported[0];
    assert_eq!(
        (lomo.id.as_str(), &lomo.op, lomo.exact),
        ("Lomo", &Op::Lomo(1.0), false)
    );
    assert!(read.imported[1].exact, "Boost at its default is exact");
    assert_eq!(read.skipped, ["Holga"], "a filter written off is skipped");
    assert!(
        !read.imported.iter().any(|f| f.id == "warm" && f.exact),
        "warm with an extra argument is not Picasa's line"
    );
    // A repeated id keeps one entry, at its last place.
    let twice = read_filters("Invert=1;Neon=1,0.000000,00ff0000;Invert=1;");
    let ids: Vec<&str> = twice.imported.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["Neon", "Invert"]);
}

#[test]
fn a_seeded_photo_reads_back_and_renders_to_picasas_measured_pixels() {
    let legacy = legacy();
    let mut ini = LosslessIni::parse("");
    let seeded = seed_edits_from_legacy(&mut ini, &legacy, "18-warmify.jpg").unwrap();
    // `warm=1` imports; PencilSketch rides on the same line.
    let ids: Vec<&str> = seeded.imported.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["warm", "PencilSketch"]);
    assert!(seeded.seeded());

    let record = read_record(&ini, "18-warmify.jpg").unwrap();
    let StackRecord::V1(stack) = record else {
        panic!("a new import is a version 1 style record");
    };
    assert!(stack.parity(), "starts at render version 4 like a new edit");
    assert_eq!(
        stack.get(fotella_edit::OpKind::Warmify),
        Some(Op::Warmify(1.0))
    );

    // The pixels: Warmify alone on the 256x192 fixture against Picasa's
    // measured `warm=1` change of the 1024x768 photo, [+6.9, -7.6, -10.1].
    let warm_only = vec![Op::Warmify(1.0)];
    let src = load_fixture();
    let (w, h, out) = render_at(RenderVersion::V4, &warm_only, FIXTURE_W, FIXTURE_H, &src);
    assert_eq!((w, h), (FIXTURE_W, FIXTURE_H));
    assert_dmean_within(picasa_parity::dmean(&src, &out), [6.9, -7.6, -10.1], 5.0);
    // The seeded stack renders the same pixels as its own ops applied directly.
    let ops = stack.ops();
    let (_, _, seeded_out) = render_at(RenderVersion::V4, &ops, FIXTURE_W, FIXTURE_H, &src);
    let (_, _, direct) = render_at(
        RenderVersion::V4,
        &[Op::Warmify(1.0), Op::PencilSketch(1.0)],
        FIXTURE_W,
        FIXTURE_H,
        &src,
    );
    assert_eq!(seeded_out, direct);
    assert_ne!(seeded_out, out, "PencilSketch changed the picture too");
}

#[test]
fn the_vignette_line_renders_to_picasas_measured_vignette() {
    let legacy = legacy();
    let mut ini = LosslessIni::parse("");
    seed_edits_from_legacy(&mut ini, &legacy, "27-vignette.jpg").unwrap();
    let StackRecord::V1(stack) = read_record(&ini, "27-vignette.jpg").unwrap() else {
        panic!("version 1 style record");
    };
    let src = load_fixture();
    let (_, _, out) = render_at(RenderVersion::V4, &stack.ops(), FIXTURE_W, FIXTURE_H, &src);
    // Picasa's measured Vignette on test1.jpg (the brief's only tab 4/5 pixels).
    assert_dmean_within(picasa_parity::dmean(&src, &out), [-21.9, -21.6, -18.3], 5.0);
}

#[test]
fn the_import_runs_once_leaves_the_legacy_bytes_alone_and_never_overwrites_edits() {
    let legacy = legacy();
    let legacy_before = legacy.to_string_lossless();
    let mut ini = LosslessIni::parse("");

    let first = seed_edits_from_legacy(&mut ini, &legacy, "27-vignette.jpg").unwrap();
    assert!(first.seeded());
    let after_first = ini.to_string_lossless();
    assert!(after_first.contains("filters.seed=Vignette=1,35.000000,1.400000,0.000000,00000000;"));

    // A second run changes nothing.
    assert!(
        !seed_edits_from_legacy(&mut ini, &legacy, "27-vignette.jpg")
            .unwrap()
            .seeded()
    );
    assert_eq!(ini.to_string_lossless(), after_first);
    // After the user clears the edit, the seed marker stays and nothing returns.
    let mut cleared = LosslessIni::parse(
        "[fotella.meta:27-vignette.jpg]\nfilters.seed=Vignette=1,35.000000,1.400000,0.000000,00000000;\n",
    );
    assert!(
        !seed_edits_from_legacy(&mut cleared, &legacy, "27-vignette.jpg")
            .unwrap()
            .seeded()
    );
    assert!(cleared.section(&edit_section("27-vignette.jpg")).is_none());

    // A photo that already has Fotella edits keeps exactly them.
    let mut own = LosslessIni::parse("[fotella.edit:16-sepia.jpg]\nsepia=0.5\n");
    let own_before = own.to_string_lossless();
    assert!(!seed_edits_from_legacy(&mut own, &legacy, "16-sepia.jpg")
        .unwrap()
        .seeded());
    assert_eq!(
        own.to_string_lossless(),
        own_before,
        "their edits, byte for byte"
    );

    // A photo with no mappable id writes nothing at all; one with a mappable
    // id next to an unmapped one (enhance) imports just that id.
    let mut mixed = LosslessIni::parse("");
    let r = seed_edits_from_legacy(&mut mixed, &legacy, "05-lucky.jpg").unwrap();
    assert_eq!(r.imported.len(), 1, "05-lucky carries Cinemascope");
    assert_eq!(r.skipped, ["enhance"]);
    let mut none = LosslessIni::parse("");
    let r = seed_edits_from_legacy(&mut none, &legacy, "25-focalbw.jpg").unwrap();
    assert!(!r.seeded() && r.skipped == ["radsat"]);
    assert_eq!(none.to_string_lossless(), "", "nothing written");
    let r = seed_edits_from_legacy(&mut none, &legacy, "no-such-photo.jpg").unwrap();
    assert!(!r.seeded());

    assert_eq!(
        legacy.to_string_lossless(),
        legacy_before,
        "legacy bytes unchanged"
    );
    assert_eq!(
        legacy.to_string_lossless().as_bytes(),
        FIXTURE,
        "and equal the file"
    );
}

#[test]
fn the_metadata_seed_and_the_edit_seed_coexist_in_one_sidecar() {
    let legacy = LosslessIni::parse("[a.jpg]\nstar=yes\nfilters=warm=1;\n");
    let mut ini = LosslessIni::parse("");
    assert!(!seed_metadata_from_legacy(&mut ini, &legacy, "a.jpg").is_empty());
    assert!(seed_edits_from_legacy(&mut ini, &legacy, "a.jpg")
        .unwrap()
        .seeded());
    let text = ini.to_string_lossless();
    assert!(text.contains("[fotella.meta:a.jpg]") && text.contains("[fotella.edit:a.jpg]"));
    assert!(text.contains("filters.seed=warm=1;"));
    let StackRecord::V1(stack) = read_record(&ini, "a.jpg").unwrap() else {
        panic!("version 1 style record");
    };
    assert_eq!(stack.ops(), [Op::Warmify(1.0)]);
}
