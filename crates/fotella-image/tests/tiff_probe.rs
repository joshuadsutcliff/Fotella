//! What the pinned `image` 0.25.10 TIFF decoder itself returns, recorded so a
//! version change that alters it is caught here and not inside the decoder
//! contract.
//!
//! Observed at increment 10: 16-bit RGB, RGBA and grey come back at 16 bits;
//! orientation tag 274 is read; 16-bit grey with alpha is refused; and the
//! decoder returns no ICC profile even when tag 34675 is present, which is why
//! `source.rs` reads that tag itself. If `icc_profile()` starts returning the
//! profile, `source.rs` may use it and drop its own reader.

#[path = "support/tiff.rs"]
mod tiff;

use image::metadata::Orientation;
use image::{ColorType, DynamicImage, ImageDecoder, ImageReader};
use tiff::Tiff;

fn decoder(bytes: &[u8]) -> image::ImageResult<impl ImageDecoder + '_> {
    ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .unwrap()
        .into_decoder()
}

#[test]
fn image_tiff_decoder_behaviour_in_this_pin() {
    let p3 = fotella_image::Profile::builtin(fotella_image::BuiltinProfile::DisplayP3);
    let tagged = Tiff {
        icc: Some(p3.icc_bytes().to_vec()),
        orientation: Some(6),
        ..Tiff::rgb16(2, 1, vec![0x8000, 0x8080, 1, 65535, 0, 7])
    }
    .encode();
    let mut d = decoder(&tagged).unwrap();
    assert_eq!(d.color_type(), ColorType::Rgb16);
    assert_eq!(d.orientation().unwrap(), Orientation::Rotate90);
    assert_eq!(
        d.icc_profile().unwrap(),
        None,
        "image now returns the TIFF ICC profile; see this file's header"
    );
    let img = DynamicImage::from_decoder(d).unwrap();
    assert_eq!(
        img.into_rgb16().into_raw(),
        vec![0x8000, 0x8080, 1, 65535, 0, 7]
    );

    let rgba = Tiff {
        channels: 4,
        ..Tiff::rgb16(1, 1, vec![1, 2, 3, 40000])
    }
    .encode();
    assert_eq!(decoder(&rgba).unwrap().color_type(), ColorType::Rgba16);

    let grey = Tiff {
        channels: 1,
        ..Tiff::rgb16(2, 1, vec![1, 2])
    }
    .encode();
    assert_eq!(decoder(&grey).unwrap().color_type(), ColorType::L16);

    let grey_alpha = Tiff {
        channels: 2,
        ..Tiff::rgb16(1, 1, vec![1, 2])
    }
    .encode();
    assert!(decoder(&grey_alpha).is_err());
}
