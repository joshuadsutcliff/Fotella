//! Increment 8: the CPU display transform, tested against an independent
//! reference. This is not the increment's acceptance test. That is
//! `display_patch_set_matches_monitor_transform` in
//! `crates/fotella-app/tests/display_e2e.rs`, which runs the app's window and
//! checks what the surface receives.
//!
//! A patch set of linear Rec.709 working pixels goes through
//! [`DisplayTransform::encode`], the code the lightbox hand-off runs, and is
//! compared with the same patches encoded by an independent reference: the
//! published Rec.709-to-XYZ(D50) matrix, the inverse of the monitor
//! profile's colorant matrix, clipping to the encoding range, and the
//! inverse of the profile's transfer curves found by bisection. The reference
//! shares no code with the colour engine; it reads the profile's tags only.
//!
//! Tolerance: one 8-bit code value per channel, the rounding step of the
//! output. The negative controls run the same comparison on a skipped
//! transform (linear values quantised as they are) and on a transform whose
//! transfer is applied twice, and require both to miss the reference by more
//! than the tolerance, so the comparison is shown able to catch them.
//!
//! The live profile arm reads the main display's profile through ColorSync
//! and builds the transform from it directly. It makes no claim about the
//! surface or the compositor. It runs on macOS only. Elsewhere it is
//! `#[ignore]`d with the reason, which `cargo test` lists as ignored, not
//! passed. On macOS a missing profile is a failure, not a skip.

use fotella_core::MemoryGovernor;
use fotella_image::display::{
    covering, platform_source, profile_transform, resolve_display, source_for, DisplayId,
    DisplayProfileError, DisplayProfileSource, DisplayTarget, DisplayTracker, DisplayTransform,
    ObservationKey, SurfacePassThrough, COMPOSITOR_OBSERVATIONS, LUT_PROFILE_REFUSED, PLATFORM,
    PROFILE_TRANSFORM_IS_NOT_A_DISPLAY,
};
use fotella_image::{BuiltinProfile, LinearImage, MatrixShaper, Profile, RawCurve};

/// One 8-bit code value.
const TOLERANCE: u8 = 1;

/// Rec.709 / sRGB primaries, D65 white, Bradford-adapted to D50: the matrix
/// the ICC sRGB profile publishes. Columns are R, G, B.
const REC709_TO_XYZ_D50: [[f64; 3]; 3] = [
    [0.436_074_7, 0.385_064_9, 0.143_080_4],
    [0.222_504_5, 0.716_878_6, 0.060_616_9],
    [0.013_932_2, 0.097_104_5, 0.714_173_3],
];

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The patch set: a 17-step grey ramp, primaries and secondaries at full and
/// half drive, everyday colours, near-black, and out-of-gamut working values
/// (Display P3 red and a super-white) that both paths must clip.
fn patches() -> Vec<[f32; 4]> {
    let mut p = Vec::new();
    for k in 0..=16 {
        let v = srgb_to_linear(f64::from(k) / 16.0) as f32;
        p.push([v, v, v, 1.0]);
    }
    for drive in [1.0f32, 0.214] {
        for rgb in [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 0.0],
        ] {
            p.push([rgb[0] * drive, rgb[1] * drive, rgb[2] * drive, 1.0]);
        }
    }
    for srgb8 in [
        [194u8, 150, 130],
        [98, 122, 157],
        [87, 108, 67],
        [214, 126, 44],
        [3, 2, 1],
    ] {
        let l = srgb8.map(|c| srgb_to_linear(f64::from(c) / 255.0) as f32);
        p.push([l[0], l[1], l[2], 1.0]);
    }
    p.push([1.2249, -0.0421, -0.0196, 1.0]);
    p.push([1.5, 1.5, 1.5, 1.0]);
    p
}

