//! The Export dialog's options, checked on real files: quality, resize,
//! watermark plumbing, numbering and the byte identity of the defaults.
#![allow(clippy::chunks_exact_to_as_chunks)]

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let p =
            std::env::temp_dir().join(format!("fotella-export-opts-{}-{n}", std::process::id()));
        std::fs::create_dir(&p).unwrap();
        Dir(p)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A photograph-like frame: smooth gradients, hard edges and fine texture, so
/// JPEG quality changes both the size and the error.
fn photo(w: u32, h: u32) -> Vec<u8> {
    let mut state = 0x2545_F491_u32;
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((state >> 24) % 24) as i32 - 12;
            let edge = if (x / 37 + y / 29) % 2 == 0 { 40 } else { 0 };
            let r = (x * 255 / w) as i32 + noise + edge;
            let g = (y * 255 / h) as i32 + noise;
            let b = ((x + y) * 255 / (w + h)) as i32 + noise - edge;
            out.extend_from_slice(&[
                r.clamp(0, 255) as u8,
                g.clamp(0, 255) as u8,
                b.clamp(0, 255) as u8,
                255,
            ]);
        }
    }
    out
}

/// A source file to name in the metadata policy. Stripped, so only its path
/// matters.
fn source(dir: &Dir) -> PathBuf {
    let path = dir.join("source.jpg");
    let rgb = [10u8, 20, 30];
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode(&rgb, 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

fn decode(path: &Path) -> image::RgbaImage {
    image::open(path).unwrap().to_rgba8()
}

/// Mean absolute difference over the RGB channels.
fn mad(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let (mut sum, mut n) = (0u64, 0u64);
    for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        for c in 0..3 {
            sum += u64::from(p[c].abs_diff(q[c]));
            n += 1;
        }
    }
    sum as f64 / n as f64
}

fn write(
    dir: &Dir,
    name: &str,
    (w, h): (u32, u32),
    rgba: &[u8],
    options: &ExportOptions,
    painter: Option<&WatermarkPainter<'_>>,
) -> PathBuf {
    let src = source(dir);
    let out = dir.join(name);
    export_rgba_with_options(
        w,
        h,
        rgba,
        ExportFormat::Jpeg,
        &out,
        MetadataPolicy::Strip(&src),
        options,
        painter,
    )
    .unwrap();
    out
}

#[test]
fn quality_95_is_larger_and_closer_to_the_render_than_quality_50() {
    let dir = Dir::new();
    let (w, h) = (256, 192);
    let render = photo(w, h);
    let at = |q: u8, name: &str| {
        let options = ExportOptions {
            jpeg_quality: q,
            ..Default::default()
        };
        write(&dir, name, (w, h), &render, &options, None)
    };
    let (q50, q95) = (at(50, "q50.jpg"), at(95, "q95.jpg"));
    let (size50, size95) = (
        std::fs::metadata(&q50).unwrap().len(),
        std::fs::metadata(&q95).unwrap().len(),
    );
    assert!(size95 > size50, "q95 {size95} bytes, q50 {size50} bytes");
    let (d50, d95) = (decode(&q50), decode(&q95));
    assert_eq!((d50.width(), d50.height()), (w, h));
    assert_eq!((d95.width(), d95.height()), (w, h));
    let (m50, m95) = (mad(d50.as_raw(), &render), mad(d95.as_raw(), &render));
    assert!(m95 < m50, "MAD q95 {m95} against q50 {m50}");
    assert!(m50 > 0.5, "q50 must lose something: {m50}");
}

#[test]
fn resize_scales_the_long_edge_down_and_never_up() {
    let dir = Dir::new();
    let options = ExportOptions {
        resize_long_edge: Some(800),
        ..Default::default()
    };
    let big = photo(1600, 1200);
    let out = write(&dir, "big.jpg", (1600, 1200), &big, &options, None);
    let d = decode(&out);
    assert_eq!((d.width(), d.height()), (800, 600));
    // The resample keeps the picture: the half-size render is close to a
    // box-filtered quarter of the source.
    let mean = |px: &[u8]| {
        px.chunks_exact(4).map(|p| f64::from(p[0])).sum::<f64>() / (px.len() / 4) as f64
    };
    assert!((mean(d.as_raw()) - mean(&big)).abs() < 3.0);

    let small = photo(640, 480);
    let out = write(&dir, "small.jpg", (640, 480), &small, &options, None);
    let d = decode(&out);
    assert_eq!(
        (d.width(), d.height()),
        (640, 480),
        "a smaller photo is not upscaled"
    );

    let tall = photo(900, 1200);
    let out = write(&dir, "tall.jpg", (900, 1200), &tall, &options, None);
    let d = decode(&out);
    assert_eq!(
        (d.width(), d.height()),
        (600, 800),
        "the long edge is the height"
    );
    assert_eq!(
        resized_dimensions(1000, 1, Some(10)),
        (10, 1),
        "an edge never reaches zero"
    );
}

/// The watermark hook receives the final pixels: after the resize, so its
/// coordinates are the output's.
#[test]
fn the_painter_runs_on_the_resized_pixels_and_changes_only_what_it_draws() {
    let dir = Dir::new();
    let render = photo(400, 300);
    let seen = std::cell::Cell::new((0, 0));
    let stamp = |buf: &mut [u8], w: u32, h: u32, text: &str| {
        assert_eq!(text, "mark");
        seen.set((w, h));
        for y in h - 10..h {
            for x in w - 10..w {
                let i = ((y * w + x) * 4) as usize;
                buf[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
    };
    let plain = ExportOptions {
        resize_long_edge: Some(200),
        ..Default::default()
    };
    let marked = ExportOptions {
        watermark: Some("mark".into()),
        ..plain.clone()
    };
    let a = write(&dir, "a.jpg", (400, 300), &render, &plain, None);
    let b = write(&dir, "b.jpg", (400, 300), &render, &marked, Some(&stamp));
    assert_eq!(seen.get(), (200, 150));
    let (a, b) = (decode(&a), decode(&b));
    let top_left = |img: &image::RgbaImage| {
        let mut v = Vec::new();
        for y in 0..60 {
            for x in 0..60 {
                v.extend_from_slice(&img.get_pixel(x, y).0);
            }
        }
        v
    };
    assert_eq!(
        top_left(&a),
        top_left(&b),
        "far from the stamp nothing changes"
    );
    assert!(b.get_pixel(197, 147)[0] < 30, "the stamp is in the file");
    assert!(a.get_pixel(197, 147)[0] > 150);
}

#[test]
fn a_watermark_with_no_painter_is_refused_and_writes_nothing() {
    let dir = Dir::new();
    let src = source(&dir);
    let out = dir.join("never.jpg");
    let options = ExportOptions {
        watermark: Some("x".into()),
        ..Default::default()
    };
    let err = export_rgba_with_options(
        2,
        2,
        &[0; 16],
        ExportFormat::Jpeg,
        &out,
        MetadataPolicy::Strip(&src),
        &options,
        None,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        ExportError::OptionUnsupported {
            option: "watermark",
            ..
        }
    ));
    assert!(!out.exists());
    for bad in [0u8, 101] {
        let options = ExportOptions {
            jpeg_quality: bad,
            ..Default::default()
        };
        let err = export_rgba_with_options(
            2,
            2,
            &[0; 16],
            ExportFormat::Jpeg,
            &out,
            MetadataPolicy::Strip(&src),
            &options,
            None,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            ExportError::OptionUnsupported {
                option: "jpeg_quality",
                ..
            }
        ));
    }
    assert!(!out.exists());
}

#[test]
fn numbered_names_run_001_002_003_in_the_order_given() {
    let names: Vec<String> = (1..=3)
        .map(|i| numbered_name("Holiday", i, "jpg"))
        .collect();
    assert_eq!(
        names,
        ["Holiday-001.jpg", "Holiday-002.jpg", "Holiday-003.jpg"]
    );
    assert_eq!(numbered_name("a", 1000, "jpg"), "a-1000.jpg");
}

/// The defaults write the bytes the exporter wrote before options existed.
/// The oracle does not go through the options path: it encodes with the
/// codec at quality 90 and splices the sRGB profile with the unchanged helper.
#[test]
fn default_options_are_byte_identical_to_the_pre_options_export() {
    let dir = Dir::new();
    let (w, h) = (96, 64);
    let render = photo(w, h);
    let src = source(&dir);

    let mut expected = Vec::new();
    let rgb: Vec<u8> = render
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut expected, 90)
        .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
        .unwrap();
    insert_jpeg_icc(&mut expected, output_profile().icc_bytes()).unwrap();

    let old = dir.join("old.jpg");
    export_rgba(w, h, &render, ExportFormat::Jpeg, &old).unwrap();
    assert_eq!(std::fs::read(&old).unwrap(), expected, "export_rgba");

    let old_report = dir.join("old-report.jpg");
    export_rgba_with_report(
        w,
        h,
        &render,
        ExportFormat::Jpeg,
        &old_report,
        MetadataPolicy::Strip(&src),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(&old_report).unwrap(),
        expected,
        "export_rgba_with_report"
    );

    let new = write(
        &dir,
        "new.jpg",
        (w, h),
        &render,
        &ExportOptions::default(),
        None,
    );
    assert_eq!(std::fs::read(&new).unwrap(), expected, "default options");

    for format in [ExportFormat::Png, ExportFormat::Jpeg] {
        let (a, b) = (dir.join("a.out"), dir.join("b.out"));
        let _ = (std::fs::remove_file(&a), std::fs::remove_file(&b));
        export_rgba_with_report(w, h, &render, format, &a, MetadataPolicy::Strip(&src)).unwrap();
        export_rgba_with_options(
            w,
            h,
            &render,
            format,
            &b,
            MetadataPolicy::Strip(&src),
            &ExportOptions::default(),
            None,
        )
        .unwrap();
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "{format:?}"
        );
    }
}

