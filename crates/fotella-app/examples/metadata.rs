//! Make photos that carry metadata, and report what metadata a file carries.
//!
//! `cargo run -p fotella-app --example metadata -- make <dir> <name>...`
//! writes fixtures (a `.png` name makes a PNG, anything else a JPEG).
//! `cargo run -p fotella-app --example metadata -- probe <file>...` prints,
//! per file, whether it holds EXIF and XMP, read back through the decoder,
//! and the camera and date if the EXIF has them.

#[path = "../src/fixtures.rs"]
#[allow(dead_code)] // write_photo_taken serves the tests, not this example
mod fixtures;

use std::path::Path;

use image::ImageDecoder;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((verb, rest)) if verb == "make" && !rest.is_empty() => {
            let dir = Path::new(&rest[0]);
            std::fs::create_dir_all(dir)?;
            for name in &rest[1..] {
                println!("made {}", fixtures::write_photo(dir, name)?.display());
            }
        }
        Some((verb, files)) if verb == "probe" => {
            for f in files {
                let mut d = image::ImageReader::open(f)?
                    .with_guessed_format()?
                    .into_decoder()?;
                let (exif, xmp) = (d.exif_metadata()?, d.xmp_metadata()?);
                let has = |hay: &Option<Vec<u8>>, needle: &[u8]| {
                    hay.as_ref()
                        .is_some_and(|h| h.windows(needle.len()).any(|w| w == needle))
                };
                println!(
                    "{f}: exif={} xmp={} camera={} date={} caption={}",
                    exif.as_ref()
                        .map_or("none".into(), |e| format!("{}B", e.len())),
                    xmp.as_ref()
                        .map_or("none".into(), |x| format!("{}B", x.len())),
                    has(&exif, fixtures::CAMERA),
                    has(&exif, fixtures::DATE),
                    has(&xmp, b"Fotella fixture caption"),
                );
            }
        }
        _ => return Err("usage: metadata make <dir> <name>... | metadata probe <file>...".into()),
    }
    Ok(())
}
