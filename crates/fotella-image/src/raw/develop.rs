//! The RAW develop: an undemosaiced [`RawFrame`] in, a scene-referred linear
//! Rec.709 [`LinearImage`] out.
//!
//! The develop is split in two so a re-opened photo never re-decides
//! anything. [`plan`] makes every decision a develop needs (levels, white
//! balance, which camera matrix, demosaic, orientation) and writes them into a
//! [`RawDevelopRecipe`]. [`develop`] applies a recipe and decides nothing: the
//! matrix it uses is the stored one, never recomputed, so a later fix to the
//! interpolation or a camera-database correction cannot silently change an old
//! photo. The recipe is persisted in the render v2 record by `fotella-edit`.
//!
//! # The chain, in order
//!
//! 1. Levels: each sample becomes `(s - black) / (white - black)` using the
//!    level for its CFA position (or channel), clamped to `0.0..=1.0`. Below
//!    black is sensor noise and above white the sensor measured nothing.
//! 2. White balance: the as-shot camera multipliers normalised to green = 1,
//!    then each channel clipped at `1.0`, so a saturated photosite stays white
//!    instead of turning magenta (dcraw's clip mode; highlight reconstruction is
//!    later work).
//! 3. Demosaic: bilinear on a 2x2 CFA, or a 5x5 same-colour mean on a 6x6 CFA. Each missing colour is the mean of the
//!    same-colour samples in the neighbourhood that lie inside the frame.
//!    A `LinearRaw` frame is already three samples per pixel and skips this.
//! 4. Camera to working space: one stored 3x3 matrix taking white-balanced
//!    camera RGB to linear Rec.709 D65 (see "The matrix" below). RGB may leave
//!    `0.0..=1.0` here; clipping is the output transform's job.
//! 5. Orientation: the EXIF orientation is applied, so the result is in
//!    display order as [`LinearImage`] promises.
//!
//! # Why bilinear
//!
//! rawler ships PPG and Markesteijn, which zipper less and show less false
//! colour on fine detail, but they live behind the LGPL `rawler` feature that
//! only the worker executable links, and returning demosaiced pixels would mean
//! changing the worker protocol. An editor shows most photos at preview scale,
//! where bilinear's edge artefacts are below a pixel, and a better algorithm
//! can arrive later as a new [`Demosaic`] value without moving old recipes.
//!
//! # The matrix
//!
//! A frame's colour matrices are XYZ to camera, tagged with the EXIF light
//! source they were measured under. The camera neutral is `N = 1 / gains`.
//! The develop follows the DNG specification: interpolate the two matrices by
//! inverse temperature (mired) at the shot's correlated colour temperature,
//! where the temperature comes from iterating `N` through the interpolated
//! matrix to an xy chromaticity (McCamy's formula) until it settles. Then
//! `cam_to_rec709 = XYZ_to_Rec709 * Bradford(shot white -> D65) * inverse(M) *
//! diag(N)`, rows normalised to sum to one so a neutral lands exactly neutral.
//!
//! The rule when the data is incomplete, recorded in [`MatrixRule`]:
//!
//! - one matrix: it is used as it is ([`MatrixRule::Single`]);
//! - two or more matrices whose light sources have known temperatures: the
//!   lowest and highest are interpolated ([`MatrixRule::Interpolated`]);
//! - a light source with no known temperature, or a shot temperature that does
//!   not come out finite: no interpolation is attempted, and the matrix whose
//!   temperature is nearest 6504 K is used, or the first listed when none is
//!   known ([`MatrixRule::NearestD65`]);
//! - no as-shot white balance recorded: the white is assumed to be D65, the
//!   gains are derived from the matrix at 6504 K, and the recipe says
//!   [`WhiteBalanceSource::FallbackD65`];
//! - no matrix at all: the frame is unsupported for full development.

use super::{RawFrame, RawPixels, SampleLayout};
use crate::linear::{LinearImage, LinearImageError};

/// The grammar version of [`RawDevelopRecipe`]. A change to what a stored
/// field means needs a new number.
pub const RAW_RECIPE_VERSION: u32 = 1;

/// Why a develop refused its input.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DevelopError {
    /// The frame's dimensions, sample count or levels do not agree with each
    /// other, so any output would be garbage.
    #[error("inconsistent RAW frame: {0}")]
    Inconsistent(String),

    /// The frame is valid but uses something this develop does not handle.
    #[error("unsupported for RAW develop: {0}")]
    Unsupported(String),

    /// The recipe was made for a different frame.
    #[error("develop recipe does not fit this frame: {0}")]
    RecipeMismatch(String),

    /// A stored recipe field is missing or does not parse.
    #[error("bad develop recipe field {field}: {message}")]
    BadRecipe {
        /// The field name, without any sidecar prefix.
        field: &'static str,
        /// What was wrong.
        message: String,
    },

    /// The float core refused the result.
    #[error("float core: {0}")]
    Linear(#[from] LinearImageError),

    /// Tiled storage or the memory governor refused a tiled develop.
    #[error("tiled develop: {0}")]
    Tiled(String),
}

impl From<crate::tiled::TiledImageError> for DevelopError {
    fn from(err: crate::tiled::TiledImageError) -> Self {
        match err {
            crate::tiled::TiledImageError::Linear(e) => DevelopError::Linear(e),
            other => DevelopError::Tiled(other.to_string()),
        }
    }
}

impl From<fotella_core::MemoryError> for DevelopError {
    fn from(err: fotella_core::MemoryError) -> Self {
        DevelopError::Tiled(err.to_string())
    }
}

/// The demosaic algorithm a recipe was developed with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Demosaic {
    /// 3x3 same-colour mean on a 2x2 CFA.
    Bilinear,
    /// The frame was already three samples per pixel (`LinearRaw`).
    NotNeeded,
    /// 5x5 same-colour mean on a 6x6 X-Trans CFA.
    XTransMean,
}

/// Where a recipe's white balance came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteBalanceSource {
    /// The camera's as-shot multipliers.
    AsShot,
    /// The file recorded none, so the white was assumed to be D65.
    FallbackD65,
}

/// How the camera matrix was chosen. See the module docs for the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixRule {
    /// Two matrices interpolated by mired at the shot temperature.
    Interpolated,
    /// The only matrix the file had.
    Single,
    /// A temperature was unknown, so the matrix nearest D65 was used.
    NearestD65,
}

/// Everything a develop decided, so a re-opened photo develops identically.
///
/// [`develop`] reads only the levels, gains, `cam_to_rec709`, demosaic and
/// orientation. The rest is provenance: it says why those values were chosen
/// and lets a future "Update RAW interpretation" show what would change.
#[derive(Debug, Clone, PartialEq)]
pub struct RawDevelopRecipe {
    /// [`RAW_RECIPE_VERSION`] when written.
    pub recipe_version: u32,
    /// The decoder engine name, e.g. `rawler-0.8.0`.
    pub decoder: String,
    /// Camera make, trimmed, control characters replaced with spaces.
    pub make: String,
    /// Camera model, trimmed, control characters replaced with spaces.
    pub model: String,
    /// Frame width in samples.
    pub width: u32,
    /// Frame height in samples.
    pub height: u32,
    /// The CFA colour indices row-major, e.g. `[0, 1, 1, 2]` for RGGB; empty
    /// for a `LinearRaw` frame.
    pub cfa: Vec<u8>,
    /// Black levels used: one value, one per CFA position, or one per channel.
    pub black_levels: Vec<f32>,
    /// White levels used, indexed the same way as the black levels.
    pub white_levels: Vec<u32>,
    /// White balance gains applied to camera R, G, B, green = 1.
    pub wb_gains: [f32; 3],
    /// Where the gains came from.
    pub wb_source: WhiteBalanceSource,
    /// EXIF light-source codes of the matrices the file offered.
    pub illuminants: Vec<u16>,
    /// The shot's estimated correlated colour temperature, when known.
    pub cct_kelvin: Option<f32>,
    /// Interpolation weight on the lower-temperature matrix, `0.0..=1.0`.
    /// `1.0` for a single matrix.
    pub matrix_weight: f32,
    /// How the matrix was chosen.
    pub matrix_rule: MatrixRule,
    /// White-balanced camera RGB to linear Rec.709 D65, row-major.
    pub cam_to_rec709: [f32; 9],
    /// The demosaic used.
    pub demosaic: Demosaic,
    /// The EXIF orientation applied, `0..=8` (`0` and `1` both mean none).
    pub orientation: u8,
}

