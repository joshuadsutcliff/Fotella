//! The TIFF family behind the still decoder contract, on hand-built fixtures.
//!
//! Every fixture is written by `support/tiff.rs` from the baseline tags, so
//! the samples, profile and orientation under test are the ones this file
//! wrote, not ones the decoder's own encoder produced.

#[path = "support/tiff.rs"]
mod tiff;

use fotella_core::{MemoryGovernor, MemoryKind};
use fotella_image::tiled::TileSource;
use fotella_image::{
    decode_source_bytes, decode_source_file_governed, probe_source_file, BuiltinProfile,
    DeclaredColour, DiagnosticKind, ImageError, InputColour, NativeSamples, Profile, SourceColour,
    SourceFamily,
};
use tiff::{Samples, Tiff};

fn temp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fotella-tiff-family-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// A 16-bit RGB ramp of `w * h` pixels whose samples step by 257 + 1, so
/// almost no two adjacent samples share their high byte's value and low
/// byte.
fn ramp16(w: u32, h: u32) -> Vec<u16> {
    (0..w * h * 3).map(|i| (i * 258 % 65536) as u16).collect()
}

#[test]
fn sixteen_bit_samples_reach_the_contract_unnarrowed() {
    let samples = vec![0x8000, 0x8080, 0x80ff, 0x0001, 0xffff, 0x0000];
    let bytes = Tiff::rgb16(2, 1, samples.clone()).encode();
    let source = decode_source_bytes(&bytes, "ramp.tif").unwrap();

    assert_eq!(source.metadata.family, SourceFamily::Tiff);
    assert_eq!(source.metadata.bits_per_sample, 16);
    assert_eq!(source.metadata.channels, 3);
    assert!(!source.metadata.alpha);
    let raster = source.raster().unwrap();
    assert_eq!(raster.samples(), &NativeSamples::U16(samples));
    assert_eq!(
        source.metadata.colour,
        InputColour::Raster(SourceColour::AssumedSrgb)
    );
    let assumed: Vec<&str> = source
        .diagnostics
        .iter()
        .filter(|d| d.kind == DiagnosticKind::Assumption)
        .map(|d| d.text.as_str())
        .collect();
    assert!(
        assumed.contains(&"no embedded ICC profile; the samples are taken as sRGB"),
        "{assumed:?}"
    );
}

#[test]
fn an_eight_bit_tiff_reports_eight_bits() {
    let bytes = Tiff {
        samples: Samples::U8(vec![10, 20, 30]),
        ..Tiff::rgb16(1, 1, vec![])
    }
    .encode();
    let source = decode_source_bytes(&bytes, "eight.tif").unwrap();
    assert_eq!(source.metadata.bits_per_sample, 8);
    assert_eq!(
        source.raster().unwrap().samples(),
        &NativeSamples::U8(vec![10, 20, 30])
    );
}

#[test]
fn a_tagged_tiff_carries_exactly_its_profile() {
    for which in [BuiltinProfile::DisplayP3, BuiltinProfile::Srgb] {
        let p = Profile::builtin(which);
        let bytes = Tiff {
            icc: Some(p.icc_bytes().to_vec()),
            ..Tiff::rgb16(2, 2, ramp16(2, 2))
        }
        .encode();
        let source = decode_source_bytes(&bytes, "tagged.tif").unwrap();
        assert_eq!(
            source.metadata.colour,
            InputColour::Raster(SourceColour::Embedded(p.info().clone())),
            "{which:?}"
        );
        assert_eq!(
            source.raster().unwrap().profile().unwrap().icc_bytes(),
            p.icc_bytes()
        );
        assert!(
            !source
                .diagnostics
                .iter()
                .any(|d| d.text.contains("taken as sRGB")),
            "a tagged file must not report the sRGB assumption"
        );
    }
}

