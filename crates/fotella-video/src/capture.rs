//! Frame capture: the seam from one video frame into still editing.
//!
//! [`capture_still`] converts a frame's Y'CbCr planes into a
//! [`LinearImage`], linear-light Rec.709 like every other still, under a
//! lease. The conversion follows the frame's own description: range, then
//! matrix coefficients to R'G'B', then the transfer to linear light, then the
//! primaries to Rec.709. Nothing is clamped on the way, so a BT.2020 or
//! Display P3 colour outside Rec.709 keeps its negative or above-one
//! channels, as decode does for a wide-gamut still. Where the frame leaves a
//! property unspecified, capture assumes BT.709 and says so in a diagnostic.
//!
//! A [`CapturedStill`] is a leased frame in memory that the version 2
//! executor can render. It is not an asset: capture writes no file, adds no
//! catalog entry, and records no source-video provenance or export colour
//! record. Its timestamp, duration and colour fields live only as long as
//! the value does.

use fotella_core::{MemoryError, MemoryGovernor, MemoryKind, MemoryLease};
use fotella_image::tiled::{FnTileSource, TileSource};
use fotella_image::{Diagnostic, DiagnosticKind, LinearImage};

use crate::frame::{
    ChromaSubsampling, ColourPrimaries, ColourRange, FramePayload, MatrixCoefficients, MediaTime,
    TransferCharacteristic, VideoColour, VideoError, VideoFrame,
};

/// One captured frame in the working format, leased, with where it came
/// from and what capture assumed.
#[derive(Debug)]
pub struct CapturedStill {
    image: LinearImage,
    lease: MemoryLease,
    /// The source frame's presentation timestamp.
    pub timestamp: MediaTime,
    /// The source frame's duration.
    pub duration: MediaTime,
    /// The source frame's colour description, as the stream gave it.
    pub colour: VideoColour,
    /// What capture assumed.
    pub diagnostics: Vec<Diagnostic>,
}

impl CapturedStill {
    /// The working pixels.
    pub fn image(&self) -> &LinearImage {
        &self.image
    }

    /// Bytes the still leases.
    pub fn leased_bytes(&self) -> u64 {
        self.lease.bytes()
    }

    /// A tile source over the still, which the version 2 executor renders
    /// like any decoded photo.
    pub fn tile_source(&self) -> impl TileSource + '_ {
        let w = self.image.width();
        FnTileSource::new(w, self.image.height(), move |x, y| {
            self.image.pixels()[(y * w + x) as usize]
        })
    }
}

/// A code to its normalised value under the frame's range.
type Normalise = Box<dyn Fn(u16) -> f64>;

fn assume(diagnostics: &mut Vec<Diagnostic>, text: &str) {
    diagnostics.push(Diagnostic {
        kind: DiagnosticKind::Assumption,
        text: text.into(),
    });
}

/// CIE 1931 xy of the red, green and blue primaries; every listed set has a
/// D65 white.
fn chromaticities(p: ColourPrimaries) -> [[f64; 2]; 3] {
    match p {
        ColourPrimaries::Bt709 | ColourPrimaries::Unspecified => {
            [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]]
        }
        ColourPrimaries::Bt601_625 => [[0.64, 0.33], [0.29, 0.60], [0.15, 0.06]],
        ColourPrimaries::Bt601_525 => [[0.630, 0.340], [0.310, 0.595], [0.155, 0.070]],
        ColourPrimaries::Bt2020 => [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]],
        ColourPrimaries::DisplayP3 => [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060]],
    }
}

const D65: [f64; 2] = [0.3127, 0.3290];

type M3 = [[f64; 3]; 3];

