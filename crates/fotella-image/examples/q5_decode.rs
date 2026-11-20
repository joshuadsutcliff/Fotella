// Temporary, uncommitted. Usage: q5_decode <worker_exe> <in_path> <out_png>
// Prints one JSON line. RAW: IsolatedRawDecoder -> develop_as_shot -> to_srgb8.
// Other: decode_working_file -> to_srgb8.
use fotella_image::raw::develop_as_shot;
use std::path::Path;

fn save(w: u32, h: u32, rgba: &[u8], out: &str) -> Result<(), String> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for p in rgba.chunks_exact(4) {
        rgb.extend_from_slice(&p[..3]);
    }
    let mut enc = image::codecs::png::PngEncoder::new_with_quality(
        std::io::BufWriter::new(std::fs::File::create(out).map_err(|e| e.to_string())?),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::NoFilter,
    );
    use image::ImageEncoder;
    enc.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (worker, inp, out) = (&a[1], &a[2], &a[3]);
    let ext = Path::new(inp)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let raw = !["jpg", "jpeg", "png", "tif", "tiff", "heic", "heif"].contains(&ext.as_str());
    let r: Result<(u32, u32, String), String> = (|| {
        if raw {
            let tmpf = format!("{out}.frame");
            let st = std::process::Command::new(worker)
                .args(["decode", inp, &tmpf, "400000000"])
                .output()
                .map_err(|e| e.to_string())?;
            if !st.status.success() {
                let _ = std::fs::remove_file(&tmpf);
                return Err(format!(
                    "rawdecode: {}",
                    String::from_utf8_lossy(&st.stderr).trim()
                ));
            }
            let frame = fotella_image::raw::wire::read_frame(
                &mut std::io::BufReader::new(
                    std::fs::File::open(&tmpf).map_err(|e| e.to_string())?,
                ),
                400_000_000,
            )
            .map_err(|e| format!("read_frame: {e}"));
            let _ = std::fs::remove_file(&tmpf);
            let frame = frame?;
            let (img, recipe) =
                develop_as_shot(&frame, "q5").map_err(|e| format!("develop: {e}"))?;
            let rgba = img.to_srgb8();
            save(img.width(), img.height(), &rgba, out)?;
            Ok((
                img.width(),
                img.height(),
                format!("rawler develop_as_shot orient={}", recipe.orientation),
            ))
        } else {
            let wd = fotella_image::decode_working_file(inp).map_err(|e| format!("decode: {e}"))?;
            let rgba = wd.image.to_srgb8();
            save(wd.image.width(), wd.image.height(), &rgba, out)?;
            Ok((
                wd.image.width(),
                wd.image.height(),
                format!(
                    "decode_working_file orient={} src={:?}",
                    wd.orientation, wd.source
                )
                .chars()
                .take(80)
                .collect(),
            ))
        }
    })();
    match r {
        Ok((w, h, d)) => println!("{{\"ok\":true,\"w\":{w},\"h\":{h},\"how\":{:?}}}", d),
        Err(e) => println!("{{\"ok\":false,\"err\":{:?}}}", e),
    }
}
