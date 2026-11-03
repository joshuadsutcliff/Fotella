//! Photos that carry metadata, for tests and for `examples/metadata.rs`.
//!
//! Each fixture is a real JPEG or PNG with an EXIF block naming a camera and a
//! capture date, and an XMP packet with a caption, so an export can be checked
//! from the written bytes for what it kept or stripped.

use std::io::Write;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};

/// The EXIF capture date, without its NUL.
pub const DATE: &[u8] = b"2026:10:17 12:34:56";
pub const CAMERA: &[u8] = b"FotellaCam";
pub const XMP: &[u8] = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:description>Fotella fixture caption</dc:description></rdf:Description></rdf:RDF></x:xmpmeta>"#;

/// Write `dir/name`, a `.png` or else a JPEG, with EXIF and XMP.
pub fn write_photo(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let (w, h) = (64, 48);
    let seed = name.bytes().fold(0u8, u8::wrapping_add);
    let rgb: Vec<u8> = (0..w * h)
        .flat_map(|i| [(i % w * 4) as u8, (i / w * 5) as u8, seed])
        .collect();
    let mut bytes = Vec::new();
    let path = dir.join(name);
    if name.ends_with(".png") {
        let mut enc = PngEncoder::new(&mut bytes);
        enc.set_exif_metadata(exif()).map_err(err)?;
        enc.write_image(&rgb, w, h, ExtendedColorType::Rgb8)
            .map_err(err)?;
        let mut data = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        data.extend_from_slice(XMP);
        // After IHDR (8 byte signature, 25 byte chunk), ahead of the pixels.
        bytes.splice(33..33, png_chunk(b"iTXt", &data));
    } else {
        let mut enc = JpegEncoder::new_with_quality(&mut bytes, 90);
        enc.set_exif_metadata(exif()).map_err(err)?;
        enc.encode(&rgb, w, h, ExtendedColorType::Rgb8)
            .map_err(err)?;
        let mut app1 = vec![0xff, 0xe1];
        let header = b"http://ns.adobe.com/xap/1.0/\0";
        app1.extend_from_slice(&((2 + header.len() + XMP.len()) as u16).to_be_bytes());
        app1.extend_from_slice(header);
        app1.extend_from_slice(XMP);
        bytes.splice(2..2, app1);
    }
    std::fs::File::create_new(&path)?.write_all(&bytes)?;
    Ok(path)
}

/// Write `dir/name`, a JPEG whose EXIF holds `taken` (without its NUL) as
/// `DateTimeOriginal` (0x9003) in the Exif sub-IFD that IFD0's 0x8769 points
/// at.
pub fn write_photo_taken(dir: &Path, name: &str, taken: &[u8]) -> std::io::Result<PathBuf> {
    let (w, h) = (16, 12);
    let rgb = vec![128u8; (w * h * 3) as usize];
    let value: Vec<u8> = [taken, b"\0"].concat();
    // Header 8, IFD0 at 8 (18 bytes), sub-IFD at 26 (18 bytes), data at 44.
    let (sub_at, data_at) = (26u32, 44u32);
    let mut e = b"II".to_vec();
    e.extend_from_slice(&42u16.to_le_bytes());
    e.extend_from_slice(&8u32.to_le_bytes());
    e.extend_from_slice(&1u16.to_le_bytes());
    e.extend_from_slice(&0x8769u16.to_le_bytes());
    e.extend_from_slice(&4u16.to_le_bytes());
    e.extend_from_slice(&1u32.to_le_bytes());
    e.extend_from_slice(&sub_at.to_le_bytes());
    e.extend_from_slice(&0u32.to_le_bytes());
    e.extend_from_slice(&1u16.to_le_bytes());
    e.extend_from_slice(&0x9003u16.to_le_bytes());
    e.extend_from_slice(&2u16.to_le_bytes());
    e.extend_from_slice(&(value.len() as u32).to_le_bytes());
    if value.len() <= 4 {
        let mut inline = value.clone();
        inline.resize(4, 0);
        e.extend_from_slice(&inline);
    } else {
        e.extend_from_slice(&data_at.to_le_bytes());
    }
    e.extend_from_slice(&0u32.to_le_bytes());
    if value.len() > 4 {
        e.extend_from_slice(&value);
    }
    let mut bytes = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut bytes, 90);
    enc.set_exif_metadata(e).map_err(err)?;
    enc.encode(&rgb, w, h, ExtendedColorType::Rgb8)
        .map_err(err)?;
    let path = dir.join(name);
    std::fs::File::create_new(&path)?.write_all(&bytes)?;
    Ok(path)
}

fn err(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

/// A little-endian TIFF block with Make and DateTime in IFD0.
fn exif() -> Vec<u8> {
    let make: Vec<u8> = [CAMERA, b"\0"].concat();
    let date: Vec<u8> = [DATE, b"\0"].concat();
    let data_at = 8 + 2 + 2 * 12 + 4;
    let mut e = b"II".to_vec();
    e.extend_from_slice(&42u16.to_le_bytes());
    e.extend_from_slice(&8u32.to_le_bytes());
    e.extend_from_slice(&2u16.to_le_bytes());
    for (tag, value, at) in [
        (0x010f_u16, &make, data_at),
        (0x0132, &date, data_at + make.len()),
    ] {
        e.extend_from_slice(&tag.to_le_bytes());
        e.extend_from_slice(&2u16.to_le_bytes());
        e.extend_from_slice(&(value.len() as u32).to_le_bytes());
        e.extend_from_slice(&(at as u32).to_le_bytes());
    }
    e.extend_from_slice(&0u32.to_le_bytes());
    e.extend_from_slice(&make);
    e.extend_from_slice(&date);
    e
}

/// A PNG chunk: length, type, data, CRC-32 over type and data.
pub fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut c = (data.len() as u32).to_be_bytes().to_vec();
    c.extend_from_slice(kind);
    c.extend_from_slice(data);
    let crc = c[4..].iter().fold(!0u32, |mut crc, &b| {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
        crc
    });
    c.extend_from_slice(&(!crc).to_be_bytes());
    c
}