/// A curve's encoded-to-linear value, evaluated from the raw tag.
fn curve_forward(curve: &RawCurve, x: f64) -> f64 {
    match curve {
        RawCurve::Sampled(t) if t.is_empty() => x,
        RawCurve::Sampled(t) if t.len() == 1 => x.powf(f64::from(t[0]) / 256.0),
        RawCurve::Sampled(t) => {
            let pos = x.clamp(0.0, 1.0) * (t.len() - 1) as f64;
            let i = (pos.floor() as usize).min(t.len() - 2);
            let f = pos - i as f64;
            (f64::from(t[i]) * (1.0 - f) + f64::from(t[i + 1]) * f) / 65535.0
        }
        RawCurve::Parametric(v) => {
            let v: Vec<f64> = v.iter().map(|&a| f64::from(a)).collect();
            match v.len() {
                1 => x.powf(v[0]),
                3 => {
                    let (g, a, b) = (v[0], v[1], v[2]);
                    if x >= -b / a {
                        (a * x + b).powf(g)
                    } else {
                        0.0
                    }
                }
                4 => {
                    let (g, a, b, c) = (v[0], v[1], v[2], v[3]);
                    if x >= -b / a {
                        (a * x + b).powf(g) + c
                    } else {
                        c
                    }
                }
                5 => {
                    let (g, a, b, c, d) = (v[0], v[1], v[2], v[3], v[4]);
                    if x >= d {
                        (a * x + b).powf(g)
                    } else {
                        c * x
                    }
                }
                7 => {
                    let (g, a, b, c, d, e, f) = (v[0], v[1], v[2], v[3], v[4], v[5], v[6]);
                    if x >= d {
                        (a * x + b).powf(g) + e
                    } else {
                        c * x + f
                    }
                }
                n => panic!("parametric curve with {n} parameters is not an ICC function type"),
            }
        }
    }
}