/// Decide every develop parameter for `frame`. `decoder` is the engine name
/// recorded in the recipe (normally [`RawDecoder::name`](super::RawDecoder::name)).
///
/// Refuses a frame that fails [`RawFrame::validate`] or whose levels do not
/// index its layout ([`DevelopError::Inconsistent`]), and a frame this develop
/// does not handle ([`DevelopError::Unsupported`]): a CFA that is neither 2x2 nor 6x6 or
/// uses a fourth colour, a monochrome sensor, a 4x3 matrix, or no matrix.
pub fn plan(frame: &RawFrame, decoder: &str) -> Result<RawDevelopRecipe, DevelopError> {
    let kind = check_frame(frame)?;
    if frame.color_matrices.is_empty() {
        return Err(DevelopError::Unsupported("no colour matrix".into()));
    }
    let mut cands: Vec<Candidate> = Vec::new();
    for cm in &frame.color_matrices {
        if cm.xyz_to_cam.len() != 9 {
            return Err(DevelopError::Unsupported(format!(
                "{}-value colour matrix (4-colour camera)",
                cm.xyz_to_cam.len()
            )));
        }
        let mut m = [[0.0; 3]; 3];
        for (i, v) in cm.xyz_to_cam.iter().enumerate() {
            m[i / 3][i % 3] = f64::from(*v);
        }
        cands.push(Candidate {
            temp: illuminant_kelvin(cm.illuminant),
            m,
        });
    }

    // Decision: Interpolated needs two or more matrices that all have a known
    // temperature; the lowest and highest bracket the shot (first listed wins a
    // tie, so the choice is deterministic).
    let bracket = if cands.len() >= 2 && cands.iter().all(|c| c.temp.is_some()) {
        let mut lo = &cands[0];
        let mut hi = &cands[0];
        for c in &cands[1..] {
            if c.temp < lo.temp {
                lo = c;
            }
            if c.temp > hi.temp {
                hi = c;
            }
        }
        Some(Bracket {
            t1: lo.temp.unwrap_or(D65_KELVIN),
            m1: lo.m,
            t2: hi.temp.unwrap_or(D65_KELVIN),
            m2: hi.m,
        })
    } else {
        None
    };

    let wb = &frame.wb_coeffs[..3];
    let wb_missing = wb.iter().all(|c| c.is_nan());
    let rule;
    let mut weight = 1.0f64;
    let cct: Option<f64>;
    let m: M3;
    let gains: [f32; 3];

    if wb_missing {
        // Shot white assumed D65; derive the neutral from the matrix at 6504 K.
        match &bracket {
            Some(b) => {
                rule = MatrixRule::Interpolated;
                let (w, mm) = b.at(D65_KELVIN);
                weight = w;
                m = mm;
            }
            None if cands.len() == 1 => {
                rule = MatrixRule::Single;
                m = cands[0].m;
            }
            None => {
                rule = MatrixRule::NearestD65;
                m = nearest_d65(&cands);
            }
        }
        let n = mat_vec(&m, &XYZ_D65);
        if n.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(DevelopError::Unsupported(
                "colour matrix gives no usable neutral for D65".into(),
            ));
        }
        gains = [(n[1] / n[0]) as f32, 1.0, (n[1] / n[2]) as f32];
        cct = Some(D65_KELVIN);
    } else {
        // wb is validated finite and positive. Gains are stored as f32 and the
        // neutral is rebuilt from the stored gains so plan and develop agree.
        let g1 = f64::from(wb[1]);
        gains = [
            (f64::from(wb[0]) / g1) as f32,
            1.0,
            (f64::from(wb[2]) / g1) as f32,
        ];
        let n = neutral_of(&gains);
        match &bracket {
            Some(b) => {
                // DNG-style iteration to a settled temperature.
                let mut t = 5000.0f64;
                let mut settled: Option<(f64, f64, M3)> = None;
                for _ in 0..30 {
                    let (w, mm) = b.at(t);
                    let next = inverse(&mm)
                        .map(|inv| mat_vec(&inv, &n))
                        .and_then(|xyz| mccamy(&xyz));
                    let Some(next) = next else { break };
                    let done = (next - t).abs() < 0.5;
                    t = next;
                    settled = Some((t, w, mm));
                    if done {
                        break;
                    }
                }
                match settled {
                    Some((t, _, _)) => {
                        let (w, mm) = b.at(t);
                        rule = MatrixRule::Interpolated;
                        weight = w;
                        m = mm;
                        cct = Some(t);
                    }
                    None => {
                        // Non-finite or non-positive temperature: no interpolation.
                        rule = MatrixRule::NearestD65;
                        m = nearest_d65(&cands);
                        cct = inverse(&m).and_then(|inv| mccamy(&mat_vec(&inv, &n)));
                    }
                }
            }
            None => {
                if cands.len() == 1 {
                    rule = MatrixRule::Single;
                    m = cands[0].m;
                } else {
                    rule = MatrixRule::NearestD65;
                    m = nearest_d65(&cands);
                }
                cct = inverse(&m).and_then(|inv| mccamy(&mat_vec(&inv, &n)));
            }
        }
    }
    let n = neutral_of(&gains);
    let cam_to_rec709 = final_matrix(&m, &n)?;

    let (cfa, demosaic) = match &kind {
        Kind::Cfa(p, n) => (
            p.to_vec(),
            if *n == 2 {
                Demosaic::Bilinear
            } else {
                Demosaic::XTransMean
            },
        ),
        Kind::Linear => (Vec::new(), Demosaic::NotNeeded),
    };
    Ok(RawDevelopRecipe {
        recipe_version: RAW_RECIPE_VERSION,
        decoder: decoder.to_string(),
        make: clean_text(&frame.make),
        model: clean_text(&frame.model),
        width: frame.width,
        height: frame.height,
        cfa,
        black_levels: frame.black_levels.clone(),
        white_levels: frame.white_levels.clone(),
        wb_gains: gains,
        wb_source: if wb_missing {
            WhiteBalanceSource::FallbackD65
        } else {
            WhiteBalanceSource::AsShot
        },
        illuminants: frame.color_matrices.iter().map(|c| c.illuminant).collect(),
        cct_kelvin: cct.map(|k| k as f32),
        matrix_weight: weight as f32,
        matrix_rule: rule,
        cam_to_rec709,
        demosaic,
        orientation: frame.orientation,
    })
}