#[test]
fn an_unreadable_profile_tag_is_refused_not_dropped() {
    let mut bytes = Tiff {
        icc: Some(vec![1; 200]),
        ..Tiff::rgb16(1, 1, vec![1, 2, 3])
    }
    .encode();
    // Point the ICC entry's offset past the end of the file. The entry is
    // the IFD's last; its value field is the 8 bytes before the 4-byte next
    // IFD pointer.
    let n = bytes.len();
    bytes[n - 8..n - 4].copy_from_slice(&(n as u32 + 100).to_le_bytes());
    let err = decode_source_bytes(&bytes, "broken.tif").unwrap_err();
    assert!(matches!(err, ImageError::Colour { .. }), "{err}");
    assert!(err.to_string().contains("outside the file"), "{err}");

    // A profile that is present but is not ICC is refused too.
    let junk = Tiff {
        icc: Some(vec![7; 300]),
        ..Tiff::rgb16(1, 1, vec![1, 2, 3])
    }
    .encode();
    let err = decode_source_bytes(&junk, "junk.tif").unwrap_err();
    assert!(matches!(err, ImageError::Colour { .. }), "{err}");

    let path = temp("broken.tif", &bytes);
    let facts = probe_source_file(&path).unwrap();
    assert!(
        matches!(&facts.colour, DeclaredColour::Refused(r) if r.contains("outside the file")),
        "{:?}",
        facts.colour
    );
}

#[test]
fn orientation_is_applied_in_display_order() {
    // Display 2 x 3; orientation 6 stores it as 3 x 2, display (x, y) at
    // stored (y, w - 1 - x) (the EXIF definition, as in decode.rs's tests).
    let (w, h) = (2u32, 3u32);
    let (sw, sh) = (h, w);
    let mut stored = vec![0u16; (sw * sh * 3) as usize];
    let mut expected = vec![0u16; (w * h * 3) as usize];
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = (y, w - 1 - x);
            let value = [1000 * x as u16 + 7, 1000 * y as u16 + 9, 0x8080];
            let si = ((sy * sw + sx) * 3) as usize;
            stored[si..si + 3].copy_from_slice(&value);
            let di = ((y * w + x) * 3) as usize;
            expected[di..di + 3].copy_from_slice(&value);
        }
    }
    let bytes = Tiff {
        orientation: Some(6),
        ..Tiff::rgb16(sw, sh, stored)
    }
    .encode();
    let source = decode_source_bytes(&bytes, "rotated.tif").unwrap();
    assert_eq!((source.metadata.width, source.metadata.height), (w, h));
    assert_eq!(source.metadata.orientation, 6);
    assert!(source.metadata.orientation_applied);
    assert_eq!(
        source.raster().unwrap().samples(),
        &NativeSamples::U16(expected)
    );
}

#[test]
fn sixteen_bit_alpha_and_grey_keep_their_depth() {
    let governor = MemoryGovernor::new(1 << 24).unwrap();
    let rgba = Tiff {
        channels: 4,
        ..Tiff::rgb16(1, 1, vec![1, 2, 3, 40000])
    }
    .encode();
    let source = decode_source_bytes(&rgba, "alpha.tif").unwrap();
    assert!(source.metadata.alpha);
    let (img, _lease) = source.raster().unwrap().to_working(&governor).unwrap();
    assert_eq!(img.pixels()[0][3], 40000.0 / 65535.0);

    let grey = Tiff {
        channels: 1,
        ..Tiff::rgb16(2, 1, vec![0x8000, 0x8080])
    }
    .encode();
    let source = decode_source_bytes(&grey, "grey.tif").unwrap();
    assert_eq!(
        (source.metadata.channels, source.metadata.bits_per_sample),
        (1, 16)
    );
    let (img, _lease) = source.raster().unwrap().to_working(&governor).unwrap();
    let [a, b] = [img.pixels()[0], img.pixels()[1]];
    assert!(a[0] == a[1] && a[1] == a[2]);
    assert_ne!(a[0], b[0], "0x8000 and 0x8080 must stay distinct in grey");

    // `image` 0.25.10 refuses 16-bit grey with alpha in TIFF; the contract
    // passes that on as a decode error rather than guessing.
    let grey_alpha = Tiff {
        channels: 2,
        ..Tiff::rgb16(1, 1, vec![1, 2])
    }
    .encode();
    assert!(matches!(
        decode_source_bytes(&grey_alpha, "ga.tif").unwrap_err(),
        ImageError::Decode { .. }
    ));
}

