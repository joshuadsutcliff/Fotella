//! Orientation-aware decode for the lightbox and for thumbnail cache misses.
//!
//! `grainfold_image::decode_file` does not apply the EXIF orientation yet, so
//! a portrait photo shot on a rotated camera would come out sideways. Until it
//! does, the app decodes here: decode, downscale to the requested edge, then
//! rotate, all on the caller's (worker) thread.

use std::path::Path;

use grainfold_ui::loader::Decoded;
use image::{DynamicImage, ImageDecoder, ImageReader};

/// Decode `path` to RGBA8 no larger than `max_edge` on either side, with the
/// EXIF orientation applied. Smaller images are not upscaled.
pub fn decode(path: &Path, max_edge: u32) -> Result<Decoded, String> {
    decode_image(path, max_edge).map_err(|e| e.to_string())
}

fn decode_image(path: &Path, max_edge: u32) -> image::ImageResult<Decoded> {
    let mut decoder = ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    if img.width() > max_edge || img.height() > max_edge {
        img = img.thumbnail(max_edge, max_edge);
    }
    img.apply_orientation(orientation);
    let rgba = img.into_rgba8();
    Ok(Decoded { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscales_to_the_edge_and_reports_failures() {
        let dir = std::env::temp_dir().join(format!("gf-decode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("wide.png");
        image::RgbaImage::new(1000, 500).save(&p).unwrap();
        let d = decode(&p, 256).unwrap();
        assert_eq!((d.width, d.height), (256, 128));
        assert_eq!(d.rgba.len(), 256 * 128 * 4);
        // Small images are not upscaled.
        let d = decode(&p, 4096).unwrap();
        assert_eq!((d.width, d.height), (1000, 500));

        let bad = dir.join("bad.jpg");
        std::fs::write(&bad, b"not a jpeg").unwrap();
        assert!(decode(&bad, 256).is_err());
        assert!(decode(&dir.join("missing.jpg"), 256).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