#[test]
fn the_streaming_writers_honour_quality_and_refuse_what_they_cannot_do() {
    let dir = Dir::new();
    let src = source(&dir);
    let (w, h) = (128u32, 96u32);
    let render = photo(w, h);
    let png = dir.join("p.png");
    {
        let rgb: Vec<u8> = render
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        image::codecs::png::PngEncoder::new(std::fs::File::create(&png).unwrap())
            .write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
    }
    let decoded = fotella_image::decode_working_file(&png).unwrap();
    let governor = MemoryGovernor::new(1 << 30).unwrap();
    let size = |q: u8, name: &str| {
        let out = dir.join(name);
        export_linear_with_options(
            &decoded.image,
            &decoded.source,
            ExportFormat::Jpeg,
            &out,
            MetadataPolicy::Strip(&src),
            &governor,
            &ExportOptions {
                jpeg_quality: q,
                ..Default::default()
            },
        )
        .unwrap();
        std::fs::metadata(out).unwrap().len()
    };
    assert!(size(95, "l95.jpg") > size(50, "l50.jpg"));

    let plain = dir.join("plain.jpg");
    export_linear(
        &decoded.image,
        &decoded.source,
        ExportFormat::Jpeg,
        &plain,
        MetadataPolicy::Strip(&src),
        &governor,
    )
    .unwrap();
    let dflt = dir.join("dflt.jpg");
    export_linear_with_options(
        &decoded.image,
        &decoded.source,
        ExportFormat::Jpeg,
        &dflt,
        MetadataPolicy::Strip(&src),
        &governor,
        &ExportOptions::default(),
    )
    .unwrap();
    assert_eq!(std::fs::read(plain).unwrap(), std::fs::read(dflt).unwrap());

    let refused = dir.join("refused.jpg");
    let err = export_linear_with_options(
        &decoded.image,
        &decoded.source,
        ExportFormat::Jpeg,
        &refused,
        MetadataPolicy::Strip(&src),
        &governor,
        &ExportOptions {
            resize_long_edge: Some(64),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(matches!(
        err,
        ExportError::OptionUnsupported {
            option: "resize_long_edge",
            ..
        }
    ));
    assert!(!refused.exists());
}