#[test]
fn psd_and_disabled_families_are_refused_by_name() {
    let mut psd = b"8BPS".to_vec();
    psd.extend_from_slice(&[
        0, 1, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 1, 0, 8, 0, 3,
    ]);
    let err = decode_source_bytes(&psd, "layers.psd").unwrap_err();
    assert!(
        matches!(&err, ImageError::UnsupportedFormat { format, .. } if format == "PSD"),
        "{err}"
    );
    assert!(
        err.to_string().contains("until a tested decoder is chosen"),
        "{err}"
    );
    let path = temp("layers.psd", &psd);
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    assert!(matches!(
        decode_source_file_governed(&path, &governor).unwrap_err(),
        ImageError::UnsupportedFormat { .. }
    ));
    assert!(matches!(
        probe_source_file(&path).unwrap_err(),
        ImageError::UnsupportedFormat { .. }
    ));
    assert!(governor.snapshot().is_settled());

    // BMP magic: `image` may link a BMP codec through feature unification,
    // but the contract has not enabled the family.
    let mut bmp = b"BM".to_vec();
    bmp.resize(64, 0);
    let err = decode_source_bytes(&bmp, "old.bmp").unwrap_err();
    assert!(
        matches!(&err, ImageError::UnsupportedFormat { reason, .. } if reason.contains("JPEG, PNG, TIFF and WebP only")),
        "{err}"
    );
}

#[test]
fn governed_decode_and_conversion_hold_exact_leases() {
    let (w, h) = (37u32, 23u32);
    let p3 = Profile::builtin(BuiltinProfile::DisplayP3);
    let bytes = Tiff {
        icc: Some(p3.icc_bytes().to_vec()),
        ..Tiff::rgb16(w, h, ramp16(w, h))
    }
    .encode();
    let path = temp("leased.tif", &bytes);
    let native = u64::from(w * h) * 6;
    let bound = bytes.len() as u64 + 2 * native;

    let short = MemoryGovernor::new(bound - 1).unwrap();
    let err = decode_source_file_governed(&path, &short).unwrap_err();
    assert!(matches!(err, ImageError::Memory { .. }), "{err}");
    assert!(short.snapshot().is_settled());

    let governor = MemoryGovernor::new(1 << 24).unwrap();
    let source = decode_source_file_governed(&path, &governor).unwrap();
    assert_eq!(source.leased_bytes(), native);
    assert_eq!(governor.active_bytes_for(MemoryKind::Decode), native);
    let raster = source.raster().unwrap();
    let (img, lease) = raster.to_working(&governor).unwrap();
    assert_eq!(lease.bytes(), u64::from(w * h) * 16);
    assert_eq!(governor.active_bytes_for(MemoryKind::CpuScratch), 0);

    // The tile source converts the same native samples to the same bits.
    let mut tiles = raster.tile_source().unwrap();
    assert_eq!(tiles.dimensions(), (w, h));
    let edge = 16u32;
    for ty in 0..h.div_ceil(edge) {
        for tx in 0..w.div_ceil(edge) {
            let iw = (w - tx * edge).min(edge) as usize;
            let ih = (h - ty * edge).min(edge) as usize;
            let mut tile = vec![[0.0f32; 4]; (edge * edge) as usize];
            tiles.fill_tile(edge, tx, ty, iw, ih, &mut tile).unwrap();
            for row in 0..ih {
                for col in 0..iw {
                    let x = tx * edge + col as u32;
                    let y = ty * edge + row as u32;
                    let want = img.pixels()[(y * w + x) as usize];
                    let got = tile[row * edge as usize + col];
                    assert_eq!(
                        got.map(f32::to_bits),
                        want.map(f32::to_bits),
                        "pixel ({x}, {y})"
                    );
                }
            }
        }
    }
    drop((img, lease, tiles));
    drop(source);
    assert!(governor.snapshot().is_settled());
}

#[test]
fn the_header_probe_reports_depth_and_declared_colour() {
    let p3 = Profile::builtin(BuiltinProfile::DisplayP3);
    let tagged = temp(
        "tagged.tif",
        &Tiff {
            icc: Some(p3.icc_bytes().to_vec()),
            ..Tiff::rgb16(3, 2, ramp16(3, 2))
        }
        .encode(),
    );
    let facts = probe_source_file(&tagged).unwrap();
    assert_eq!(facts.family, SourceFamily::Tiff);
    assert_eq!((facts.width, facts.height), (3, 2));
    assert_eq!((facts.bits_per_sample, facts.channels), (16, 3));
    assert_eq!(facts.colour, DeclaredColour::Embedded(p3.info().clone()));
    println!("probe: {}", facts.colour.label());

    let untagged = temp("untagged.tif", &Tiff::rgb16(1, 1, vec![1, 2, 3]).encode());
    assert_eq!(
        probe_source_file(&untagged).unwrap().colour,
        DeclaredColour::None
    );
}
