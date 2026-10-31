//! Increment 8 acceptance: `display_patch_set_matches_monitor_transform`.
//!
//! End to end through the shipped binary. The test writes an untagged sRGB
//! patch image, opens it in the app's lightbox with an edit script, and reads
//! back three things the app produced:
//!
//! 1. The surface declaration the app read from its live window's
//!    `CAMetalLayer` (`EDIT surface ...`), not one stated by the test.
//! 2. The display rows the app reports (`EDIT ... display ...`): managed or
//!    the sRGB fallback with its reason.
//! 3. A scripted screenshot, which iced renders into a texture of the
//!    swapchain's format and reads back: the bytes the surface receives.
//!
//! It fails when the report and the evidence disagree (a managed claim with no
//! recorded compositor measurement covering the declaration, or a fallback
//! whose reason does not name the platform), or when the screenshot's patches
//! are not what the reported target predicts. On a fallback the patches must
//! be the sRGB values unchanged and must not be the live monitor transform's
//! values; on a managed path the reverse.
//!
//! What it does not reach: the compositor after the layer and the light the
//! panel emits. Those need a capture of the composited screen or an
//! instrument reading on a display whose profile differs from sRGB, which is
//! the recorded gate in `fotella_ui::surface::COMPOSITOR_OBSERVATIONS`.
//!
//! It needs a window server, a display and permission to open a window, so it
//! is ignored in headless runs and listed as ignored, not passed:
//! `cargo test -p fotella-app --test display_e2e -- --ignored --nocapture`.
//! Run that way, a missing window or display is a failure.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

use fotella_core::MemoryGovernor;
use fotella_image::display::{platform_source, DisplayTransform};
use fotella_image::Profile;
use fotella_ui::surface::{COMPOSITOR_OBSERVATIONS, PLATFORM};

/// The sRGB patches, 160 pixels square each. White and 128 grey are kept for
/// parity with the spike's patch file but are not checked: they merge with the
/// app's own white and grey.
const PATCHES: [[u8; 3]; 8] = [
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [255, 255, 255],
    [128, 128, 128],
    [64, 64, 64],
    [200, 100, 50],
    [30, 180, 220],
];

/// Patches that do not occur in the app's chrome, so a colour count finds them.
const CHECKED: [usize; 6] = [0, 1, 2, 5, 6, 7];

/// A colour covering at least this many pixels of the 1400 x 900 shot is a
/// patch, not chrome or an edge.
const PATCH_PIXELS: usize = 15_000;

fn write_patches(path: &Path) {
    const EDGE: u32 = 160;
    let width = EDGE * PATCHES.len() as u32;
    let img =
        image::RgbImage::from_fn(width, EDGE, |x, _| image::Rgb(PATCHES[(x / EDGE) as usize]));
    img.save(path).expect("write patches");
}

/// Every RGB colour in `png` with its pixel count.
fn colour_counts(png: &Path) -> HashMap<[u8; 3], usize> {
    let shot = image::open(png)
        .unwrap_or_else(|e| panic!("read {}: {e}", png.display()))
        .to_rgba8();
    let mut counts = HashMap::new();
    for p in shot.pixels() {
        *counts.entry([p[0], p[1], p[2]]).or_insert(0) += 1;
    }
    counts
}

/// The patches encoded by `transform`, from sRGB, as the hand-off does.
fn predicted(transform: &DisplayTransform) -> Vec<[u8; 3]> {
    let srgb: Vec<u8> = PATCHES
        .iter()
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    let frame = transform
        .encode_srgb8(&governor, PATCHES.len() as u32, 1, &srgb)
        .expect("encode patches");
    frame.rgba().chunks(4).map(|p| [p[0], p[1], p[2]]).collect()
}

#[test]
#[ignore = "end to end: needs a window server, a display and permission to open a window; run with \
            cargo test -p fotella-app --test display_e2e -- --ignored --nocapture"]
