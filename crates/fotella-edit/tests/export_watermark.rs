//! The Export dialog's watermark: drawn bottom right, and only there, both on
//! a raw buffer and through a real exported file.
#![allow(clippy::chunks_exact_to_as_chunks)]

use fotella_edit::text::paint_watermark;
use fotella_export::{
    export_rgba_with_options, ExportFormat, ExportOptions, MetadataPolicy, WatermarkPainter,
};

fn dark_photo(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let v = 30 + ((x * 40 / w) + (y * 30 / h)) as u8;
            out.extend_from_slice(&[v, v / 2 + 10, v / 3 + 20, 255]);
        }
    }
    out
}

fn changed(a: &[u8], b: &[u8], w: u32) -> Vec<(u32, u32)> {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .enumerate()
        .filter(|(_, (p, q))| p != q)
        .map(|(i, _)| (i as u32 % w, i as u32 / w))
        .collect()
}

#[test]
fn the_watermark_touches_only_the_bottom_right_of_the_buffer() {
    let (w, h) = (800, 600);
    let before = dark_photo(w, h);
    let mut after = before.clone();
    paint_watermark(&mut after, w, h, "Fotella 2026");
    let hits = changed(&before, &after, w);
    assert!(hits.len() > 300, "the text drew {} pixels", hits.len());
    let (x0, x1) = (
        hits.iter().map(|p| p.0).min().unwrap(),
        hits.iter().map(|p| p.0).max().unwrap(),
    );
    let (y0, y1) = (
        hits.iter().map(|p| p.1).min().unwrap(),
        hits.iter().map(|p| p.1).max().unwrap(),
    );
    assert!(x0 >= w / 2 && y0 >= h * 3 / 4, "ink starts at ({x0}, {y0})");
    // The margin: the ink (and its shadow) stay inside the frame with room.
    assert!(x1 + 4 <= w && y1 + 4 <= h, "ink ends at ({x1}, {y1})");
    assert!(
        x1 + 40 >= w && y1 + 40 >= h,
        "ink hugs the corner: ({x1}, {y1})"
    );
    // Semi-transparent white: some pixel is lifted but none is plain white
    // all the way, and shadow pixels are darker than the photo.
    let lifted = changed(&before, &after, w)
        .into_iter()
        .map(|(x, y)| {
            let i = ((y * w + x) * 4) as usize;
            (after[i] as i32 - before[i] as i32, after[i + 3])
        })
        .collect::<Vec<_>>();
    assert!(lifted.iter().any(|(d, _)| *d > 60), "a light fill");
    assert!(lifted.iter().any(|(d, _)| *d < -5), "a dark shadow");
    assert!(
        lifted.iter().all(|(_, a)| *a == 255),
        "opaque photo stays opaque"
    );
    let max_lift = lifted.iter().map(|(d, _)| *d).max().unwrap();
    assert!(max_lift < 215, "the fill is translucent, lift {max_lift}");
}

#[test]
fn a_long_string_shrinks_to_fit_and_an_empty_one_draws_nothing() {
    let (w, h) = (300, 200);
    let before = dark_photo(w, h);
    let mut after = before.clone();
    paint_watermark(&mut after, w, h, &"W".repeat(80));
    let hits = changed(&before, &after, w);
    assert!(!hits.is_empty());
    let (mx, my) = (
        hits.iter().map(|p| p.0).max().unwrap(),
        hits.iter().map(|p| p.1).max().unwrap(),
    );
    assert!(mx < w - 4 && my < h - 4, "ink to ({mx}, {my})");
    let mut same = before.clone();
    paint_watermark(&mut same, w, h, "");
    assert_eq!(same, before);
    paint_watermark(&mut same[..10], w, h, "bad length");
    assert_eq!(same, before);
}

#[test]
fn an_exported_file_differs_from_the_plain_export_only_bottom_right() {
    let dir = std::env::temp_dir().join(format!("fotella-watermark-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = (800, 600);
    let render = dark_photo(w, h);
    let source = dir.join("source.jpg");
    image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&source).unwrap())
        .encode(&[1, 2, 3], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    let export = |name: &str, watermark: Option<&str>| {
        let out = dir.join(name);
        let options = ExportOptions {
            watermark: watermark.map(str::to_string),
            ..Default::default()
        };
        let painter: &WatermarkPainter = &paint_watermark;
        export_rgba_with_options(
            w,
            h,
            &render,
            ExportFormat::Jpeg,
            &out,
            MetadataPolicy::Strip(&source),
            &options,
            Some(painter),
        )
        .unwrap();
        image::open(&out).unwrap().to_rgba8()
    };
    let plain = export("plain.jpg", None);
    let marked = export("marked.jpg", Some("Fotella"));
    let hits = changed(plain.as_raw(), marked.as_raw(), w);
    assert!(
        hits.len() > 200,
        "the watermark is in the file: {} pixels",
        hits.len()
    );
    assert!(
        hits.iter().all(|&(x, y)| x >= w / 2 && y >= h * 3 / 4),
        "changes stay bottom right"
    );
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            assert_eq!(
                plain.get_pixel(x, y),
                marked.get_pixel(x, y),
                "top left ({x}, {y})"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