/// The encoded value whose linear value is `y`, by bisection on the
/// monotonic forward curve.
fn curve_inverse(curve: &RawCurve, y: f64) -> f64 {
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if curve_forward(curve, mid) < y {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

fn invert3(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let c =
        |r1: usize, c1: usize, r2: usize, c2: usize| m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1];
    [
        [
            c(1, 1, 2, 2) / det,
            -c(0, 1, 2, 2) / det,
            c(0, 1, 1, 2) / det,
        ],
        [
            -c(1, 0, 2, 2) / det,
            c(0, 0, 2, 2) / det,
            -c(0, 0, 1, 2) / det,
        ],
        [
            c(1, 0, 2, 1) / det,
            -c(0, 0, 2, 1) / det,
            c(0, 0, 1, 1) / det,
        ],
    ]
}

fn mul(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

fn quantise(c: f64) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The independent reference: linear Rec.709 to the profile's encoded RGB.
struct Reference {
    to_monitor_linear: [[f64; 3]; 3],
    curves: [RawCurve; 3],
}

impl Reference {
    fn new(tags: &MatrixShaper) -> Self {
        // The tags hold colorants as columns; the matrix wants rows.
        let c = tags.colorants;
        let colorant_matrix = [
            [c[0][0], c[1][0], c[2][0]],
            [c[0][1], c[1][1], c[2][1]],
            [c[0][2], c[1][2], c[2][2]],
        ];
        Self {
            to_monitor_linear: invert3(colorant_matrix),
            curves: tags.curves.clone(),
        }
    }

    /// Encoded, unquantised.
    fn encode(&self, linear: [f64; 3]) -> [f64; 3] {
        let xyz = mul(REC709_TO_XYZ_D50, linear);
        let mon = mul(self.to_monitor_linear, xyz);
        [0, 1, 2].map(|i| curve_inverse(&self.curves[i], mon[i].clamp(0.0, 1.0)))
    }
}

/// The worst and mean channel difference between two RGBA8 patch rows,
/// colour channels only.
fn difference(a: &[[u8; 3]], b: &[[u8; 3]]) -> (u8, f64) {
    let diffs: Vec<u8> = a
        .iter()
        .zip(b)
        .flat_map(|(x, y)| (0..3).map(move |i| x[i].abs_diff(y[i])))
        .collect();
    let worst = diffs.iter().copied().max().unwrap_or(0);
    let mean = diffs.iter().map(|&d| f64::from(d)).sum::<f64>() / diffs.len() as f64;
    (worst, mean)
}

/// Run the comparison for one monitor profile and print the record.
fn check(label: &str, transform: &DisplayTransform, require_strict_match: bool) {
    let profile = transform.profile();
    let tags = profile.matrix_shaper().unwrap_or_else(|| {
        panic!(
            "{label}: the profile has lookup tables or lacks matrix-shaper tags, so the independent \
             reference cannot evaluate it; {}",
            profile.character()
        )
    });
    let reference = Reference::new(&tags);
    let patches = patches();
    let image = LinearImage::from_linear_rgba(patches.len() as u32, 1, patches.clone()).unwrap();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let frame = transform.encode(&governor, &image).expect("encode");
    let got: Vec<[u8; 3]> = frame.rgba().chunks(4).map(|p| [p[0], p[1], p[2]]).collect();
    let want: Vec<[u8; 3]> = patches
        .iter()
        .map(|p| {
            reference
                .encode([p[0], p[1], p[2]].map(f64::from))
                .map(quantise)
        })
        .collect();
    let skipped: Vec<[u8; 3]> = patches
        .iter()
        .map(|p| [p[0], p[1], p[2]].map(|c| quantise(f64::from(c))))
        .collect();
    let doubled: Vec<[u8; 3]> = patches
        .iter()
        .map(|p| {
            let once = reference.encode([p[0], p[1], p[2]].map(f64::from));
            reference.encode(once).map(quantise)
        })
        .collect();
    let (worst, mean) = difference(&got, &want);
    let (skip_worst, _) = difference(&skipped, &want);
    let (double_worst, _) = difference(&doubled, &want);
    let info = profile.info();
    println!(
        "{label}: profile {:?}, ICC {}.{}, {} bytes, digest {:016x}",
        info.description.as_deref().unwrap_or("unnamed"),
        info.version.0,
        info.version.1,
        info.len,
        info.digest
    );
    println!("{label}: {}", profile.character());
    println!("{label}: report {:?}", transform.report());
    println!(
        "{label}: {} patches, worst {worst} and mean {mean:.4} code values against the reference \
         (tolerance {TOLERANCE}); skipped transform worst {skip_worst}, doubled transfer worst {double_worst}",
        patches.len()
    );
    for (i, ((p, g), w)) in patches.iter().zip(&got).zip(&want).enumerate() {
        if g != w {
            println!(
                "{label}:   patch {i} linear {:?} got {g:?} reference {w:?}",
                &p[..3]
            );
        }
    }
    if require_strict_match {
        assert!(
            worst <= TOLERANCE,
            "{label}: display transform off the reference by {worst}"
        );
    } else {
        let report = transform.report();
        assert!(
            report.display.starts_with("Display: no display verdict ("),
            "{label}: non-strict profile arm requires no display verdict, got {:?}",
            report
        );
        assert!(
            report.transform.contains(PROFILE_TRANSFORM_IS_NOT_A_DISPLAY),
            "{label}: non-strict profile arm must report the documented non-display-path condition, got {:?}",
            report
        );
        println!(
            "{label}: reference delta is diagnostic only because the profile has no display verdict; {PROFILE_TRANSFORM_IS_NOT_A_DISPLAY}"
        );
    }
    assert!(
        skip_worst > TOLERANCE,
        "{label}: a skipped transform would pass this patch set"
    );
    assert!(
        double_worst > TOLERANCE,
        "{label}: a doubled transfer would pass this patch set"
    );
    drop(frame);
    assert!(governor.snapshot().is_settled(), "{label}: leases settled");
}

/// Adobe RGB (1998) colorants, D50-adapted, with a gamma 2.2 curve: a
/// monitor profile whose gamut and transfer both differ from sRGB.
fn wide_gamma_profile() -> Profile {
    Profile::from_matrix_shaper(
        "Fixture wide gamut gamma 2.2",
        &MatrixShaper {
            colorants: [
                [0.609_741, 0.311_111, 0.019_470],
                [0.205_276, 0.625_671, 0.060_867],
                [0.149_185, 0.063_217, 0.744_663],
            ],
            curves: std::array::from_fn(|_| RawCurve::Parametric(vec![2.199_218_8])),
        },
    )
    .unwrap()
}

/// sRGB colorants with a 1024-entry sampled curve, the form of curve a
/// calibrated display profile carries. The curve is the Rec. 709 inverse
/// OETF (a linear toe, then exponent 1/0.45): it rises from the first entry,
/// unlike a pure power law, whose 16-bit table starts with a run of zeros
/// that makes the inverse ambiguous near black, and it differs from sRGB.
fn sampled_curve_profile() -> Profile {
    let rec709 = |v: f64| {
        if v < 0.081 {
            v / 4.5
        } else {
            ((v + 0.099) / 1.099).powf(1.0 / 0.45)
        }
    };
    let table: Vec<u16> = (0..1024)
        .map(|i| (rec709(f64::from(i) / 1023.0) * 65535.0).round() as u16)
        .collect();
    let srgb = Profile::builtin(BuiltinProfile::Srgb)
        .matrix_shaper()
        .unwrap();
    Profile::from_matrix_shaper(
        "Fixture sampled Rec. 709 curve",
        &MatrixShaper {
            colorants: srgb.colorants,
            curves: std::array::from_fn(|_| RawCurve::Sampled(table.clone())),
        },
    )
    .unwrap()
}

#[test]
fn display_patch_set_matches_fixture_profiles() {
    for (label, profile) in [
        (
            "fixture sRGB",
            Profile::builtin(BuiltinProfile::Srgb).clone(),
        ),
        (
            "fixture Display P3",
            Profile::builtin(BuiltinProfile::DisplayP3).clone(),
        ),
        ("fixture wide gamma 2.2", wide_gamma_profile()),
        ("fixture sampled Rec. 709 curve", sampled_curve_profile()),
    ] {
        let transform = DisplayTransform::for_profile(profile).unwrap();
        assert!(
            transform
                .report()
                .display
                .starts_with("Display: no display verdict ("),
            "a fixture profile is never reported as a managed display: {:?}",
            transform.report()
        );
        check(label, &transform, true);
    }
}

/// The transform follows the monitor profile, not sRGB: on a profile whose
/// gamut and transfer differ, the managed output differs from the sRGB
/// fallback's, so a fallback could not pass for the managed path.
#[test]
fn a_wide_profile_is_not_encoded_as_srgb() {
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    let image = LinearImage::from_linear_rgba(1, 1, vec![[0.2, 0.6, 0.1, 1.0]]).unwrap();
    let managed = DisplayTransform::for_profile(wide_gamma_profile()).unwrap();
    let fallback = DisplayTransform::srgb_fallback("test");
    let a = managed.encode(&governor, &image).unwrap();
    let b = fallback.encode(&governor, &image).unwrap();
    println!("wide profile {:?}, sRGB fallback {:?}", a.rgba(), b.rgba());
    assert_ne!(a.rgba(), b.rgba());
}

/// The CPU transform for the live monitor's own profile. It builds the
/// transform from the profile ColorSync returns, with no surface verdict:
/// whether the app may present this transform as managed is decided by the
/// surface and compositor evidence, which this test does not touch.
#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "the live profile arm needs a display profile adapter; only macOS ColorSync is implemented"
)]
fn cpu_transform_patch_set_matches_monitor_profile() {
    let source = platform_source();
    let display = source.main_display().unwrap_or_else(|e| {
        panic!(
            "live profile arm: {} found no main display ({e}); this is a failure, not a skip",
            source.name()
        )
    });
    let bytes = source.profile_bytes(display).unwrap_or_else(|e| {
        panic!(
            "live profile arm: {} returned no profile ({e}); this is a failure, not a skip",
            source.name()
        )
    });
    println!(
        "live profile arm: {} {display}, {} profile bytes",
        source.name(),
        bytes.len()
    );
    let profile = Profile::parse(&bytes).expect("the monitor profile parses");
    let transform = DisplayTransform::for_profile(profile).unwrap_or_else(|e| {
        panic!("live profile arm: the monitor profile builds no display transform: {e}")
    });
    let strict_match = matches!(transform.target(), DisplayTarget::Managed { .. });
    check("live monitor profile", &transform, strict_match);
}