/// Develop `frame` with `recipe`, deciding nothing.
///
/// Refuses a frame that is inconsistent or unsupported, as [`plan`] does, and
/// a recipe whose dimensions, CFA or level counts do not fit the frame
/// ([`DevelopError::RecipeMismatch`]). A non-finite float sample is
/// [`DevelopError::Inconsistent`]. The same frame and recipe always give
/// bit-identical pixels.
pub fn develop(frame: &RawFrame, recipe: &RawDevelopRecipe) -> Result<LinearImage, DevelopError> {
    // The frame checks are shared with `plan`, minus the matrix checks: the
    // recipe carries the matrix.
    let kind = check_frame(frame)?;
    check_recipe(frame, &kind, recipe)?;

    let w = frame.width as usize;
    let h = frame.height as usize;
    let channels = frame.channels as usize;
    let black = &recipe.black_levels;
    let white = &recipe.white_levels;
    let level = |v: &[f32], i: usize| if v.len() == 1 { v[0] } else { v[i] };
    let level_w = |v: &[u32], i: usize| if v.len() == 1 { v[0] } else { v[i] } as f32;

    // One f32 plane: normalised, white-balanced, clipped samples.
    let mut plane: Vec<f32> = Vec::with_capacity(frame.pixels.len());
    for i in 0..frame.pixels.len() {
        let s = match &frame.pixels {
            RawPixels::U16(v) => f32::from(v[i]),
            RawPixels::F32(v) => v[i],
        };
        // A NaN would otherwise pass the clamp and clip to white, so a
        // non-finite float sample is refused rather than developed.
        if !s.is_finite() {
            return Err(DevelopError::Inconsistent(format!(
                "sample {i} is not finite"
            )));
        }
        let (idx, colour) = match &kind {
            Kind::Cfa(p, n) => {
                let (x, y) = (i % w, i / w);
                let pos = (y % n) * n + (x % n);
                (pos, p[pos] as usize)
            }
            Kind::Linear => (i % channels, i % channels),
        };
        let b = level(black, idx);
        let range = level_w(white, idx) - b;
        let v = ((s - b) / range).clamp(0.0, 1.0);
        plane.push((v * recipe.wb_gains[colour]).min(1.0));
    }

    let (ow, oh) = if (5..=8).contains(&recipe.orientation) {
        (h, w)
    } else {
        (w, h)
    };
    let total = ow
        .checked_mul(oh)
        .ok_or_else(|| DevelopError::Inconsistent("output dimensions overflow".to_string()))?;
    let m = &recipe.cam_to_rec709;
    let mut out: Vec<[f32; 4]> = Vec::with_capacity(total);
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = source_of(recipe.orientation, x, y, w, h);
            let rgb = match &kind {
                Kind::Cfa(p, n) => cfa_pixel(&plane, w, h, p, *n, sx, sy),
                Kind::Linear => {
                    let i = (sy * w + sx) * 3;
                    [plane[i], plane[i + 1], plane[i + 2]]
                }
            };
            out.push([
                m[0] * rgb[0] + m[1] * rgb[1] + m[2] * rgb[2],
                m[3] * rgb[0] + m[4] * rgb[1] + m[5] * rgb[2],
                m[6] * rgb[0] + m[7] * rgb[1] + m[8] * rgb[2],
                1.0,
            ]);
        }
    }
    // `from_linear_rgba` validates, so a non-finite value is its error.
    Ok(LinearImage::from_linear_rgba(ow as u32, oh as u32, out)?)
}

// ---------------------------------------------------------------------------
// Private helpers.

type M3 = [[f64; 3]; 3];

/// The shot temperature the fallback white and the NearestD65 rule aim at.
const D65_KELVIN: f64 = 6504.0;
const XYZ_D65: [f64; 3] = [0.95047, 1.0, 1.08883];
const BRADFORD: M3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
const XYZ_TO_REC709: M3 = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.9692660, 1.8760108, 0.0415560],
    [0.0556434, -0.2040259, 1.0572252],
];

/// What the frame's layout reduced to once checked.
enum Kind {
    /// A square CFA with colour indices `0..=2`, row-major.
    Cfa(Vec<u8>, usize),
    Linear,
}

struct Candidate {
    temp: Option<f64>,
    m: M3,
}

/// The lowest- and highest-temperature matrices of an interpolated pair.
struct Bracket {
    t1: f64,
    m1: M3,
    t2: f64,
    m2: M3,
}

impl Bracket {
    /// Weight on the lower-temperature matrix and the blended matrix at `t`.
    /// Interpolation is linear in inverse temperature (mired), clamped to the
    /// bracket. Equal temperatures use the first matrix with weight 1.
    fn at(&self, t: f64) -> (f64, M3) {
        let w = if self.t1 == self.t2 {
            1.0
        } else {
            ((1.0 / t - 1.0 / self.t2) / (1.0 / self.t1 - 1.0 / self.t2)).clamp(0.0, 1.0)
        };
        if self.t1 == self.t2 {
            return (1.0, self.m1);
        }
        let mut m = [[0.0; 3]; 3];
        for (r, row) in m.iter_mut().enumerate() {
            for (c, v) in row.iter_mut().enumerate() {
                *v = w * self.m1[r][c] + (1.0 - w) * self.m2[r][c];
            }
        }
        (w, m)
    }
}

/// EXIF LightSource code to correlated colour temperature in kelvin, after the
/// DNG SDK's `IlluminantToTemperature` (dng_color_spec.cpp). `None` for codes
/// that name no temperature (unknown, other, flash variants not listed, ...).
fn illuminant_kelvin(code: u16) -> Option<f64> {
    Some(match code {
        17 | 3 => 2850.0,
        24 => 3200.0,
        23 => 5000.0,
        20 | 1 | 9 | 4 | 18 => 5500.0,
        21 | 19 | 10 => 6500.0,
        22 | 11 => 7500.0,
        12 => 6400.0,
        13 => 5050.0,
        14 | 2 => 4150.0,
        15 => 3525.0,
        16 => 2925.0,
        _ => return None,
    })
}

/// The matrix whose known temperature is nearest 6504 K, else the first one.
fn nearest_d65(cands: &[Candidate]) -> M3 {
    let mut best: Option<(f64, M3)> = None;
    for c in cands {
        if let Some(t) = c.temp {
            let d = (t - D65_KELVIN).abs();
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, c.m));
            }
        }
    }
    best.map_or(cands[0].m, |(_, m)| m)
}

/// Camera neutral from stored gains: `N = 1 / gains`.
fn neutral_of(gains: &[f32; 3]) -> [f64; 3] {
    [
        1.0 / f64::from(gains[0]),
        1.0 / f64::from(gains[1]),
        1.0 / f64::from(gains[2]),
    ]
}

/// McCamy's CCT approximation for an XYZ colour; `None` unless finite and > 0.
fn mccamy(xyz: &[f64; 3]) -> Option<f64> {
    let sum = xyz[0] + xyz[1] + xyz[2];
    let (x, y) = (xyz[0] / sum, xyz[1] / sum);
    let n = (x - 0.3320) / (0.1858 - y);
    let t = 449.0 * n * n * n + 3525.0 * n * n + 6823.3 * n + 5520.33;
    (t.is_finite() && t > 0.0).then_some(t)
}

fn mat_mul(a: &M3, b: &M3) -> M3 {
    let mut o = [[0.0; 3]; 3];
    for (r, row) in o.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    o
}

fn mat_vec(a: &M3, v: &[f64; 3]) -> [f64; 3] {
    [
        a[0][0] * v[0] + a[0][1] * v[1] + a[0][2] * v[2],
        a[1][0] * v[0] + a[1][1] * v[1] + a[1][2] * v[2],
        a[2][0] * v[0] + a[2][1] * v[1] + a[2][2] * v[2],
    ]
}

/// Inverse by adjugate; `None` when |det| < 1e-12 or anything is non-finite.
fn inverse(a: &M3) -> Option<M3> {
    let c =
        |r1: usize, c1: usize, r2: usize, c2: usize| a[r1][c1] * a[r2][c2] - a[r1][c2] * a[r2][c1];
    let det = a[0][0] * c(1, 1, 2, 2) - a[0][1] * c(1, 0, 2, 2) + a[0][2] * c(1, 0, 2, 1);
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let inv = [
        [c(1, 1, 2, 2), -c(0, 1, 2, 2), c(0, 1, 1, 2)],
        [-c(1, 0, 2, 2), c(0, 0, 2, 2), -c(0, 0, 1, 2)],
        [c(1, 0, 2, 1), -c(0, 0, 2, 1), c(0, 0, 1, 1)],
    ];
    let mut o = [[0.0; 3]; 3];
    for r in 0..3 {
        for k in 0..3 {
            o[r][k] = inv[r][k] / det;
        }
    }
    o.iter().flatten().all(|v| v.is_finite()).then_some(o)
}

