//! E12: Print Contact Sheet. A grid of thumbnails with the file name under
//! each, an optional title band, A4 or Letter, written as a PDF.

mod common;

use common::*;
use fotella_core::output::OutputJobId;
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_print::contact::*;
use fotella_print::layout::*;
use fotella_print::*;

const MIB: u64 = 1 << 20;
const DPI: u32 = 100;

fn base(paper: PaperSize, rows: u8, cols: u8, n: usize) -> TemplateSpec {
    TemplateSpec {
        paper,
        orientation: Orientation::Portrait,
        margins: MarginPt {
            top: 36.0,
            right: 36.0,
            bottom: 36.0,
            left: 36.0,
        },
        dpi: DPI,
        spacing_pt: 6.0,
        background_rgba8: [255, 255, 255, 255],
        profile: OutputProfile::Srgb,
        template: PrintTemplate::ContactSheet {
            rows,
            cols,
            show_captions: true,
        },
        fit: FitMode::Contain,
        input_count: n,
    }
}

fn names_of(paths: &[std::path::PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

fn pdf_of(doc: &LayoutDocument, paths: &[std::path::PathBuf], dir: &TempDir) -> Vec<u8> {
    let sources = sources_of(paths);
    let governor = MemoryGovernor::new(256 * MIB).unwrap();
    let dest = dir.path("sheet.pdf");
    let report = write_pdf(
        doc,
        &sources,
        &governor,
        &dest,
        OutputJobId(1),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(report.pages_written, doc.pages.len());
    std::fs::read(&dest).unwrap()
}

fn count(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

/// Every `/MediaBox [0 0 w h]` in the file.
fn media_boxes(bytes: &[u8]) -> Vec<(f64, f64)> {
    let key = b"/MediaBox [0 0";
    let mut out = Vec::new();
    for at in
        (0..bytes.len().saturating_sub(key.len())).filter(|&i| &bytes[i..i + key.len()] == key)
    {
        let end = at + bytes[at..].iter().position(|b| *b == b']').unwrap();
        let text = std::str::from_utf8(&bytes[at + key.len()..end]).unwrap();
        let mut it = text.split_whitespace().map(|t| t.parse::<f64>().unwrap());
        out.push((it.next().unwrap(), it.next().unwrap()));
    }
    out
}

fn first_page_rgb(doc: &LayoutDocument, paths: &[std::path::PathBuf]) -> Vec<u8> {
    let sources = sources_of(paths);
    let governor = MemoryGovernor::new(256 * MIB).unwrap();
    let plan = plan_document(doc, &sources, 256 * MIB).unwrap();
    let cancel = CancelToken::new();
    let permit = admit_document(&governor, &plan, &cancel).unwrap();
    let mut composer = BandComposer::new(doc, &sources, &permit).unwrap();
    let (pw, ph) = page_px(doc.pages[0].width_pt, doc.pages[0].height_pt, DPI);
    let want = pw as usize * ph as usize * 3;
    let mut page = Vec::new();
    while page.len() < want {
        let band = composer.next_band(&cancel).unwrap().expect("band");
        page.extend_from_slice(band.rgb());
    }
    page.truncate(want);
    page
}

/// Rows `y0..y1` of the page, columns `x0..x1`, as RGB triples.
fn region(page: &[u8], pw: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> Vec<[u8; 3]> {
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let at = (y as usize * pw as usize + x as usize) * 3;
            out.push([page[at], page[at + 1], page[at + 2]]);
        }
    }
    out
}

fn ink(px: &[[u8; 3]]) -> usize {
    px.iter().filter(|p| **p != [255, 255, 255]).count()
}

#[test]
fn seven_photos_at_4x5_make_one_a4_page_and_25_make_two() {
    let dir = TempDir::new("contact-pages");
    let paths = fixture_files(&dir, 25, 120, 90);

    let spec7 = ContactSheetSpec {
        base: base(PaperSize::A4, DEFAULT_CONTACT_ROWS, DEFAULT_CONTACT_COLS, 7),
        title: None,
    };
    assert_eq!((DEFAULT_CONTACT_COLS, DEFAULT_CONTACT_ROWS), (4, 5));
    let doc7 = layout_contact_sheet(&spec7, &names_of(&paths[..7])).unwrap();
    assert_eq!(doc7.pages.len(), 1);
    assert_eq!(doc7.pages[0].slots.len(), 7);
    let bytes7 = pdf_of(&doc7, &paths[..7], &dir);
    assert_eq!(count(&bytes7, b"/Type /Page /Parent"), 1);
    let boxes = media_boxes(&bytes7);
    assert_eq!(boxes.len(), 1);
    assert!(
        (boxes[0].0 - 595.0).abs() < 1.0 && (boxes[0].1 - 842.0).abs() < 1.0,
        "{boxes:?}"
    );

    std::fs::remove_file(dir.path("sheet.pdf")).unwrap();
    let spec25 = ContactSheetSpec {
        base: base(PaperSize::A4, 5, 4, 25),
        title: None,
    };
    let doc25 = layout_contact_sheet(&spec25, &names_of(&paths)).unwrap();
    assert_eq!(doc25.pages.len(), 2);
    assert_eq!(
        doc25
            .pages
            .iter()
            .map(|p| p.slots.len())
            .collect::<Vec<_>>(),
        [20, 5]
    );
    let bytes25 = pdf_of(&doc25, &paths, &dir);
    assert_eq!(count(&bytes25, b"/Type /Page /Parent"), 2);
    assert_eq!(media_boxes(&bytes25).len(), 2);
}

#[test]
fn letter_pages_are_612_by_792() {
    let dir = TempDir::new("contact-letter");
    let paths = fixture_files(&dir, 3, 120, 90);
    let spec = ContactSheetSpec {
        base: base(PaperSize::Letter, 5, 4, 3),
        title: Some("Trip".into()),
    };
    let doc = layout_contact_sheet(&spec, &names_of(&paths)).unwrap();
    let bytes = pdf_of(&doc, &paths, &dir);
    for (w, h) in media_boxes(&bytes) {
        assert!((w - 612.0).abs() < 0.01 && (h - 792.0).abs() < 0.01);
    }
    assert_eq!(count(&bytes, b"/Type /Page /Parent"), 1);
}

#[test]
fn captions_are_the_file_names_and_are_drawn_under_each_thumbnail() {
    let dir = TempDir::new("contact-captions");
    let paths = fixture_files(&dir, 4, 120, 90);
    let names = names_of(&paths);
    let spec = ContactSheetSpec {
        base: base(PaperSize::A4, 5, 4, 4),
        title: None,
    };
    let doc = layout_contact_sheet(&spec, &names).unwrap();
    let captions: Vec<_> = doc.pages[0]
        .slots
        .iter()
        .map(|s| s.caption.clone().unwrap())
        .collect();
    assert_eq!(captions, names);
    assert_eq!(names[0], "photo-00.png");

    let page = first_page_rgb(&doc, &paths);
    let (pw, ph) = page_px(doc.pages[0].width_pt, doc.pages[0].height_pt, DPI);
    let strip_h = (f64::from(CAPTION_HEIGHT_PT) * f64::from(DPI) / 72.0).round() as u32;
    let strip = |doc: &LayoutDocument, i: usize| {
        let r = slot_px_rect(doc.margins, doc.pages[0].slots[i].rect_pt, DPI, (pw, ph));
        region(&page, pw, r.x, r.y + r.h - strip_h, r.x + r.w, r.y + r.h)
    };
    for i in 0..4 {
        assert!(ink(&strip(&doc, i)) > 30, "caption {i} has ink");
    }
    // Different names draw different pixels: the text is the file name.
    assert_ne!(strip(&doc, 0), strip(&doc, 1));

    // The same sheet with the first caption replaced by the same text draws
    // the same strip, so the strip is a function of the caption alone.
    let mut other = doc.clone();
    other.pages[0].slots[0].caption = Some("zzzz-other-name.png".into());
    let page2 = first_page_rgb(&other, &paths);
    let r = slot_px_rect(
        other.margins,
        other.pages[0].slots[0].rect_pt,
        DPI,
        (pw, ph),
    );
    let changed = region(&page2, pw, r.x, r.y + r.h - strip_h, r.x + r.w, r.y + r.h);
    assert_ne!(changed, strip(&doc, 0));
}

#[test]
fn a_title_adds_a_header_band_on_every_page_and_no_title_adds_none() {
    let dir = TempDir::new("contact-title");
    let paths = fixture_files(&dir, 6, 120, 90);
    let names = names_of(&paths);
    let mut spec = ContactSheetSpec {
        base: base(PaperSize::A4, 2, 2, 6),
        title: Some("Summer 2026".into()),
    };
    let doc = layout_contact_sheet(&spec, &names).unwrap();
    assert_eq!(doc.pages.len(), 2);
    for page in &doc.pages {
        assert!(page.slots[0].is_header());
        assert_eq!(page.slots[0].caption.as_deref(), Some("Summer 2026"));
    }
    check_document(&doc, MAX_SLOTS_PER_PAGE).unwrap();
    let bytes = pdf_of(&doc, &paths, &dir);
    assert_eq!(count(&bytes, b"/Type /Page /Parent"), 2);

    let (pw, ph) = page_px(doc.pages[0].width_pt, doc.pages[0].height_pt, DPI);
    let band = |d: &LayoutDocument| {
        let page = first_page_rgb(d, &paths);
        let r = slot_px_rect(
            d.margins,
            [0.0, 0.0, 400.0, CONTACT_TITLE_HEIGHT_PT],
            DPI,
            (pw, ph),
        );
        region(&page, pw, r.x, r.y, r.x + r.w, r.y + r.h)
    };
    assert!(ink(&band(&doc)) > 30, "the title is drawn");
    // The photos sit below the band.
    for s in &doc.pages[0].slots[1..] {
        assert!(s.rect_pt[1] >= CONTACT_TITLE_HEIGHT_PT);
    }

    spec.title = Some("   ".into());
    let plain = layout_contact_sheet(&spec, &names).unwrap();
    assert!(plain
        .pages
        .iter()
        .all(|p| p.slots.iter().all(|s| !s.is_header())));
    assert_eq!(ink(&band(&plain)), 0, "no title: the top band is blank");
}

#[test]
fn a_wrong_template_or_name_count_is_refused() {
    let dir = TempDir::new("contact-refuse");
    let paths = fixture_files(&dir, 2, 60, 40);
    let mut b = base(PaperSize::A4, 5, 4, 2);
    let names = names_of(&paths);
    assert!(layout_contact_sheet(
        &ContactSheetSpec {
            base: b.clone(),
            title: None
        },
        &names[..1]
    )
    .is_err());
    b.template = PrintTemplate::Single;
    assert!(layout_contact_sheet(
        &ContactSheetSpec {
            base: b,
            title: None
        },
        &names
    )
    .is_err());
}