/// Each platform without an adapter, selected by the same function the
/// platform's build uses, falls back to sRGB with a reason that names the
/// platform and the missing API, and also the surface reason when there is
/// one, so a stub names everything it lacks. A Windows build selects the real
/// WCS adapter for "windows" (display.rs `source_for`), so there only Linux is
/// a stub and the Windows adapter is asserted not to be one.
#[test]
fn an_unsupported_platform_reports_the_srgb_fallback_and_why() {
    if cfg!(windows) {
        assert!(source_for("windows").adapter_missing().is_none());
    }
    if cfg!(target_os = "linux") {
        assert!(source_for("linux").adapter_missing().is_none());
    }
    for (os, platform, api) in [
        ("windows", "Windows", "Windows Color System"),
        ("linux", "Linux", "colord"),
    ]
    .into_iter()
    .filter(|(os, ..)| !(cfg!(windows) && *os == "windows"))
    .filter(|(os, ..)| !(cfg!(target_os = "linux") && *os == "linux"))
    {
        let source = source_for(os);
        assert!(source.adapter_missing().is_some(), "{os} is a stub");
        let unread = SurfacePassThrough::Unproven(format!(
            "surface declaration unreadable: the surface declaration probe is not implemented on {platform}"
        ));
        let report = resolve_display(source.as_ref(), None, &unread).report();
        println!("{os}: {}", report.display);
        assert_eq!(
            report.display,
            format!(
                "Display: sRGB fallback ({platform}: no display profile adapter ({api} is not implemented on \
                 {platform}); surface declaration unreadable: the surface declaration probe is not implemented \
                 on {platform})"
            )
        );
        assert!(
            report
                .transform
                .starts_with("Display transform: CPU to sRGB (fallback: "),
            "{report:?}"
        );
    }

    let unproven = SurfacePassThrough::Unproven("surface not read".into());
    let source = platform_source();
    let report = resolve_display(source.as_ref(), None, &unproven).report();
    assert!(
        report.display.starts_with("Display: sRGB fallback ("),
        "{report:?}"
    );
    assert!(report.display.contains("surface not read"), "{report:?}");
    assert!(report.display.contains(source.platform()), "{report:?}");
}