/// `XYZ_to_Rec709 * Bradford(shot white -> D65) * inverse(M) * diag(N)`, scaled
/// by the shot white's Y and then row-normalised so (1,1,1) maps to (1,1,1).
fn final_matrix(m: &M3, n: &[f64; 3]) -> Result<[f32; 9], DevelopError> {
    let unsupported = |why: &str| DevelopError::Unsupported(why.to_string());
    let inv = inverse(m).ok_or_else(|| unsupported("singular colour matrix"))?;
    let xyz_w = mat_vec(&inv, n);
    let y = xyz_w[1];
    if !y.is_finite() || y.abs() < 1e-12 || xyz_w.iter().any(|v| !v.is_finite()) {
        return Err(unsupported("shot white has no luminance"));
    }
    let xyz_w = [xyz_w[0] / y, 1.0, xyz_w[2] / y];
    let src = mat_vec(&BRADFORD, &xyz_w);
    let dst = mat_vec(&BRADFORD, &XYZ_D65);
    let binv = inverse(&BRADFORD).ok_or_else(|| unsupported("Bradford matrix"))?;
    let scale = [
        [dst[0] / src[0], 0.0, 0.0],
        [0.0, dst[1] / src[1], 0.0],
        [0.0, 0.0, dst[2] / src[2]],
    ];
    let ca = mat_mul(&binv, &mat_mul(&scale, &BRADFORD));
    let diag_n = [[n[0], 0.0, 0.0], [0.0, n[1], 0.0], [0.0, 0.0, n[2]]];
    let mut full = mat_mul(&XYZ_TO_REC709, &mat_mul(&ca, &mat_mul(&inv, &diag_n)));
    let mut out = [0.0f32; 9];
    for (r, row) in full.iter_mut().enumerate() {
        let sum: f64 = row.iter().map(|v| v / y).sum();
        if !sum.is_finite() || sum.abs() < 1e-9 {
            return Err(unsupported("colour matrix row has no gain"));
        }
        for (c, v) in row.iter().enumerate() {
            let e = v / y / sum;
            if !e.is_finite() {
                return Err(unsupported("colour matrix is not finite"));
            }
            out[r * 3 + c] = e as f32;
        }
    }
    Ok(out)
}

fn clean_text(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// The checks `plan` and `develop` share: frame consistency, supported layout
/// and level counts. Matrix checks live in `plan` only.
fn check_frame(frame: &RawFrame) -> Result<Kind, DevelopError> {
    frame
        .validate()
        .map_err(|e| DevelopError::Inconsistent(e.to_string()))?;
    let kind = match &frame.layout {
        SampleLayout::Cfa(p) => {
            if !((p.width == 2 && p.height == 2) || (p.width == 6 && p.height == 6)) {
                return Err(DevelopError::Unsupported(format!(
                    "{}x{} CFA (only 2x2 and 6x6 patterns are supported)",
                    p.width, p.height
                )));
            }
            if p.colors.iter().any(|&c| c > 2) {
                return Err(DevelopError::Unsupported(
                    "four-colour CFA (a fourth colour index)".into(),
                ));
            }
            if !(0..=2u8).all(|c| p.colors.contains(&c)) {
                return Err(DevelopError::Unsupported(
                    "CFA does not contain all of red, green and blue".into(),
                ));
            }
            Kind::Cfa(p.colors.clone(), p.width as usize)
        }
        SampleLayout::LinearRaw => {
            if frame.channels != 3 {
                return Err(DevelopError::Inconsistent(format!(
                    "LinearRaw frame has {} channels, expected 3",
                    frame.channels
                )));
            }
            Kind::Linear
        }
        SampleLayout::BlackIsZero => {
            return Err(DevelopError::Unsupported("monochrome".into()));
        }
    };
    let is_u16 = matches!(frame.pixels, RawPixels::U16(_));
    levels_ok(&frame.black_levels, &frame.white_levels, &kind, is_u16)
        .map_err(DevelopError::Inconsistent)?;
    Ok(kind)
}

/// Level counts must be 1, or one per CFA position (4 or 36) / channel (3); per index
/// the white must exceed the black. U16 whites cannot exceed 65535.
fn levels_ok(black: &[f32], white: &[u32], kind: &Kind, is_u16: bool) -> Result<(), String> {
    let positions = match kind {
        Kind::Cfa(_, n) => n * n,
        Kind::Linear => 3,
    };
    for (name, len) in [("black", black.len()), ("white", white.len())] {
        if len != 1 && len != positions {
            return Err(format!(
                "{len} {name} levels do not fit this layout (need 1 or {positions})"
            ));
        }
    }
    for i in 0..positions {
        let b = if black.len() == 1 { black[0] } else { black[i] };
        let w = if white.len() == 1 { white[0] } else { white[i] };
        if !b.is_finite() || (w as f32) <= b {
            return Err(format!("white level {w} does not exceed black level {b}"));
        }
        if is_u16 && w > 65535 {
            return Err(format!("white level {w} exceeds the 16-bit sample range"));
        }
    }
    Ok(())
}

fn check_recipe(
    frame: &RawFrame,
    kind: &Kind,
    recipe: &RawDevelopRecipe,
) -> Result<(), DevelopError> {
    let bad = |m: String| Err(DevelopError::RecipeMismatch(m));
    if recipe.recipe_version != RAW_RECIPE_VERSION {
        return bad(format!("recipe version {}", recipe.recipe_version));
    }
    if recipe.width != frame.width || recipe.height != frame.height {
        return bad(format!(
            "recipe is {}x{}, frame is {}x{}",
            recipe.width, recipe.height, frame.width, frame.height
        ));
    }
    match kind {
        Kind::Cfa(p, n) => {
            if recipe.cfa != p[..] {
                return bad("recipe CFA differs from the frame's".into());
            }
            if recipe.demosaic
                != if *n == 2 {
                    Demosaic::Bilinear
                } else {
                    Demosaic::XTransMean
                }
            {
                return bad("demosaic does not fit the CFA".into());
            }
        }
        Kind::Linear => {
            if !recipe.cfa.is_empty() {
                return bad("recipe has a CFA but the frame is LinearRaw".into());
            }
            if recipe.demosaic != Demosaic::NotNeeded {
                return bad("a LinearRaw frame needs no demosaic".into());
            }
        }
    }
    let is_u16 = matches!(frame.pixels, RawPixels::U16(_));
    if let Err(e) = levels_ok(&recipe.black_levels, &recipe.white_levels, kind, is_u16) {
        return bad(e);
    }
    if recipe.wb_gains.iter().any(|g| !g.is_finite() || *g <= 0.0) {
        return bad("white balance gain must be finite and positive".into());
    }
    if recipe.cam_to_rec709.iter().any(|v| !v.is_finite()) {
        return bad("colour matrix must be finite".into());
    }
    if recipe.orientation > 8 {
        return bad(format!("orientation {}", recipe.orientation));
    }
    Ok(())
}

/// The source pixel for output pixel `(x, y)`; `w`, `h` are the SOURCE dims.
fn source_of(orientation: u8, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
    match orientation {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (y, h - 1 - x),
        7 => (w - 1 - y, h - 1 - x),
        8 => (w - 1 - y, x),
        _ => (x, y),
    }
}

/// Same-colour mean demosaic of one pixel: the native colour is its own sample, each
/// other colour the f32 mean of that colour's samples in a 3x3 or 5x5 neighbourhood
/// inside the frame, accumulated in row-major order. A colour with no
/// sample in range (a 1-pixel-wide frame) is 0.
fn cfa_pixel(
    plane: &[f32],
    w: usize,
    h: usize,
    pat: &[u8],
    n: usize,
    x: usize,
    y: usize,
) -> [f32; 3] {
    let native = pat[(y % n) * n + (x % n)] as usize;
    let radius = if n == 2 { 1 } else { 2 };
    let mut sum = [0.0f32; 3];
    let mut count = [0u32; 3];
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let nx = x as i64 + dx;
            let ny = y as i64 + dy;
            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                continue;
            }
            let (nx, ny) = (nx as usize, ny as usize);
            let c = pat[(ny % n) * n + (nx % n)] as usize;
            sum[c] += plane[ny * w + nx];
            count[c] += 1;
        }
    }
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        out[c] = if c == native {
            plane[y * w + x]
        } else if count[c] > 0 {
            sum[c] / count[c] as f32
        } else {
            0.0
        };
    }
    out
}

/// [`plan`] then [`develop`]: the as-shot develop of a freshly opened file.
pub fn develop_as_shot(
    frame: &RawFrame,
    decoder: &str,
) -> Result<(LinearImage, RawDevelopRecipe), DevelopError> {
    let recipe = plan(frame, decoder)?;
    let image = develop(frame, &recipe)?;
    Ok((image, recipe))
}