fn display_patch_set_matches_monitor_transform() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("display_e2e");
    let _ = std::fs::remove_dir_all(&dir);
    let photos = dir.join("patches");
    std::fs::create_dir_all(&photos).unwrap();
    write_patches(&photos.join("patches.png"));
    let first = dir.join("first.png");
    let last = dir.join("last.png");
    // The surface is read at startup and after each render, and a changed
    // verdict re-renders. The second screenshot follows at least one read
    // after a settled render, so it shows the path the final rows describe.
    let script = format!(
        "open=0,perf,screenshot={},perf,screenshot={},perf",
        first.display(),
        last.display()
    );
    let out = Command::new(env!("CARGO_BIN_EXE_fotella"))
        .arg(&photos)
        .args(["--index", &dir.join("idx.sqlite").display().to_string()])
        .args(["--thumbs", &dir.join("thumbs").display().to_string()])
        .args([
            "--settings",
            &dir.join("settings.json").display().to_string(),
        ])
        .args(["--prefs", &dir.join("prefs.json").display().to_string()])
        .args(["--window", "1400x900"])
        .args(["--edit-script", &script])
        .output()
        .expect("run the app");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("EDIT done"),
        "the app did not finish its script (a missing window or display is a failure here):\n\
         status {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status
    );

    // 1. The declaration, from the live layer.
    let surface = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("EDIT surface "))
        .unwrap_or_else(|| panic!("the app never read its surface declaration:\n{stdout}"));
    println!("surface: {surface}");
    assert!(
        surface.starts_with("Surface: "),
        "the surface was not readable: {surface}"
    );

    // 2. The final report rows.
    let rows: Vec<&str> = stdout
        .lines()
        .filter_map(|l| l.split_once(" display ").map(|(_, r)| r))
        .filter(|r| {
            r.starts_with("Display: ")
                || r.starts_with("Display transform: ")
                || r.starts_with("Grid ")
        })
        .collect();
    let display = *rows
        .iter()
        .rev()
        .find(|r| r.starts_with("Display: "))
        .unwrap_or_else(|| panic!("no display row:\n{stdout}"));
    let transform_row = *rows
        .iter()
        .rev()
        .find(|r| r.starts_with("Display transform: "))
        .unwrap();
    let grid = *rows
        .iter()
        .rev()
        .find(|r| r.starts_with("Grid thumbnails: "))
        .unwrap();
    println!("{display}\n{transform_row}\n{grid}");
    let managed = display.starts_with("Display: managed (");
    // A recorded measurement for this platform and the pixel format the live
    // layer declared, not any entry in the table.
    let covered = COMPOSITOR_OBSERVATIONS.iter().any(|o| {
        let format = fotella_ui::surface::SurfaceDeclaration {
            layer_class: String::new(),
            pixel_format: o.key().pixel_format,
            colorspace: None,
            extended_dynamic_range: false,
            window_colorspace: None,
            display: None,
        }
        .pixel_format_name();
        o.key().platform == PLATFORM && surface.contains(&format!(" {format},"))
    });
    if managed {
        assert!(
            covered,
            "the app reports a managed path, but no compositor measurement is recorded: {display}"
        );
        assert!(grid.starts_with("Grid thumbnails: unmanaged"), "{grid}");
    } else {
        assert!(
            display.starts_with(&format!("Display: sRGB fallback ({PLATFORM}: ")),
            "a fallback must name the platform: {display}"
        );
        if !covered && surface.contains("layer colorspace nil") {
            assert!(
                display.contains("the compositor step is unmeasured"),
                "with no measurement the reason must name the compositor step: {display}"
            );
        }
    }
    assert!(
        !transform_row.contains("refused"),
        "a frame was refused: {transform_row}"
    );

    // 3. What the surface received, against the reported target's prediction
    //    and against the other target's.
    let srgb = DisplayTransform::srgb_fallback("e2e");
    let source = platform_source();
    let monitor = source
        .main_display()
        .and_then(|d| source.profile_bytes(d).map(|b| (d, b)))
        .ok()
        .and_then(|(_, bytes)| DisplayTransform::for_profile(Profile::parse(&bytes).ok()?).ok());
    let (expected, other) = match (&monitor, managed) {
        (Some(m), true) => (predicted(m), Some(predicted(&srgb))),
        (None, true) => {
            panic!("managed, but the test cannot read the monitor profile to predict it")
        }
        (m, false) => (predicted(&srgb), m.as_ref().map(predicted)),
    };
    for (i, shot) in [(1, &first), (2, &last)] {
        let counts = colour_counts(shot);
        let mut big: Vec<_> = counts.iter().filter(|(_, &n)| n >= PATCH_PIXELS).collect();
        big.sort_by(|a, b| b.1.cmp(a.1));
        println!("screenshot {i}: {big:?}");
        if i == 1 {
            continue;
        }
        for &k in &CHECKED {
            let want = expected[k];
            let n = counts.get(&want).copied().unwrap_or(0);
            assert!(
                n >= PATCH_PIXELS,
                "patch {k} sRGB {:?}: expected {want:?} for the reported target, found {n} pixels",
                PATCHES[k]
            );
            if let Some(other) = &other {
                let not = other[k];
                if not != want {
                    let m = counts.get(&not).copied().unwrap_or(0);
                    println!("patch {k}: {want:?} {n} px; the other target's {not:?} {m} px");
                    assert!(
                        m < PATCH_PIXELS,
                        "patch {k}: the other target's value {not:?} covers {m} pixels"
                    );
                }
            }
        }
    }
}