/// A matrix-shaper profile with lookup tables added: the engine prefers the
/// tables, so `Profile::matrix_shaper` returns nothing and the display stage
/// cannot be built. The tables are a 2-point grid that maps device RGB to
/// PCS XYZ through the sRGB colorants, so the profile parses and builds a
/// transform into the working space.
fn lookup_table_profile() -> Profile {
    use moxcms::{
        ColorProfile, LutDataType, LutStore, LutType, LutWarehouse, Matrix3d, ProfileClass,
    };
    let mut p = ColorProfile::new_srgb();
    p.profile_class = ProfileClass::DisplayDevice;
    p.cicp = None;
    let identity_curve: Vec<u16> = vec![0, 65535];
    let colorant = [p.red_colorant, p.green_colorant, p.blue_colorant];
    // The CLUT holds PCS XYZ in the mft2 encoding, 1.0 = 32768.
    let mut clut = Vec::new();
    for r in 0..2 {
        for g in 0..2 {
            for b in 0..2 {
                let rgb = [r, g, b].map(f64::from);
                for axis in 0..3 {
                    let v: f64 = (0..3)
                        .map(|c| {
                            rgb[c]
                                * match axis {
                                    0 => colorant[c].x,
                                    1 => colorant[c].y,
                                    _ => colorant[c].z,
                                }
                        })
                        .sum();
                    clut.push((v * 32768.0).round().min(65535.0) as u16);
                }
            }
        }
    }
    let lut = LutDataType {
        num_input_channels: 3,
        num_output_channels: 3,
        num_clut_grid_points: 2,
        matrix: Matrix3d {
            v: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        },
        num_input_table_entries: 2,
        num_output_table_entries: 2,
        input_table: LutStore::Store16(identity_curve.repeat(3)),
        clut_table: LutStore::Store16(clut),
        output_table: LutStore::Store16(identity_curve.repeat(3)),
        lut_type: LutType::Lut16,
    };
    p.lut_a_to_b_colorimetric = Some(LutWarehouse::Lut(lut));
    p.description = Some(moxcms::ProfileText::PlainString(
        "Fixture lookup-table display".into(),
    ));
    let bytes = p.encode().expect("the fixture encodes");
    Profile::parse(&bytes).expect("the fixture parses and builds a working transform")
}