/// The RAW develop as a [`crate::tiled::TileSource`]: each tile normalises
/// only its own CFA window, so no full-frame float plane is allocated. The
/// pixels are bit-identical to [`develop`].
pub struct RawTileSource<'a> {
    frame: &'a RawFrame,
    recipe: &'a RawDevelopRecipe,
    kind: Kind,
    out_width: u32,
    out_height: u32,
    win_plane: Vec<f32>,
}

impl<'a> RawTileSource<'a> {
    /// Check `frame` against `recipe` and prepare the source. Nothing is
    /// allocated until the first tile is filled.
    pub fn new(frame: &'a RawFrame, recipe: &'a RawDevelopRecipe) -> Result<Self, DevelopError> {
        let kind = check_frame(frame)?;
        check_recipe(frame, &kind, recipe)?;
        if let RawPixels::F32(v) = &frame.pixels {
            for (i, &s) in v.iter().enumerate() {
                if !s.is_finite() {
                    return Err(DevelopError::Inconsistent(format!(
                        "sample {i} is not finite"
                    )));
                }
            }
        }
        let (w, h) = (frame.width as usize, frame.height as usize);
        let (ow, oh) = if (5..=8).contains(&recipe.orientation) {
            (h, w)
        } else {
            (w, h)
        };
        ow.checked_mul(oh)
            .ok_or_else(|| DevelopError::Inconsistent("output dimensions overflow".to_string()))?;
        Ok(Self {
            frame,
            recipe,
            kind,
            out_width: ow as u32,
            out_height: oh as u32,
            win_plane: Vec::new(),
        })
    }

    fn window_elems(&self, edge: u32) -> Result<usize, crate::tiled::TiledImageError> {
        match self.kind {
            Kind::Cfa(_, n) => (edge as usize + if n == 2 { 2 } else { 4 })
                .checked_mul(edge as usize + if n == 2 { 2 } else { 4 })
                .ok_or(crate::tiled::TiledImageError::Overflow {
                    context: "RAW tile window",
                }),
            Kind::Linear => Ok(0),
        }
    }
}

impl crate::tiled::TileSource for RawTileSource<'_> {
    fn dimensions(&self) -> (u32, u32) {
        (self.out_width, self.out_height)
    }

    fn scratch_bytes(&self, edge: u32) -> Result<u64, crate::tiled::TiledImageError> {
        Ok(self.window_elems(edge)? as u64 * 4)
    }

    fn fill_tile(
        &mut self,
        edge: u32,
        tx: u32,
        ty: u32,
        interior_w: usize,
        interior_h: usize,
        dst_tile: &mut [[f32; 4]],
    ) -> Result<(), crate::tiled::TiledImageError> {
        let elems = self.window_elems(edge)?;
        if self.win_plane.len() != elems {
            // The caller leased `scratch_bytes(edge)` before this first fill.
            self.win_plane = vec![0.0f32; elems];
        }
        let frame = self.frame;
        let recipe = self.recipe;
        let w = frame.width as usize;
        let h = frame.height as usize;
        let black = &recipe.black_levels;
        let white = &recipe.white_levels;
        let level = |v: &[f32], i: usize| if v.len() == 1 { v[0] } else { v[i] };
        let level_w = |v: &[u32], i: usize| if v.len() == 1 { v[0] } else { v[i] } as f32;
        let sample_at = |i: usize| -> f32 {
            match &frame.pixels {
                RawPixels::U16(v) => f32::from(v[i]),
                RawPixels::F32(v) => v[i],
            }
        };
        let edge_us = edge as usize;
        let m = &recipe.cam_to_rec709;
        let win_plane = &mut self.win_plane;
        let dx0 = tx as usize * edge_us;
        let dy0 = ty as usize * edge_us;
        match &self.kind {
            Kind::Cfa(p, n) => {
                let radius = if *n == 2 { 1usize } else { 2usize };
                let (c0x, c0y) = source_of(recipe.orientation, dx0, dy0, w, h);
                let (c1x, c1y) = source_of(
                    recipe.orientation,
                    dx0 + interior_w - 1,
                    dy0 + interior_h - 1,
                    w,
                    h,
                );
                let (sx_min, sx_max) = (c0x.min(c1x), c0x.max(c1x));
                let (sy_min, sy_max) = (c0y.min(c1y), c0y.max(c1y));
                let win_x0 = sx_min.saturating_sub(radius);
                let win_x1 = (sx_max + radius).min(w - 1);
                let win_y0 = sy_min.saturating_sub(radius);
                let win_y1 = (sy_max + radius).min(h - 1);
                let win_w = win_x1 - win_x0 + 1;

                for sy in win_y0..=win_y1 {
                    let dst_row = (sy - win_y0) * win_w;
                    let src_row = sy * w;
                    let y_mod = (sy % n) * n;
                    for sx in win_x0..=win_x1 {
                        let s = sample_at(src_row + sx);
                        let pos = y_mod + (sx % n);
                        let colour = p[pos] as usize;
                        let b = level(black, pos);
                        let range = level_w(white, pos) - b;
                        let v = ((s - b) / range).clamp(0.0, 1.0);
                        win_plane[dst_row + (sx - win_x0)] = (v * recipe.wb_gains[colour]).min(1.0);
                    }
                }

                for ldy in 0..interior_h {
                    let y = dy0 + ldy;
                    let dst_row = ldy * edge_us;
                    for ldx in 0..interior_w {
                        let x = dx0 + ldx;
                        let (sx, sy) = source_of(recipe.orientation, x, y, w, h);
                        let native = p[(sy % n) * n + (sx % n)] as usize;
                        let mut sum = [0.0f32; 3];
                        let mut count = [0u32; 3];
                        for dy in -(radius as i64)..=radius as i64 {
                            for dx in -(radius as i64)..=radius as i64 {
                                let nx = sx as i64 + dx;
                                let ny = sy as i64 + dy;
                                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                                    continue;
                                }
                                let (nx, ny) = (nx as usize, ny as usize);
                                let c = p[(ny % n) * n + (nx % n)] as usize;
                                sum[c] += win_plane[(ny - win_y0) * win_w + (nx - win_x0)];
                                count[c] += 1;
                            }
                        }
                        let mut rgb = [0.0f32; 3];
                        let centre_val = win_plane[(sy - win_y0) * win_w + (sx - win_x0)];
                        for c in 0..3 {
                            rgb[c] = if c == native {
                                centre_val
                            } else if count[c] > 0 {
                                sum[c] / count[c] as f32
                            } else {
                                0.0
                            };
                        }
                        dst_tile[dst_row + ldx] = [
                            m[0] * rgb[0] + m[1] * rgb[1] + m[2] * rgb[2],
                            m[3] * rgb[0] + m[4] * rgb[1] + m[5] * rgb[2],
                            m[6] * rgb[0] + m[7] * rgb[1] + m[8] * rgb[2],
                            1.0,
                        ];
                    }
                }
            }
            Kind::Linear => {
                for ldy in 0..interior_h {
                    let y = dy0 + ldy;
                    let dst_row = ldy * edge_us;
                    for ldx in 0..interior_w {
                        let x = dx0 + ldx;
                        let (sx, sy) = source_of(recipe.orientation, x, y, w, h);
                        let base = (sy * w + sx) * 3;
                        let mut rgb = [0.0f32; 3];
                        for (c, slot) in rgb.iter_mut().enumerate() {
                            let s = sample_at(base + c);
                            let b = level(black, c);
                            let range = level_w(white, c) - b;
                            let v = ((s - b) / range).clamp(0.0, 1.0);
                            *slot = (v * recipe.wb_gains[c]).min(1.0);
                        }
                        dst_tile[dst_row + ldx] = [
                            m[0] * rgb[0] + m[1] * rgb[1] + m[2] * rgb[2],
                            m[3] * rgb[0] + m[4] * rgb[1] + m[5] * rgb[2],
                            m[6] * rgb[0] + m[7] * rgb[1] + m[8] * rgb[2],
                            1.0,
                        ];
                    }
                }
            }
        }
        Ok(())
    }
}

