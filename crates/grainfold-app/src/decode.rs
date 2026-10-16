//! Stopgap decoder for the walking skeleton.
//!
//! `grainfold-thumb` owns thumbnails and their cache; this exists so the grid
//! shows real photos before that lands, and is the only thing to replace when
//! it does. It decodes, applies the EXIF orientation, and downscales to the
//! requested edge on the caller's (worker) thread.

use std::path::Path;

use grainfold_ui::loader::{Decoded, Loader};
use image::{DynamicImage, ImageDecoder, ImageReader};

pub struct ImageLoader;

impl Loader for ImageLoader {
    fn load(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
        decode(path, max_edge).map_err(|e| e.to_string())
    }
}

fn decode(path: &Path, max_edge: u32) -> image::ImageResult<Decoded> {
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
        let d = ImageLoader.load(&p, 256).unwrap();
        assert_eq!((d.width, d.height), (256, 128));
        assert_eq!(d.rgba.len(), 256 * 128 * 4);
        // Small images are not upscaled.
        let d = ImageLoader.load(&p, 4096).unwrap();
        assert_eq!((d.width, d.height), (1000, 500));

        let bad = dir.join("bad.jpg");
        std::fs::write(&bad, b"not a jpeg").unwrap();
        assert!(ImageLoader.load(&bad, 256).is_err());
        assert!(ImageLoader.load(&dir.join("missing.jpg"), 256).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