/// A lookup-table monitor profile is never reported as managed: building the
/// display transform refuses it with the class and the reason, and resolving
/// a display with that profile falls back to sRGB saying so.
#[test]
fn a_lookup_table_monitor_profile_falls_back_with_its_reason() {
    let profile = lookup_table_profile();
    println!("fixture: {}", profile.character());
    assert!(
        profile.character().has_luts,
        "the fixture carries its lookup tables through encode"
    );
    assert!(profile.matrix_shaper().is_none());
    let err = DisplayTransform::for_profile(profile.clone()).unwrap_err();
    assert!(err.to_string().contains(LUT_PROFILE_REFUSED), "{err}");

    struct LutDisplay(Vec<u8>);
    impl DisplayProfileSource for LutDisplay {
        fn name(&self) -> &'static str {
            "test"
        }
        fn display_at(&self, _: f64, _: f64) -> Result<DisplayId, DisplayProfileError> {
            Ok(DisplayId(5))
        }
        fn main_display(&self) -> Result<DisplayId, DisplayProfileError> {
            Ok(DisplayId(5))
        }
        fn profile_bytes(&self, _: DisplayId) -> Result<Vec<u8>, DisplayProfileError> {
            Ok(self.0.clone())
        }
    }
    let source = LutDisplay(profile.icc_bytes().to_vec());
    // The managed path reads the display's profile through
    // `profile_transform`, and a failure there becomes the fallback reason.
    // A proven verdict needs a retained observation, which no test can
    // build, so the profile step is checked directly.
    let err = profile_transform(&source, DisplayId(5))
        .unwrap_err()
        .to_string();
    println!("{err}");
    assert!(
        err.contains("the colour profile of display 5 is unusable: unsupported ICC profile: the profile is not an RGB matrix-shaper"),
        "{err}"
    );
    let surface = SurfacePassThrough::Unproven("not read".into());
    let transform = resolve_display(&source, None, &surface);
    assert!(
        matches!(transform.target(), DisplayTarget::SrgbFallback { .. }),
        "{:?}",
        transform.report()
    );
}

/// Two fake displays with different profiles at either side of x = 1000.
struct TwoDisplays;

impl DisplayProfileSource for TwoDisplays {
    fn name(&self) -> &'static str {
        "test"
    }
    fn display_at(&self, x: f64, y: f64) -> Result<DisplayId, DisplayProfileError> {
        match x {
            x if (0.0..1000.0).contains(&x) => Ok(DisplayId(1)),
            x if (1000.0..2000.0).contains(&x) => Ok(DisplayId(2)),
            _ => Err(DisplayProfileError::NoDisplayAt { x, y }),
        }
    }
    fn main_display(&self) -> Result<DisplayId, DisplayProfileError> {
        Ok(DisplayId(1))
    }
    fn profile_bytes(&self, display: DisplayId) -> Result<Vec<u8>, DisplayProfileError> {
        match display.0 {
            1 => Ok(Profile::builtin(BuiltinProfile::Srgb).icc_bytes().to_vec()),
            2 => Ok(Profile::builtin(BuiltinProfile::DisplayP3)
                .icc_bytes()
                .to_vec()),
            _ => Err(DisplayProfileError::NoProfile { display }),
        }
    }
}