/// Develop `frame` with `recipe` directly into a [`crate::tiled::TiledImage`]
/// through [`RawTileSource`]. Produces bit-identical pixels to [`develop`].
pub fn develop_tiled(
    frame: &RawFrame,
    recipe: &RawDevelopRecipe,
    edge: u32,
    halo: u32,
    spill: bool,
    governor: &fotella_core::MemoryGovernor,
) -> Result<crate::tiled::TiledImage, DevelopError> {
    let mut source = RawTileSource::new(frame, recipe)?;
    Ok(crate::tiled::TiledImage::from_source(
        &mut source,
        edge,
        halo,
        spill,
        governor,
    )?)
}

/// [`plan`] then [`develop_tiled`]: the tiled as-shot develop of a freshly
/// opened RAW frame.
pub fn develop_as_shot_tiled(
    frame: &RawFrame,
    decoder: &str,
    edge: u32,
    halo: u32,
    spill: bool,
    governor: &fotella_core::MemoryGovernor,
) -> Result<(crate::tiled::TiledImage, RawDevelopRecipe), DevelopError> {
    let recipe = plan(frame, decoder)?;
    let tiled = develop_tiled(frame, &recipe, edge, halo, spill, governor)?;
    Ok((tiled, recipe))
}

// ---------------------------------------------------------------------------
// Recipe grammar.
//
// A recipe is a flat list of `name=value` fields so the sidecar can store it
// as keys in the v2 edit section. Floats use Rust's shortest round-trip
// formatting, so parse(write(x)) == x bit for bit. Lists are comma-separated
// with no spaces; an empty list is `none`.

impl Demosaic {
    fn as_str(self) -> &'static str {
        match self {
            Demosaic::Bilinear => "bilinear",
            Demosaic::NotNeeded => "none",
            Demosaic::XTransMean => "xtrans_mean_5x5",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "bilinear" => Some(Demosaic::Bilinear),
            "none" => Some(Demosaic::NotNeeded),
            "xtrans_mean_5x5" => Some(Demosaic::XTransMean),
            _ => None,
        }
    }
}

impl WhiteBalanceSource {
    fn as_str(self) -> &'static str {
        match self {
            WhiteBalanceSource::AsShot => "as_shot",
            WhiteBalanceSource::FallbackD65 => "fallback_d65",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "as_shot" => Some(WhiteBalanceSource::AsShot),
            "fallback_d65" => Some(WhiteBalanceSource::FallbackD65),
            _ => None,
        }
    }
}

impl MatrixRule {
    fn as_str(self) -> &'static str {
        match self {
            MatrixRule::Interpolated => "interpolated",
            MatrixRule::Single => "single",
            MatrixRule::NearestD65 => "nearest_d65",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "interpolated" => Some(MatrixRule::Interpolated),
            "single" => Some(MatrixRule::Single),
            "nearest_d65" => Some(MatrixRule::NearestD65),
            _ => None,
        }
    }
}

