//! Print what the platform display adapter finds: the main display, its
//! profile and the profile's transfer and gamut, the report rows the settings
//! panel shows, and the display-encoded bytes of a fixed patch set under the
//! sRGB fallback.
//!
//! The probe has no window, so it reads no surface declaration, and the
//! shipped compositor observation table is empty. It therefore resolves to the
//! sRGB fallback and never labels a display managed.
//!
//! `cargo run -p fotella-image --example display_probe [out.icc] [patches.png]`.
//! With a first path, the main display's ICC bytes are written there for
//! inspection. With a second, an untagged sRGB PNG of [`PATCHES`] is written
//! there, 160 pixels square each, for the app's lightbox read-back.

/// The sRGB-encoded patches the spike opens in the lightbox.
pub const PATCHES: [[u8; 3]; 8] = [
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [255, 255, 255],
    [128, 128, 128],
    [64, 64, 64],
    [200, 100, 50],
    [30, 180, 220],
];

use fotella_image::display::{platform_source, resolve_display, SurfacePassThrough};
use fotella_image::{LinearImage, Profile};

fn main() {
    let source = platform_source();
    println!("adapter: {}", source.name());
    match source.main_display() {
        Ok(d) => println!("main display: {d}"),
        Err(e) => println!("main display: {e}"),
    }
    // The probe has no window, so it reads no surface declaration, and the
    // shipped compositor observation table is empty. Nothing here supports a
    // managed label, so the verdict is unproven and the output is the sRGB
    // fallback with its reason.
    let surface = SurfacePassThrough::Unproven(
        "display_probe has no window, so no surface declaration is read, and the shipped compositor \
         observation table is empty"
            .into(),
    );
    let transform = resolve_display(source.as_ref(), None, &surface);
    let report = transform.report();
    println!("sRGB fallback report:");
    println!("  {}", report.display);
    println!("  {}", report.transform);
    // The monitor's profile bytes and character are an observation of the
    // monitor, not a presentation label.
    if let Ok(display) = source.main_display() {
        match source.profile_bytes(display) {
            Ok(bytes) => {
                match Profile::parse(&bytes) {
                    Ok(profile) => println!("monitor profile character: {}", profile.character()),
                    Err(e) => println!("monitor profile character: {e}"),
                }
                if let Some(out) = std::env::args().nth(1) {
                    std::fs::write(&out, &bytes).expect("write icc");
                    println!("wrote {} bytes to {out}", bytes.len());
                }
            }
            Err(e) => println!("monitor profile: {e}"),
        }
    }
    println!(
        "sRGB built-in: {}",
        Profile::builtin(fotella_image::BuiltinProfile::Srgb).character()
    );
    // Linear Rec.709 patches: the primaries, white, a mid grey and a dark grey.
    let patches: [[f32; 4]; 6] = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0, 1.0, 1.0, 1.0],
        [0.2140, 0.2140, 0.2140, 1.0],
        [0.0331, 0.0331, 0.0331, 1.0],
    ];
    let image = LinearImage::from_linear_rgba(6, 1, patches.to_vec()).expect("patches");
    let governor = fotella_core::MemoryGovernor::new(64 << 20).expect("governor");
    let frame = transform.encode(&governor, &image).expect("encode");
    for (p, out) in patches.iter().zip(frame.rgba().chunks(4)) {
        println!("linear {:?} -> display {:?}", &p[..3], &out[..3]);
    }
    let srgb: Vec<u8> = PATCHES
        .iter()
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    let shown = transform
        .encode_srgb8(&governor, PATCHES.len() as u32, 1, &srgb)
        .expect("encode sRGB patches");
    for (p, out) in PATCHES.iter().zip(shown.rgba().chunks(4)) {
        println!("sRGB {p:?} -> display {:?}", &out[..3]);
    }
    if let Some(out) = std::env::args().nth(2) {
        const EDGE: u32 = 160;
        let width = EDGE * PATCHES.len() as u32;
        let img =
            image::RgbImage::from_fn(width, EDGE, |x, _| image::Rgb(PATCHES[(x / EDGE) as usize]));
        img.save(&out).expect("write patches");
        println!("wrote {width}x{EDGE} patches to {out}");
    }
}