/// The tracker follows the window across displays and re-resolves on each
/// crossing. With no retained compositor observation the verdict stays
/// unproven, so every resolution is an sRGB fallback carrying the surface
/// reason; the profile the managed path would load for the tracked display
/// is checked through `profile_transform`, the step `resolve` uses for it.
#[test]
fn moving_to_another_monitor_reloads_its_profile() {
    let source = TwoDisplays;
    let mut tracker = DisplayTracker::new(&source, SurfacePassThrough::Unproven("not read".into()));
    assert!(matches!(
        tracker.transform().target(),
        DisplayTarget::SrgbFallback { .. }
    ));
    assert!(tracker.set_surface(
        &source,
        SurfacePassThrough::Unproven("read: no retained compositor observation".into())
    ));
    let profile_of = |t: &DisplayTracker| {
        match t.transform().target() {
            DisplayTarget::SrgbFallback { reason } => {
                assert!(
                    reason.ends_with(": read: no retained compositor observation"),
                    "{reason}"
                )
            }
            other => panic!("only a retained observation can make the target {other:?}"),
        }
        let display = t.display().expect("a tracked display");
        (
            display,
            profile_transform(&source, display)
                .unwrap()
                .profile()
                .info()
                .digest,
        )
    };
    assert_eq!(profile_of(&tracker).0, DisplayId(1));
    assert!(!tracker.window_moved(&source, 500.0, 300.0), "same display");
    assert!(
        tracker.window_moved(&source, 1500.0, 300.0),
        "crossed to display 2"
    );
    assert_eq!(
        profile_of(&tracker),
        (
            DisplayId(2),
            Profile::builtin(BuiltinProfile::DisplayP3).info().digest
        )
    );
    assert!(
        !tracker.window_moved(&source, 5000.0, 300.0),
        "off every display keeps the last"
    );
    assert!(
        tracker.window_moved(&source, 10.0, 10.0),
        "back to display 1"
    );
    assert_eq!(profile_of(&tracker).0, DisplayId(1));
    assert_eq!(tracker.resolutions(), 4);

    // A window that opens on display 2 says so through its own screen,
    // before any move event.
    assert!(!tracker.set_display(&source, DisplayId(1)), "already there");
    assert!(tracker.set_display(&source, DisplayId(2)));
    assert_eq!(profile_of(&tracker).0, DisplayId(2));
}

/// What would make a display managed, stated without building a managed
/// target. The shipped table is empty, so no key is covered. A proven verdict
/// holds a `&'static CompositorObservation`, which only that table can hold
/// (the `compile_fail` examples on the type show a fixture cannot be built),
/// so the one change that flips the verdict is a retained entry whose key
/// matches the live declaration's.
#[test]
fn only_a_retained_observation_can_prove_the_surface() {
    assert!(COMPOSITOR_OBSERVATIONS.is_empty());
    let live = ObservationKey {
        platform: PLATFORM,
        pixel_format: 80,
    };
    assert!(
        covering(live).is_none(),
        "no retained measurement covers {live:?}"
    );
    for o in COMPOSITOR_OBSERVATIONS {
        assert!(o.capture().starts_with("docs/measurements/"), "{o:?}");
        assert_eq!(o.capture_sha256().len(), 64, "{o:?}");
        assert_ne!(o.wide_gamut_profile(), "sRGB IEC61966-2.1", "{o:?}");
    }
}