fn mul(a: &M3, b: &M3) -> M3 {
    let mut out = [[0.0; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn inverse(m: &M3) -> M3 {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let c =
        |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    [
        [
            c(1, 2, 1, 2) / det,
            -c(0, 2, 1, 2) / det,
            c(0, 1, 1, 2) / det,
        ],
        [
            -c(1, 2, 0, 2) / det,
            c(0, 2, 0, 2) / det,
            -c(0, 1, 0, 2) / det,
        ],
        [
            c(1, 2, 0, 1) / det,
            -c(0, 2, 0, 1) / det,
            c(0, 1, 0, 1) / det,
        ],
    ]
}

/// RGB to XYZ for primaries with a D65 white (SMPTE RP 177).
fn rgb_to_xyz(p: ColourPrimaries) -> M3 {
    let xyz = |[x, y]: [f64; 2]| [x / y, 1.0, (1.0 - x - y) / y];
    let [r, g, b] = chromaticities(p).map(xyz);
    let primaries = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
    let w = xyz(D65);
    let inv = inverse(&primaries);
    let s: [f64; 3] = std::array::from_fn(|i| (0..3).map(|k| inv[i][k] * w[k]).sum());
    std::array::from_fn(|i| std::array::from_fn(|j| primaries[i][j] * s[j]))
}

/// The matrix from linear `p` RGB to linear Rec.709.
fn to_rec709(p: ColourPrimaries) -> M3 {
    mul(
        &inverse(&rgb_to_xyz(ColourPrimaries::Bt709)),
        &rgb_to_xyz(p),
    )
}

/// Kr and Kb.
fn luma_coefficients(m: MatrixCoefficients) -> Option<(f64, f64)> {
    match m {
        MatrixCoefficients::Bt709 | MatrixCoefficients::Unspecified => Some((0.2126, 0.0722)),
        MatrixCoefficients::Bt601 => Some((0.299, 0.114)),
        MatrixCoefficients::Bt2020Ncl => Some((0.2627, 0.0593)),
        MatrixCoefficients::Identity => None,
    }
}

/// Encoded value to linear light, extended to negative values by symmetry
/// so footroom and out-of-gamut values are not clamped.
fn to_linear(t: TransferCharacteristic, v: f64) -> f64 {
    let f = |a: f64| match t {
        TransferCharacteristic::Srgb => {
            if a <= 0.04045 {
                a / 12.92
            } else {
                ((a + 0.055) / 1.055).powf(2.4)
            }
        }
        TransferCharacteristic::Linear => a,
        // BT.709 OETF inverse; the unspecified case is assumed BT.709.
        _ => {
            if a < 0.081 {
                a / 4.5
            } else {
                ((a + 0.099) / 1.099).powf(1.0 / 0.45)
            }
        }
    };
    v.signum() * f(v.abs())
}

/// Convert one frame into the working format under `governor`.
///
/// The output frame, `width x height x 16` bytes, is leased as
/// [`MemoryKind::CpuPixels`] before it is allocated; capture holds no other
/// buffer, converting each pixel from the planes straight into it. A texture
/// payload, an
/// HDR transfer (PQ or HLG), or a refused lease returns the typed error and
/// allocates nothing.
pub fn capture_still(
    frame: &VideoFrame,
    governor: &MemoryGovernor,
) -> Result<CapturedStill, VideoError> {
    let planes = match frame.payload() {
        FramePayload::Yuv(p) => p,
        FramePayload::Texture(_) => {
            return Err(VideoError::Capture(
                "an external GPU texture needs a readback into planes, which this build does not implement".into(),
            ))
        }
    };
    let colour = frame.colour();
    let mut diagnostics = Vec::new();
    let transfer = match colour.transfer {
        TransferCharacteristic::Pq | TransferCharacteristic::Hlg => {
            return Err(VideoError::Capture(format!(
                "{:?} is an HDR transfer; capture into the SDR working path does not implement it",
                colour.transfer
            )))
        }
        TransferCharacteristic::Unspecified => {
            assume(
                &mut diagnostics,
                "the stream does not specify its transfer; BT.709 is assumed",
            );
            TransferCharacteristic::Bt709
        }
        other => other,
    };
    if transfer == TransferCharacteristic::Bt709 {
        assume(
            &mut diagnostics,
            "the BT.709 transfer is inverted as the BT.709 OETF, giving scene light, not as BT.1886 display light",
        );
    }
    if colour.matrix == MatrixCoefficients::Unspecified {
        assume(
            &mut diagnostics,
            "the stream does not specify its matrix coefficients; BT.709 is assumed",
        );
    }
    if colour.primaries == ColourPrimaries::Unspecified {
        assume(
            &mut diagnostics,
            "the stream does not specify its primaries; BT.709 is assumed",
        );
    }
    if planes.format.subsampling != ChromaSubsampling::Yuv444 {
        assume(
            &mut diagnostics,
            "chroma is upsampled by repeating each chroma sample, not by interpolation",
        );
    }

    let (w, h) = (planes.width, planes.height);
    let bytes = (u64::from(w) * u64::from(h))
        .checked_mul(16)
        .ok_or(VideoError::Memory(MemoryError::ArithmeticOverflow {
            context: "captured still lease",
        }))?;
    let lease = governor.try_acquire(MemoryKind::CpuPixels, bytes)?;

    let bits = u32::from(planes.format.bits);
    let scale = f64::from(1u32 << (bits - 8));
    let max = f64::from((1u32 << bits) - 1);
    let half = f64::from(1u32 << (bits - 1));
    let (luma, chroma): (Normalise, Normalise) = match colour.range {
        ColourRange::Limited => (
            Box::new(move |v| (f64::from(v) - 16.0 * scale) / (219.0 * scale)),
            Box::new(move |v| (f64::from(v) - 128.0 * scale) / (224.0 * scale)),
        ),
        ColourRange::Full => (
            Box::new(move |v| f64::from(v) / max),
            Box::new(move |v| (f64::from(v) - half) / max),
        ),
    };
    let coefficients = luma_coefficients(colour.matrix);
    let primaries = to_rec709(colour.primaries);
    let (cw, _) = planes.format.subsampling.chroma_dimensions(w, h);
    let (sx, sy) = match planes.format.subsampling {
        ChromaSubsampling::Yuv420 => (2, 2),
        ChromaSubsampling::Yuv422 => (2, 1),
        ChromaSubsampling::Yuv444 => (1, 1),
    };

    let mut pixels = Vec::with_capacity(w as usize * h as usize);
    for y in 0..h {
        for x in 0..w {
            let yi = (y * w + x) as usize;
            let ci = ((y / sy) * cw + x / sx) as usize;
            let encoded = match coefficients {
                Some((kr, kb)) => {
                    let yv = luma(planes.y.get(yi));
                    let cb = chroma(planes.cb.get(ci));
                    let cr = chroma(planes.cr.get(ci));
                    let r = yv + 2.0 * (1.0 - kr) * cr;
                    let b = yv + 2.0 * (1.0 - kb) * cb;
                    let g = (yv - kr * r - kb * b) / (1.0 - kr - kb);
                    [r, g, b]
                }
                // H.273 identity: the planes hold G, B and R, each with the
                // luma range.
                None => [
                    luma(planes.cr.get(ci)),
                    luma(planes.y.get(yi)),
                    luma(planes.cb.get(ci)),
                ],
            };
            let lin = encoded.map(|v| to_linear(transfer, v));
            let out: [f64; 3] =
                std::array::from_fn(|i| (0..3).map(|k| primaries[i][k] * lin[k]).sum());
            pixels.push([out[0] as f32, out[1] as f32, out[2] as f32, 1.0]);
        }
    }
    debug_assert_eq!(pixels.capacity() as u64 * 16, bytes);
    let image = LinearImage::from_linear_rgba(w, h, pixels)
        .map_err(|e| VideoError::Capture(e.to_string()))?;
    Ok(CapturedStill {
        image,
        lease,
        timestamp: frame.timestamp(),
        duration: frame.duration(),
        colour,
        diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_primaries_matrices_match_published_values() {
        // BT.709 to itself is the identity.
        let id = to_rec709(ColourPrimaries::Bt709);
        for (i, row) in id.iter().enumerate() {
            for (j, &v) in row.iter().enumerate() {
                assert!((v - f64::from(u8::from(i == j))).abs() < 1e-12, "{id:?}");
            }
        }
        // Display P3 to BT.709, to four decimals, as `fotella-image`'s
        // decode tests state it.
        let p3 = to_rec709(ColourPrimaries::DisplayP3);
        let want = [
            [1.2249, -0.2247, 0.0],
            [-0.0420, 1.0419, 0.0],
            [-0.0197, -0.0786, 1.0979],
        ];
        // BT.2020 to BT.709 (ITU-R BT.2087, Annex 1).
        let bt2020 = to_rec709(ColourPrimaries::Bt2020);
        let want2020 = [
            [1.6605, -0.5876, -0.0728],
            [-0.1246, 1.1329, -0.0083],
            [-0.0182, -0.1006, 1.1187],
        ];
        for (m, w) in [(p3, want), (bt2020, want2020)] {
            for i in 0..3 {
                for j in 0..3 {
                    assert!((m[i][j] - w[i][j]).abs() < 1e-3, "{m:?}");
                }
            }
        }
    }
}
