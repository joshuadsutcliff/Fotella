//! Geometry in points, the pixel rounding rule and aspect fit.

use fotella_print::layout::*;

fn template(
    paper: PaperSize,
    orientation: Orientation,
    margin: f32,
    spacing: f32,
    template: PrintTemplate,
    n: usize,
) -> LayoutDocument {
    layout_template(&TemplateSpec {
        paper,
        orientation,
        margins: MarginPt {
            top: margin,
            right: margin,
            bottom: margin,
            left: margin,
        },
        dpi: 300,
        spacing_pt: spacing,
        background_rgba8: [255, 255, 255, 255],
        profile: OutputProfile::Srgb,
        template,
        fit: FitMode::Contain,
        input_count: n,
    })
    .unwrap()
}

#[test]
fn geometry_paper_sizes_and_orientation_are_in_points() {
    assert_eq!(PaperSize::Letter.size_pt(), (612.0, 792.0));
    assert_eq!(PaperSize::Legal.size_pt(), (612.0, 1008.0));
    assert_eq!(PaperSize::Tabloid.size_pt(), (792.0, 1224.0));
    assert_eq!(PaperSize::Photo4x6.size_pt(), (288.0, 432.0));
    assert_eq!(PaperSize::Photo5x7.size_pt(), (360.0, 504.0));
    assert_eq!(PaperSize::Photo8x10.size_pt(), (576.0, 720.0));
    let (a4w, a4h) = PaperSize::A4.size_pt();
    assert!((a4w - 595.2756).abs() < 1e-3 && (a4h - 841.8898).abs() < 1e-3);
    assert_eq!(
        page_size_pt(PaperSize::Letter, Orientation::Landscape),
        (792.0, 612.0)
    );
    assert_eq!(
        page_size_pt(PaperSize::Letter, Orientation::Portrait),
        (612.0, 792.0)
    );
    // Letter at 300 DPI is 2550 x 3300 pixels.
    assert_eq!(page_px(612.0, 792.0, 300), (2550, 3300));
}

#[test]
fn geometry_margins_and_slot_rects_are_relative_to_the_printable_area() {
    let doc = template(
        PaperSize::Letter,
        Orientation::Portrait,
        36.0,
        12.0,
        PrintTemplate::MultiUp { rows: 2, cols: 2 },
        4,
    );
    assert_eq!(doc.pages.len(), 1);
    assert_eq!(doc.pages[0].width_pt, 612.0);
    let rects: Vec<[f32; 4]> = doc.pages[0].slots.iter().map(|s| s.rect_pt).collect();
    // Printable area 540 x 720; cells (540 - 12) / 2 = 264 and (720 - 12) / 2 = 354.
    assert_eq!(
        rects,
        vec![
            [0.0, 0.0, 264.0, 354.0],
            [276.0, 0.0, 264.0, 354.0],
            [0.0, 366.0, 264.0, 354.0],
            [276.0, 366.0, 264.0, 354.0],
        ]
    );
    let area = printable_rect_pt(612.0, 792.0, doc.margins).unwrap();
    assert_eq!(area, [36.0, 36.0, 540.0, 720.0]);
    // In pixels at 300 DPI the margin is added once: 36 pt = 150 px.
    let size = (2550, 3300);
    let r0 = slot_px_rect(doc.margins, rects[0], 300, size);
    let r1 = slot_px_rect(doc.margins, rects[1], 300, size);
    assert_eq!(
        r0,
        PxRect {
            x: 150,
            y: 150,
            w: 1100,
            h: 1475
        }
    );
    assert_eq!(r1.x, 1300);
    // Slots that share an edge in points share it in pixels.
    let tight = template(
        PaperSize::A4,
        Orientation::Landscape,
        18.0,
        0.0,
        PrintTemplate::MultiUp { rows: 3, cols: 3 },
        9,
    );
    let size = page_px(tight.pages[0].width_pt, tight.pages[0].height_pt, 300);
    let px: Vec<PxRect> = tight.pages[0]
        .slots
        .iter()
        .map(|s| slot_px_rect(tight.margins, s.rect_pt, 300, size))
        .collect();
    for row in px.chunks(3) {
        assert_eq!(row[0].x + row[0].w, row[1].x);
        assert_eq!(row[1].x + row[1].w, row[2].x);
    }
    for c in 0..3 {
        assert_eq!(px[c].y + px[c].h, px[c + 3].y);
        assert_eq!(px[c + 3].y + px[c + 3].h, px[c + 6].y);
    }
}

#[test]
fn geometry_bounds_refuse_what_the_contract_forbids() {
    let spec = |paper, dpi| check_paper_dpi(paper, dpi).map_err(|e| e.token());
    assert_eq!(spec(PaperSize::A3, 600), Ok(()));
    assert_eq!(spec(PaperSize::A3, 601), Err("layout_bounds"));
    assert_eq!(spec(PaperSize::Letter, 0), Err("layout_bounds"));
    assert_eq!(
        spec(
            PaperSize::Custom {
                width_pt: 50.0,
                height_pt: 300.0
            },
            300
        ),
        Err("layout_bounds")
    );
    assert_eq!(
        spec(
            PaperSize::Custom {
                width_pt: 2600.0,
                height_pt: 300.0
            },
            100
        ),
        Err("layout_bounds")
    );
    let too_many = layout_template(&TemplateSpec {
        paper: PaperSize::Letter,
        orientation: Orientation::Portrait,
        margins: MarginPt {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        dpi: 100,
        spacing_pt: 0.0,
        background_rgba8: [255; 4],
        profile: OutputProfile::Srgb,
        template: PrintTemplate::MultiUp { rows: 1, cols: 1 },
        fit: FitMode::Contain,
        input_count: 65,
    });
    assert_eq!(too_many.unwrap_err().token(), "layout_bounds");
}

#[test]
fn aspect_fit_contain_and_cover_for_a_wide_and_a_tall_source() {
    let slot = [10.0, 20.0, 100.0, 100.0];
    // Wide 200 x 100: contain leaves bands above and below.
    assert_eq!(
        fit_rect(slot, 200.0, 100.0, 0, FitMode::Contain),
        [10.0, 45.0, 100.0, 50.0]
    );
    // Cover scales to the short side and the long side spills equally.
    assert_eq!(
        fit_rect(slot, 200.0, 100.0, 0, FitMode::Cover),
        [-40.0, 20.0, 200.0, 100.0]
    );
    // Tall 100 x 200.
    assert_eq!(
        fit_rect(slot, 100.0, 200.0, 0, FitMode::Contain),
        [35.0, 20.0, 50.0, 100.0]
    );
    assert_eq!(
        fit_rect(slot, 100.0, 200.0, 0, FitMode::Cover),
        [10.0, -30.0, 100.0, 200.0]
    );
    // A quarter turn swaps the source sides before the fit.
    assert_eq!(
        fit_rect(slot, 200.0, 100.0, 1, FitMode::Contain),
        [35.0, 20.0, 50.0, 100.0]
    );
    assert_eq!(
        fit_rect(slot, 200.0, 100.0, 2, FitMode::Contain),
        [10.0, 45.0, 100.0, 50.0]
    );
    // Pixel form: size rounds, the offset is the floor of half the gap, and
    // cover goes negative.
    assert_eq!(
        fit_px(367, 492, 1000, 750, FitMode::Contain),
        (0, 108, 367, 275)
    );
    assert_eq!(
        fit_px(367, 492, 600, 900, FitMode::Contain),
        (19, 0, 328, 492)
    );
    assert_eq!(
        fit_px(367, 492, 800, 600, FitMode::Cover),
        (-145, 0, 656, 492)
    );
}