fn join<T: std::fmt::Display>(values: &[T]) -> String {
    if values.is_empty() {
        return "none".to_string();
    }
    values
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn split<T: std::str::FromStr>(field: &'static str, s: &str) -> Result<Vec<T>, DevelopError> {
    if s == "none" {
        return Ok(Vec::new());
    }
    s.split(',')
        .map(|v| {
            v.parse().map_err(|_| DevelopError::BadRecipe {
                field,
                message: format!("{v:?} is not a number"),
            })
        })
        .collect()
}

fn fixed<const N: usize>(field: &'static str, s: &str) -> Result<[f32; N], DevelopError> {
    let v: Vec<f32> = split(field, s)?;
    if v.iter().any(|x| !x.is_finite()) {
        return Err(DevelopError::BadRecipe {
            field,
            message: "values must be finite".into(),
        });
    }
    v.try_into().map_err(|v: Vec<f32>| DevelopError::BadRecipe {
        field,
        message: format!("expected {N} values, got {}", v.len()),
    })
}

impl RawDevelopRecipe {
    /// Every field name [`to_fields`](Self::to_fields) writes, so a writer can
    /// remove stale fields when a record no longer has a recipe.
    pub const FIELD_NAMES: [&'static str; 18] = [
        "recipe_version",
        "decoder",
        "make",
        "model",
        "frame",
        "cfa",
        "black",
        "white",
        "wb_gains",
        "wb_source",
        "illuminants",
        "cct",
        "matrix_weight",
        "matrix_rule",
        "cam_to_rec709",
        "demosaic",
        "orientation",
        "end",
    ];

    /// The recipe as `(field, value)` pairs in [`FIELD_NAMES`](Self::FIELD_NAMES)
    /// order. The final `end=1` field marks a complete write.
    pub fn to_fields(&self) -> Vec<(&'static str, String)> {
        let cct = self
            .cct_kelvin
            .map_or_else(|| "unknown".to_string(), |k| k.to_string());
        vec![
            ("recipe_version", self.recipe_version.to_string()),
            ("decoder", self.decoder.clone()),
            ("make", self.make.clone()),
            ("model", self.model.clone()),
            ("frame", format!("{}x{}", self.width, self.height)),
            ("cfa", join(&self.cfa)),
            ("black", join(&self.black_levels)),
            ("white", join(&self.white_levels)),
            ("wb_gains", join(&self.wb_gains)),
            ("wb_source", self.wb_source.as_str().to_string()),
            ("illuminants", join(&self.illuminants)),
            ("cct", cct),
            ("matrix_weight", self.matrix_weight.to_string()),
            ("matrix_rule", self.matrix_rule.as_str().to_string()),
            ("cam_to_rec709", join(&self.cam_to_rec709)),
            ("demosaic", self.demosaic.as_str().to_string()),
            ("orientation", self.orientation.to_string()),
            ("end", "1".to_string()),
        ]
    }

    /// Rebuild a recipe from stored fields. `get` returns a field's stored
    /// value by name. Every field is required and parsed strictly; a recipe
    /// version other than [`RAW_RECIPE_VERSION`] is refused rather than read
    /// with the wrong meaning.
    pub fn from_fields<F>(get: F) -> Result<Self, DevelopError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let field = |name: &'static str| {
            get(name).ok_or(DevelopError::BadRecipe {
                field: name,
                message: "missing".into(),
            })
        };
        let bad = |name: &'static str, message: String| DevelopError::BadRecipe {
            field: name,
            message,
        };
        let number = |name: &'static str| -> Result<u64, DevelopError> {
            let v = field(name)?;
            v.parse()
                .map_err(|_| bad(name, format!("{v:?} is not a number")))
        };

        if field("end")? != "1" {
            return Err(bad("end", "recipe write was not completed".into()));
        }
        let recipe_version = number("recipe_version")?;
        if recipe_version != u64::from(RAW_RECIPE_VERSION) {
            return Err(bad(
                "recipe_version",
                format!("unsupported version {recipe_version}"),
            ));
        }
        let frame = field("frame")?;
        let (width, height) = frame
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .ok_or_else(|| bad("frame", format!("{frame:?} is not WxH")))?;
        let black_levels: Vec<f32> = split("black", &field("black")?)?;
        if black_levels.iter().any(|b| !b.is_finite()) {
            return Err(bad("black", "values must be finite".into()));
        }
        let cct = field("cct")?;
        let cct_kelvin = if cct == "unknown" {
            None
        } else {
            let k: f32 = cct
                .parse()
                .map_err(|_| bad("cct", format!("{cct:?} is not a number")))?;
            if !k.is_finite() {
                return Err(bad("cct", "must be finite".into()));
            }
            Some(k)
        };
        let matrix_weight: f32 = {
            let v = field("matrix_weight")?;
            v.parse()
                .ok()
                .filter(|w: &f32| (0.0..=1.0).contains(w))
                .ok_or_else(|| bad("matrix_weight", format!("{v:?} is not in 0..=1")))?
        };
        fn enum_field<T>(
            name: &'static str,
            raw: String,
            parse: fn(&str) -> Option<T>,
        ) -> Result<T, DevelopError> {
            parse(&raw).ok_or_else(|| DevelopError::BadRecipe {
                field: name,
                message: format!("unknown value {raw:?}"),
            })
        }
        let wb_source = enum_field("wb_source", field("wb_source")?, WhiteBalanceSource::parse)?;
        let matrix_rule = enum_field("matrix_rule", field("matrix_rule")?, MatrixRule::parse)?;
        let demosaic = enum_field("demosaic", field("demosaic")?, Demosaic::parse)?;
        let orientation = number("orientation")?;
        if orientation > 8 {
            return Err(bad("orientation", format!("{orientation} is not 0..=8")));
        }
        Ok(Self {
            recipe_version: RAW_RECIPE_VERSION,
            decoder: field("decoder")?,
            make: field("make")?,
            model: field("model")?,
            width,
            height,
            cfa: split("cfa", &field("cfa")?)?,
            black_levels,
            white_levels: split("white", &field("white")?)?,
            wb_gains: fixed("wb_gains", &field("wb_gains")?)?,
            wb_source,
            illuminants: split("illuminants", &field("illuminants")?)?,
            cct_kelvin,
            matrix_weight,
            matrix_rule,
            cam_to_rec709: fixed("cam_to_rec709", &field("cam_to_rec709")?)?,
            demosaic,
            orientation: orientation as u8,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::{CfaPattern, ColorMatrix};
    use std::collections::HashMap;

    const M_D65: [f32; 9] = [
        0.6722, -0.0635, -0.0963, -0.4287, 1.2460, 0.2028, -0.0908, 0.2162, 0.5668,
    ];
    const XYZ_A: [f64; 3] = [1.09850, 1.0, 0.35585];

    /// A tungsten matrix: the D65 one with the XYZ axes scaled, so it is
    /// invertible and different.
    fn m_a() -> [f32; 9] {
        let mut m = M_D65;
        for r in 0..3 {
            m[r * 3] *= 1.03;
            m[r * 3 + 2] *= 0.95;
        }
        m
    }

    fn cfa(name: &str, w: u32, h: u32, colors: Vec<u8>) -> SampleLayout {
        SampleLayout::Cfa(CfaPattern {
            name: name.into(),
            width: w,
            height: h,
            colors,
        })
    }

    fn rggb() -> SampleLayout {
        cfa("RGGB", 2, 2, vec![0, 1, 1, 2])
    }

    fn synth_frame(wb: [f32; 4]) -> RawFrame {
        let (w, h) = (16u32, 12u32);
        let pixels = (0..w * h).map(|i| 512 + (i * 37 % 15000) as u16).collect();
        RawFrame {
            width: w,
            height: h,
            bits_per_sample: 14,
            channels: 1,
            layout: rggb(),
            black_levels: vec![512.0],
            white_levels: vec![16383],
            wb_coeffs: wb,
            color_matrices: vec![
                ColorMatrix {
                    illuminant: 17,
                    xyz_to_cam: m_a().to_vec(),
                },
                ColorMatrix {
                    illuminant: 21,
                    xyz_to_cam: M_D65.to_vec(),
                },
            ],
            orientation: 1,
            make: " Test\u{0}Make ".into(),
            model: "Model".into(),
            pixels: RawPixels::U16(pixels),
        }
    }

    fn wb_for(m: &[f32; 9], xyz: [f64; 3]) -> [f32; 4] {
        let mm =
            [[m[0], m[1], m[2]], [m[3], m[4], m[5]], [m[6], m[7], m[8]]].map(|r| r.map(f64::from));
        let n = mat_vec(&mm, &xyz);
        [(n[1] / n[0]) as f32, 1.0, (n[1] / n[2]) as f32, f32::NAN]
    }

    fn identity_recipe(frame: &RawFrame, kind_linear: bool) -> RawDevelopRecipe {
        RawDevelopRecipe {
            recipe_version: RAW_RECIPE_VERSION,
            decoder: "t".into(),
            make: String::new(),
            model: String::new(),
            width: frame.width,
            height: frame.height,
            cfa: if kind_linear {
                vec![]
            } else {
                vec![0, 1, 1, 2]
            },
            black_levels: vec![0.0],
            white_levels: vec![1],
            wb_gains: [1.0; 3],
            wb_source: WhiteBalanceSource::AsShot,
            illuminants: vec![],
            cct_kelvin: None,
            matrix_weight: 1.0,
            matrix_rule: MatrixRule::Single,
            cam_to_rec709: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            demosaic: if kind_linear {
                Demosaic::NotNeeded
            } else {
                Demosaic::Bilinear
            },
            orientation: 1,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn bilinear_matches_hand_computed_values() {
        let rows = [
            [0.1f32, 0.2, 0.3, 0.4],
            [0.5, 0.6, 0.7, 0.8],
            [0.9, 0.25, 0.5, 0.45],
            [0.15, 0.35, 0.55, 0.65],
        ];
        let frame = RawFrame {
            width: 4,
            height: 4,
            bits_per_sample: 16,
            channels: 1,
            layout: rggb(),
            black_levels: vec![0.0],
            white_levels: vec![1],
            wb_coeffs: [1.0, 1.0, 1.0, f32::NAN],
            color_matrices: vec![],
            orientation: 1,
            make: String::new(),
            model: String::new(),
            pixels: RawPixels::F32(rows.iter().flatten().copied().collect()),
        };
        let img = develop(&frame, &identity_recipe(&frame, false)).unwrap();
        let px = |x: usize, y: usize| img.pixels()[y * 4 + x];
        // (1,1) is blue: R is the mean of the four diagonals, G of the four
        // edge neighbours.
        let p = px(1, 1);
        assert!(close(p[0], (0.1 + 0.3 + 0.9 + 0.5) / 4.0));
        assert!(close(p[1], (0.2 + 0.5 + 0.7 + 0.25) / 4.0));
        assert!(close(p[2], 0.6));
        // (0,0) corner red: G from two neighbours, B from the one diagonal.
        let p = px(0, 0);
        assert!(close(p[0], 0.1));
        assert!(close(p[1], (0.2 + 0.5) / 2.0));
        assert!(close(p[2], 0.6));
        // (2,0) top-edge red: three green neighbours, two blue diagonals.
        let p = px(2, 0);
        assert!(close(p[1], (0.2 + 0.4 + 0.7) / 3.0));
        assert!(close(p[2], (0.6 + 0.8) / 2.0));
        // (1,0) green on a red row: R from left and right, B from below.
        let p = px(1, 0);
        assert!(close(p[0], (0.1 + 0.3) / 2.0));
        assert!(close(p[1], 0.2));
        assert!(close(p[2], 0.6));
        assert_eq!(p[3], 1.0);
    }

    #[test]
    fn neutral_maps_to_neutral_through_final_matrix() {
        for wb in [
            wb_for(&m_a(), XYZ_A),
            wb_for(&M_D65, XYZ_D65),
            [f32::NAN; 4],
        ] {
            let r = plan(&synth_frame(wb), "t").unwrap();
            let m = r.cam_to_rec709;
            for row in 0..3 {
                let s = m[row * 3] + m[row * 3 + 1] + m[row * 3 + 2];
                assert!((s - 1.0).abs() < 1e-5, "row {row} sums to {s}");
            }
        }
    }

    #[test]
    fn dual_illuminant_weight_tracks_shot_temperature() {
        let d65 = plan(&synth_frame(wb_for(&M_D65, XYZ_D65)), "t").unwrap();
        assert_eq!(d65.matrix_rule, MatrixRule::Interpolated);
        let t = d65.cct_kelvin.unwrap();
        assert!((t - 6500.0).abs() < 150.0, "cct {t}");
        assert!(d65.matrix_weight < 0.05, "weight {}", d65.matrix_weight);

        let a = plan(&synth_frame(wb_for(&m_a(), XYZ_A)), "t").unwrap();
        let t = a.cct_kelvin.unwrap();
        assert!((t - 2850.0).abs() < 150.0, "cct {t}");
        assert!(a.matrix_weight > 0.95, "weight {}", a.matrix_weight);
        assert_eq!(a.illuminants, vec![17, 21]);
        assert_eq!(a.make, "Test Make");
    }

    #[test]
    fn unknown_illuminant_uses_nearest_d65() {
        let mut f = synth_frame(wb_for(&M_D65, XYZ_D65));
        f.color_matrices[0].illuminant = 255;
        let r = plan(&f, "t").unwrap();
        assert_eq!(r.matrix_rule, MatrixRule::NearestD65);
        assert_eq!(r.matrix_weight, 1.0);
        // Illuminant 21 (6500 K) is the only known one and is the D65 matrix.
        let t = r.cct_kelvin.unwrap();
        assert!((t - 6500.0).abs() < 150.0, "cct {t}");
        // No known temperature at all: the first matrix is used.
        f.color_matrices[1].illuminant = 255;
        assert_eq!(plan(&f, "t").unwrap().matrix_rule, MatrixRule::NearestD65);
        // Fallback white balance records D65 at 6504 K.
        f.wb_coeffs = [f32::NAN; 4];
        let r = plan(&f, "t").unwrap();
        assert_eq!(r.wb_source, WhiteBalanceSource::FallbackD65);
        assert_eq!(r.cct_kelvin, Some(6504.0));
    }

    #[test]
    fn orientation_6_rotates_clockwise() {
        // 3 wide, 2 tall, LinearRaw; red encodes the source position.
        let mut px = Vec::new();
        for y in 0..2 {
            for x in 0..3 {
                px.extend([(y * 3 + x) as f32 / 10.0, 0.0, 0.0]);
            }
        }
        let frame = RawFrame {
            width: 3,
            height: 2,
            bits_per_sample: 16,
            channels: 3,
            layout: SampleLayout::LinearRaw,
            black_levels: vec![0.0],
            white_levels: vec![1],
            wb_coeffs: [1.0, 1.0, 1.0, f32::NAN],
            color_matrices: vec![],
            orientation: 6,
            make: String::new(),
            model: String::new(),
            pixels: RawPixels::F32(px),
        };
        let mut recipe = identity_recipe(&frame, true);
        recipe.orientation = 6;
        let img = develop(&frame, &recipe).unwrap();
        assert_eq!((img.width(), img.height()), (2, 3));
        let red: Vec<f32> = img.pixels().iter().map(|p| p[0]).collect();
        // Rotating [[0 1 2],[3 4 5]] clockwise gives [[3 0],[4 1],[5 2]].
        let want = [3.0, 0.0, 4.0, 1.0, 5.0, 2.0].map(|v: f32| v / 10.0);
        for (g, w) in red.iter().zip(want) {
            assert!(close(*g, w), "{red:?}");
        }
    }

    #[test]
    fn four_colour_and_malformed_cfa_are_unsupported() {
        let mut f = synth_frame(wb_for(&M_D65, XYZ_D65));
        f.layout = cfa("RGBE", 2, 2, vec![0, 1, 2, 3]);
        assert!(matches!(plan(&f, "t"), Err(DevelopError::Unsupported(m)) if m.contains("four")));
        f.layout = cfa("XTRANS", 6, 6, vec![1; 36]);
        assert!(
            matches!(plan(&f, "t"), Err(DevelopError::Unsupported(m)) if m.contains("all of red"))
        );
        f.layout = SampleLayout::BlackIsZero;
        assert!(matches!(plan(&f, "t"), Err(DevelopError::Unsupported(m)) if m == "monochrome"));
        let mut f = synth_frame(wb_for(&M_D65, XYZ_D65));
        f.color_matrices[0].xyz_to_cam = vec![0.0; 12];
        assert!(matches!(plan(&f, "t"), Err(DevelopError::Unsupported(_))));
        f.color_matrices.clear();
        assert!(matches!(plan(&f, "t"), Err(DevelopError::Unsupported(_))));
    }

    #[test]
    fn xtrans_develop_round_trips_and_matches_tiled_at_all_orientations() {
        let pattern: Vec<u8> = "GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG"
            .bytes()
            .map(|c| match c {
                b'R' => 0,
                b'G' => 1,
                _ => 2,
            })
            .collect();
        let mut f = synth_frame([1.0, 1.0, 1.0, f32::NAN]);
        f.layout = cfa("XTRANS", 6, 6, pattern.clone());
        f.black_levels = vec![0.0; 36];
        f.white_levels = vec![1000; 36];
        f.pixels = RawPixels::U16(
            (0..f.width * f.height)
                .map(|i| {
                    let pos =
                        (i as usize / f.width as usize % 6) * 6 + i as usize % f.width as usize % 6;
                    [200, 400, 600][pattern[pos] as usize]
                })
                .collect(),
        );
        for orientation in 1..=8 {
            f.orientation = orientation;
            let mut recipe = plan(&f, "test").unwrap();
            assert_eq!(recipe.demosaic, Demosaic::XTransMean);
            let fields: HashMap<String, String> = recipe
                .to_fields()
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
            assert_eq!(
                RawDevelopRecipe::from_fields(|k| fields.get(k).cloned()).unwrap(),
                recipe
            );
            recipe.cam_to_rec709 = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
            let full = develop(&f, &recipe).unwrap();
            for pixel in full.pixels() {
                assert!(
                    close(pixel[0], 0.2) && close(pixel[1], 0.4) && close(pixel[2], 0.6),
                    "{pixel:?}"
                );
            }
            let governor = fotella_core::MemoryGovernor::new(1 << 30).unwrap();
            let tiled = develop_tiled(&f, &recipe, 6, 1, true, &governor).unwrap();
            assert_eq!(
                tiled.to_linear_diagnostic().unwrap(),
                full,
                "orientation {orientation}"
            );
            drop(tiled);
            assert!(governor.snapshot().is_settled());
        }
    }

    #[test]
    fn recipe_fields_round_trip_bit_exact() {
        let r = plan(&synth_frame(wb_for(&m_a(), XYZ_A)), "rawler-test").unwrap();
        let map: HashMap<String, String> = r
            .to_fields()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        let back = RawDevelopRecipe::from_fields(|k| map.get(k).cloned()).unwrap();
        assert_eq!(back, r);
        for (a, b) in back.cam_to_rec709.iter().zip(&r.cam_to_rec709) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        for (a, b) in back.wb_gains.iter().zip(&r.wb_gains) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        assert_eq!(
            back.cct_kelvin.map(f32::to_bits),
            r.cct_kelvin.map(f32::to_bits)
        );
        assert_eq!(back.matrix_weight.to_bits(), r.matrix_weight.to_bits());
    }

    #[test]
    fn bad_recipe_field_is_refused() {
        let r = plan(&synth_frame(wb_for(&M_D65, XYZ_D65)), "t").unwrap();
        let mut map: HashMap<String, String> = r
            .to_fields()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        map.insert("cam_to_rec709".into(), "1,2,3".into());
        assert!(matches!(
            RawDevelopRecipe::from_fields(|k| map.get(k).cloned()),
            Err(DevelopError::BadRecipe {
                field: "cam_to_rec709",
                ..
            })
        ));
        map.remove("end");
        assert!(RawDevelopRecipe::from_fields(|k| map.get(k).cloned()).is_err());
    }

    #[test]
    fn develop_checks_recipe_against_frame() {
        let f = synth_frame(wb_for(&M_D65, XYZ_D65));
        let r = plan(&f, "t").unwrap();
        let (img, _) = develop_as_shot(&f, "t").unwrap();
        assert_eq!((img.width(), img.height()), (16, 12));
        let mut bad = r.clone();
        bad.width = 8;
        assert!(matches!(
            develop(&f, &bad),
            Err(DevelopError::RecipeMismatch(_))
        ));
        let mut bad = r.clone();
        bad.wb_gains[0] = 0.0;
        assert!(matches!(
            develop(&f, &bad),
            Err(DevelopError::RecipeMismatch(_))
        ));
        let mut bad = r;
        bad.white_levels = vec![100];
        assert!(matches!(
            develop(&f, &bad),
            Err(DevelopError::RecipeMismatch(_))
        ));
    }

    #[test]
    fn develop_tiled_is_bit_identical_to_develop_for_every_orientation() {
        for orientation in 1..=8u8 {
            let mut f = synth_frame(wb_for(&M_D65, XYZ_D65));
            f.orientation = orientation;
            let (want, recipe) = develop_as_shot(&f, "t").unwrap();
            let governor = fotella_core::MemoryGovernor::new(1 << 30).unwrap();
            let tiled = develop_tiled(&f, &recipe, 6, 1, true, &governor).unwrap();
            let got = tiled.to_linear_diagnostic().unwrap();
            assert_eq!(got, want, "orientation {orientation}");
            drop(tiled);
            assert!(governor.snapshot().is_settled());
        }
    }
}