/// The frame and the row scratch are leased before allocation: the frame
/// keeps exactly its RGBA8 bytes until dropped, the scratch is returned when
/// encoding ends, and a budget short of the frame is refused with nothing
/// left open.
#[test]
fn display_frames_hold_exact_leases() {
    let (w, h) = (300u32, 200u32);
    let image =
        LinearImage::from_linear_rgba(w, h, vec![[0.5, 0.25, 0.125, 1.0]; (w * h) as usize])
            .unwrap();
    let transform = DisplayTransform::srgb_fallback("test");
    let (frame_bytes, scratch_bytes) = DisplayTransform::lease_bytes(w, h).unwrap();
    assert_eq!(frame_bytes, u64::from(w * h * 4));
    assert_eq!(scratch_bytes, u64::from(w) * 16 * 24);

    let governor = MemoryGovernor::new(8 << 20).unwrap();
    let frame = transform.encode(&governor, &image).unwrap();
    let during = governor.snapshot();
    assert_eq!(frame.leased_bytes(), frame_bytes);
    assert_eq!(
        during.active_bytes, frame_bytes,
        "only the frame stays leased"
    );
    assert_eq!(
        during.peak_bytes,
        frame_bytes + scratch_bytes,
        "frame and scratch at the peak"
    );
    assert_eq!(during.active_leases, 1);
    drop(frame);
    let after = governor.snapshot();
    assert!(after.is_settled(), "{after:?}");
    assert_eq!(after.leases_opened, 2);

    // From sRGB bytes the linear copy is leased too, and returned.
    let srgb = vec![128u8; (w * h * 4) as usize];
    let governor = MemoryGovernor::new(8 << 20).unwrap();
    let frame = transform.encode_srgb8(&governor, w, h, &srgb).unwrap();
    let s = governor.snapshot();
    assert_eq!(s.active_bytes, frame_bytes);
    assert_eq!(
        s.peak_bytes,
        u64::from(w * h) * 16 + frame_bytes + scratch_bytes
    );
    assert!(
        frame.rgba().chunks(4).all(|p| p == [128, 128, 128, 128]),
        "sRGB to sRGB is unchanged"
    );
    drop(frame);
    assert!(governor.snapshot().is_settled());

    let tight = MemoryGovernor::new(frame_bytes - 1).unwrap();
    let err = transform.encode(&tight, &image).unwrap_err();
    println!("refused: {err}");
    assert!(err.to_string().contains("display frame"), "{err}");
    assert!(
        tight.snapshot().is_settled(),
        "a refusal leaves no lease open"
    );
}

/// The sRGB fallback shows the version 1 renderer's bytes as rendered: all
/// 256 codes decode to linear and encode back to themselves.
#[test]
fn the_srgb_fallback_round_trips_every_code() {
    let rgba: Vec<u8> = (0..=255u8).flat_map(|c| [c, c, c, 255]).collect();
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    let frame = DisplayTransform::srgb_fallback("test")
        .encode_srgb8(&governor, 256, 1, &rgba)
        .unwrap();
    let moved: Vec<(usize, u8)> = frame
        .rgba()
        .chunks(4)
        .enumerate()
        .filter(|&(i, p)| p[0] as usize != i)
        .map(|(i, p)| (i, p[0]))
        .collect();
    assert!(
        moved.is_empty(),
        "codes changed by the sRGB fallback: {moved:?}"
    );

    // Colour too: the matrix stage's off-diagonal terms act only when the
    // channels differ. Every 17th code on each axis, 4,913 triples.
    let codes: Vec<u8> = (0..=255u8).step_by(16).chain([255]).collect();
    let mut rgba = Vec::new();
    for &r in &codes {
        for &g in &codes {
            for &b in &codes {
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
    }
    let n = (rgba.len() / 4) as u32;
    let frame = DisplayTransform::srgb_fallback("test")
        .encode_srgb8(&governor, n, 1, &rgba)
        .unwrap();
    let changed: Vec<_> = rgba
        .chunks(4)
        .zip(frame.rgba().chunks(4))
        .filter(|(a, b)| a != b)
        .map(|(a, b)| (a[..3].to_vec(), b[..3].to_vec()))
        .take(8)
        .collect();
    println!("sRGB fallback colour round trip: {n} triples, first changes {changed:?}");
    assert!(
        changed.is_empty(),
        "colours changed by the sRGB fallback: {changed:?}"
    );
}
