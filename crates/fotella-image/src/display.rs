//! Managed SDR display: linear Rec.709 working pixels to the active monitor's
//! profile, and the platform adapters that find that profile.
//!
//! From the float RAW pipeline plan, section 3: `DisplayTransform` maps linear
//! Rec.709 to the active monitor profile, which ColorSync supplies on macOS,
//! Windows Color System on Windows and colord on Linux. When Fotella cannot
//! identify a monitor's profile, or cannot present to it correctly, it
//! transforms to sRGB and reports `Display: sRGB fallback`.
//!
//! The 2026-10-23 increment 8 spike
//! (`docs/build-reports/2026-10-23-increment8-managed-display.md`) read the
//! live window: iced 0.14, with its default `web-colors` feature, presents
//! through a `BGRA8Unorm` `CAMetalLayer` (wgpu's `WgpuObserverLayer`) whose
//! `colorspace` is nil, and samples images from an `Rgba8Unorm` atlas, so
//! the bytes Fotella hands iced are the bytes in the layer. Apple documents
//! a nil layer colour space as "the rendered content isn't color-matched".
//! Encoding pixels for the monitor profile before the hand-off would then be
//! the managed path, but documentation is not an observation of the
//! compositor. The display is managed only when the UI holds both the live
//! declaration and a recorded on-screen measurement of the compositor for
//! that surface, and passes the verdict in as [`SurfacePassThrough::Proven`].
//! No measurement is recorded yet, so every platform reports an sRGB
//! fallback naming the missing step.
//!
//! Only matrix-shaper monitor profiles can be managed. A lookup-table profile
//! would go through the engine's direct path, which clamps negative working
//! channels before its tables, and no independent reference checks it, so
//! such a profile is an sRGB fallback with that reason.
//!
//! Only the macOS adapter is implemented. Windows and Linux return
//! [`DisplayProfileError::Unsupported`] naming the platform, and the display
//! falls back to sRGB with that reason. Every fallback reason starts with the
//! platform's name.
//!
//! Memory: the transformed frame and the transform's row scratch are leased
//! from the [`MemoryGovernor`] before they are allocated, and the frame keeps
//! its lease until it is dropped. The engine's own transform state is reported
//! as an estimate ([`DisplayTransform::table_estimate`]), the category the plan
//! gives colour-engine tables.

use fotella_core::{MemoryEstimate, MemoryEstimateKind, MemoryError, MemoryGovernor, MemoryKind, MemoryLease};

use crate::colour::{BuiltinProfile, ColourError, MatrixShaper, Profile, ProfileInfo, RawCurve, Transform};
use crate::linear::LinearImage;

/// The platform this build presents on, as reports name it.
pub const PLATFORM: &str = if cfg!(target_os = "macos") {
    "macOS"
} else if cfg!(target_os = "windows") {
    "Windows"
} else if cfg!(target_os = "linux") {
    "Linux"
} else {
    "this platform"
};

/// A platform display identifier: a `CGDirectDisplayID` on macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayId(pub u32);

impl std::fmt::Display for DisplayId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "display {}", self.0)
    }
}

/// Why a display or its profile could not be found.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DisplayProfileError {
    /// This platform has no profile adapter yet.
    #[error("no display profile adapter ({api} is not implemented on {platform})")]
    Unsupported {
        /// The platform without an adapter.
        platform: &'static str,
        /// The colour API the adapter would use.
        api: &'static str,
    },
    /// No active display contains the point asked about.
    #[error("no active display at ({x}, {y})")]
    NoDisplayAt {
        /// Global x in points.
        x: f64,
        /// Global y in points.
        y: f64,
    },
    /// The system returned no profile for the display.
    #[error("the system returned no colour profile for {display}")]
    NoProfile {
        /// The display asked about.
        display: DisplayId,
    },
    /// The system returned a profile Fotella cannot use.
    #[error("the colour profile of {display} is unusable: {source}")]
    Unusable {
        /// The display asked about.
        display: DisplayId,
        /// Why the profile was refused.
        source: ColourError,
    },
}

/// Finds which display a point is on and reads that display's profile.
///
/// Implementations return the profile's ICC bytes; [`resolve_display`]
/// parses and validates them through the colour engine.
pub trait DisplayProfileSource: Send + Sync {
    /// The platform and colour API, for reports, e.g. `macOS ColorSync`.
    fn name(&self) -> &'static str;

    /// The platform, which starts every fallback reason, e.g. `macOS`.
    fn platform(&self) -> &'static str {
        PLATFORM
    }

    /// Why this source cannot supply profiles at all, when it cannot. A
    /// typed stub says so here, so its reason leads the fallback report
    /// ahead of any surface reason.
    fn adapter_missing(&self) -> Option<DisplayProfileError> {
        None
    }

    /// The display containing the global point `(x, y)` in points, origin at
    /// the main display's top left, y down.
    fn display_at(&self, x: f64, y: f64) -> Result<DisplayId, DisplayProfileError>;

    /// The display the system treats as main: where a new window opens.
    fn main_display(&self) -> Result<DisplayId, DisplayProfileError>;

    /// The ICC bytes of `display`'s current profile.
    fn profile_bytes(&self, display: DisplayId) -> Result<Vec<u8>, DisplayProfileError>;
}

/// The adapter for the platform this build targets.
pub fn platform_source() -> Box<dyn DisplayProfileSource> {
    source_for(std::env::consts::OS)
}

/// The adapter [`platform_source`] selects for `os`, a
/// `std::env::consts::OS` value. Exposed so the Windows and Linux stubs that
/// those builds select can be run on any build. macOS gets ColorSync only in
/// a macOS build; elsewhere it is a stub too.
pub fn source_for(os: &str) -> Box<dyn DisplayProfileSource> {
    match os {
        #[cfg(target_os = "macos")]
        "macos" => Box::new(macos::ColorSync),
        #[cfg(not(target_os = "macos"))]
        "macos" => Box::new(Unsupported {
            platform: "macOS",
            api: "ColorSync",
        }),
        "windows" => Box::new(Unsupported {
            platform: "Windows",
            api: "Windows Color System",
        }),
        "linux" => Box::new(Unsupported {
            platform: "Linux",
            api: "colord",
        }),
        _ => Box::new(Unsupported {
            platform: "this platform",
            api: "a platform colour API",
        }),
    }
}

/// The typed stub for a platform without an adapter. Every call says which
/// platform and API are missing; none guesses a profile.
#[derive(Clone, Copy, Debug)]
pub struct Unsupported {
    /// The platform without an adapter.
    pub platform: &'static str,
    /// The colour API the adapter would use.
    pub api: &'static str,
}

impl Unsupported {
    fn error(&self) -> DisplayProfileError {
        DisplayProfileError::Unsupported {
            platform: self.platform,
            api: self.api,
        }
    }
}

impl DisplayProfileSource for Unsupported {
    fn name(&self) -> &'static str {
        self.platform
    }
    fn platform(&self) -> &'static str {
        self.platform
    }
    fn adapter_missing(&self) -> Option<DisplayProfileError> {
        Some(self.error())
    }
    fn display_at(&self, _x: f64, _y: f64) -> Result<DisplayId, DisplayProfileError> {
        Err(self.error())
    }
    fn main_display(&self) -> Result<DisplayId, DisplayProfileError> {
        Err(self.error())
    }
    fn profile_bytes(&self, _display: DisplayId) -> Result<Vec<u8>, DisplayProfileError> {
        Err(self.error())
    }
}

/// Whether the presentation surface hands bytes to the display unmatched.
///
/// The display transform encodes for the monitor only when the surface passes
/// its bytes through as device RGB. Where the compositor colour-matches the
/// surface from a declared or assumed space, a pre-transformed frame would be
/// matched a second time, so the display falls back to sRGB instead. The UI
/// reads the declaration from the live window, checks it against the recorded
/// compositor measurements, and passes the verdict here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfacePassThrough {
    /// The live surface declares no colour match and a recorded on-screen
    /// measurement shows the compositor leaves such a surface unmatched: both,
    /// in words.
    Proven(String),
    /// Not proven, or proven not to pass through: why.
    Unproven(String),
}

/// Where the display transform encodes to, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayTarget {
    /// The monitor's own profile.
    Managed {
        /// The display the window is on.
        display: DisplayId,
        /// The display's profile.
        profile: ProfileInfo,
    },
    /// sRGB, because the managed path is not available.
    SrgbFallback {
        /// Why, in words for the report.
        reason: String,
    },
}

/// What the display path reports in the settings panel's backend rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayReport {
    /// `Display: managed (...)` or `Display: sRGB fallback (...)`.
    pub display: String,
    /// `Display transform: CPU`, with the fallback reason when one applies.
    pub transform: String,
}

/// Linear Rec.709 to one display target, on the CPU through the colour engine.
pub struct DisplayTransform {
    target: DisplayTarget,
    profile: Profile,
    stage: Stage,
}

/// How the transform reaches the target's encoding.
enum Stage {
    /// A matrix-shaper target: the Rec.709-to-monitor matrix, evaluated here
    /// without clamping, a clip to the target's range, then the engine for
    /// the target's inverse transfer curves only (from a profile with the
    /// target's colorants and linear curves, so the engine's matrix is the
    /// identity).
    ///
    /// The engine is not given the working pixels directly because its
    /// linear input curve clamps negative channels before its matrix. A
    /// working value outside Rec.709 (Display P3 red is 1.2249, -0.0421,
    /// -0.0196) then lands off its true position on a wide monitor: 57 code
    /// values off in green on Display P3 in the fixture arm of
    /// `display_patch_set_matches_fixture_profiles`.
    MatrixShaper {
        /// Row-major linear Rec.709 to the target's linear RGB.
        matrix: [[f32; 3]; 3],
        /// The target's inverse transfer, through the engine.
        curves: Transform,
    },
}

/// Why a lookup-table monitor profile is not managed.
pub const LUT_PROFILE_REFUSED: &str = "the profile is not an RGB matrix-shaper (it has lookup tables, or \
     lacks colorants or curves); the engine's direct path for it clamps negative working channels before \
     its tables, the defect the matrix-shaper stage corrects, and no independent reference checks it";

impl Stage {
    /// Only a matrix-shaper target builds a stage. The engine's direct
    /// transform from the working space, which a lookup-table profile would
    /// need, clamps negative channels at its linear input curve, so it is
    /// refused rather than reported as managed.
    fn new(profile: &Profile) -> Result<Self, ColourError> {
        let Some(tags) = profile.matrix_shaper() else {
            return Err(ColourError::Unsupported {
                reason: LUT_PROFILE_REFUSED.into(),
            });
        };
        let working = Profile::builtin(BuiltinProfile::LinearRec709)
            .matrix_shaper()
            .expect("the working profile is a matrix-shaper");
        let columns = |m: [[f64; 3]; 3]| {
            [
                [m[0][0], m[1][0], m[2][0]],
                [m[0][1], m[1][1], m[2][1]],
                [m[0][2], m[1][2], m[2][2]],
            ]
        };
        let to_xyz = columns(working.colorants);
        let from_xyz = invert3(columns(tags.colorants)).ok_or_else(|| ColourError::Unsupported {
            reason: "the profile's colorant matrix is singular".into(),
        })?;
        let m = mul3(from_xyz, to_xyz);
        let linear_target = Profile::from_matrix_shaper(
            "Fotella linear display stage",
            &MatrixShaper {
                colorants: tags.colorants,
                curves: std::array::from_fn(|_| RawCurve::Parametric(vec![1.0])),
            },
        )?;
        Ok(Stage::MatrixShaper {
            matrix: m.map(|row| row.map(|v| v as f32)),
            curves: Transform::new(&linear_target, profile)?,
        })
    }

    fn name(&self) -> &'static str {
        match self {
            Stage::MatrixShaper { .. } => "matrix-shaper",
        }
    }

    /// Encode `src` (linear Rec.709 RGB triples) into `dst`, in place of the
    /// target's encoding. `src` may be overwritten.
    fn run(&self, src: &mut [f32], dst: &mut [f32]) -> Result<(), ColourError> {
        match self {
            Stage::MatrixShaper { matrix, curves } => {
                for p in src.as_chunks_mut::<3>().0 {
                    let [r, g, b] = *p;
                    *p = matrix.map(|row| (row[0] * r + row[1] * g + row[2] * b).clamp(0.0, 1.0));
                }
                curves.convert_flat(src, dst)
            }
        }
    }
}

fn invert3(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let c = |r1: usize, c1: usize, r2: usize, c2: usize| m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1];
    Some([
        [c(1, 1, 2, 2) / det, -c(0, 1, 2, 2) / det, c(0, 1, 1, 2) / det],
        [-c(1, 0, 2, 2) / det, c(0, 0, 2, 2) / det, -c(0, 0, 1, 2) / det],
        [c(1, 0, 2, 1) / det, -c(0, 0, 2, 1) / det, c(0, 0, 1, 1) / det],
    ])
}

fn mul3(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

impl std::fmt::Debug for DisplayTransform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplayTransform")
            .field("target", &self.target)
            .finish()
    }
}

/// Rows the transform converts per scratch pass. The row scratch lease is
/// `ROWS_PER_PASS * width * 24` bytes: an f32 RGB source and destination.
pub const ROWS_PER_PASS: u32 = 16;

/// Bytes per pixel of the transform's row scratch: source and destination
/// RGB as `f32`.
const SCRATCH_BYTES_PER_PIXEL: u64 = 2 * 3 * 4;

const OVERFLOW: MemoryError = MemoryError::ArithmeticOverflow {
    context: "display frame size",
};

impl DisplayTransform {
    /// Encode for `profile`, the profile of `display`.
    pub fn managed(display: DisplayId, profile: Profile) -> Result<Self, ColourError> {
        let stage = Stage::new(&profile)?;
        Ok(Self {
            target: DisplayTarget::Managed {
                display,
                profile: profile.info().clone(),
            },
            profile,
            stage,
        })
    }

    /// Encode for sRGB, recording why.
    pub fn srgb_fallback(reason: impl Into<String>) -> Self {
        let profile = Profile::builtin(BuiltinProfile::Srgb).clone();
        let stage = Stage::new(&profile).expect("the built-in sRGB profile always builds a transform");
        Self {
            target: DisplayTarget::SrgbFallback {
                reason: reason.into(),
            },
            profile,
            stage,
        }
    }

    /// Where this transform encodes to.
    pub fn target(&self) -> &DisplayTarget {
        &self.target
    }

    /// The profile the output is encoded for.
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// The backend report rows.
    pub fn report(&self) -> DisplayReport {
        match &self.target {
            DisplayTarget::Managed { display, profile } => DisplayReport {
                display: format!(
                    "Display: managed ({}, {display})",
                    profile.description.as_deref().unwrap_or("unnamed profile")
                ),
                transform: format!("Display transform: CPU, {}", self.stage.name()),
            },
            DisplayTarget::SrgbFallback { reason } => DisplayReport {
                display: format!("Display: sRGB fallback ({reason})"),
                transform: format!("Display transform: CPU to sRGB (fallback: {reason})"),
            },
        }
    }

    /// The stage as tables for a lookup-table backend: the Rec.709-to-target
    /// matrix the stage applies before its clip, and each channel's inverse
    /// transfer sampled through the engine at each of `inputs`, target-linear
    /// values in 0 to 1 that the caller spaces as its table needs. A lookup
    /// table built from these samples the matrix-shaper stage (matrix, clip,
    /// inverse curves), never the engine's direct path from the working
    /// space, which clamps negative channels before its matrix.
    pub fn stage_tables(&self, inputs: &[f32]) -> Result<StageTables, ColourError> {
        let Stage::MatrixShaper { matrix, curves } = &self.stage;
        if inputs.len() < 2 || inputs.iter().any(|x| !(0.0..=1.0).contains(x)) {
            return Err(ColourError::Transform {
                reason: "a stage table needs at least two inputs, each in 0 to 1".into(),
            });
        }
        let src: Vec<f32> = inputs.iter().flat_map(|&x| [x, x, x]).collect();
        let mut dst = vec![0.0f32; src.len()];
        curves.convert_flat(&src, &mut dst)?;
        let channel = |c: usize| dst.iter().skip(c).step_by(3).copied().collect::<Vec<f32>>();
        Ok(StageTables {
            matrix: *matrix,
            curves: [channel(0), channel(1), channel(2)],
        })
    }

    /// The labelled estimate for the engine's transform state, which the
    /// governor does not lease. A matrix-shaper transform holds three curve
    /// tables and a matrix; 64 KiB covers the engine's sampled curves.
    pub fn table_estimate(&self) -> MemoryEstimate {
        MemoryEstimate {
            kind: MemoryEstimateKind::ColourTransformTables,
            bytes: 64 * 1024,
        }
    }

    /// The bytes [`Self::encode`] leases for an image of this size: the
    /// RGBA8 frame, held until the frame is dropped, plus the row scratch,
    /// returned when encoding ends.
    pub fn lease_bytes(width: u32, height: u32) -> Result<(u64, u64), MemoryError> {
        let pixels = u64::from(width)
            .checked_mul(u64::from(height))
            .ok_or(OVERFLOW)?;
        let frame = pixels.checked_mul(4).ok_or(OVERFLOW)?;
        let scratch = u64::from(width)
            .checked_mul(u64::from(ROWS_PER_PASS.min(height.max(1))))
            .and_then(|p| p.checked_mul(SCRATCH_BYTES_PER_PIXEL))
            .ok_or(OVERFLOW)?;
        Ok((frame, scratch))
    }

    /// Encode linear Rec.709 pixels for the target, as RGBA8.
    ///
    /// Colour channels are converted through the engine, clipped to the
    /// target's encoding range and rounded to 8 bits. Alpha is clipped and
    /// rounded unchanged. Both buffers are leased before allocation.
    pub fn encode(
        &self,
        governor: &MemoryGovernor,
        image: &LinearImage,
    ) -> Result<DisplayFrame, DisplayError> {
        let (width, height) = (image.width(), image.height());
        let (frame_bytes, scratch_bytes) = Self::lease_bytes(width, height)?;
        let lease = governor.try_acquire(MemoryKind::CpuPixels, frame_bytes)?;
        let scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
        let row = width as usize;
        let rows = (ROWS_PER_PASS as usize).min(height.max(1) as usize);
        let mut src = vec![0.0f32; row * rows * 3];
        let mut dst = vec![0.0f32; row * rows * 3];
        debug_assert_eq!(
            ((src.capacity() + dst.capacity()) * 4) as u64,
            scratch_bytes,
            "the row scratch lease matches what is allocated"
        );
        let mut rgba = Vec::with_capacity(frame_bytes as usize);
        let quantise = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        for band in image.pixels().chunks(row * rows) {
            let n = band.len();
            for (s, p) in src[..n * 3].as_chunks_mut::<3>().0.iter_mut().zip(band) {
                *s = [p[0], p[1], p[2]];
            }
            self.stage
                .run(&mut src[..n * 3], &mut dst[..n * 3])
                .map_err(DisplayError::Colour)?;
            for (d, p) in dst[..n * 3].as_chunks::<3>().0.iter().zip(band) {
                rgba.extend_from_slice(&[quantise(d[0]), quantise(d[1]), quantise(d[2]), quantise(p[3])]);
            }
        }
        drop((src, dst));
        scratch_lease.release();
        debug_assert_eq!(rgba.capacity() as u64, frame_bytes);
        Ok(DisplayFrame {
            width,
            height,
            rgba,
            _lease: lease,
        })
    }

    /// Encode sRGB-encoded RGBA8, the version 1 renderer's output, for the
    /// target: decode the sRGB transfer to linear Rec.709, then
    /// [`Self::encode`]. The linear copy is leased for the call.
    pub fn encode_srgb8(
        &self,
        governor: &MemoryGovernor,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<DisplayFrame, DisplayError> {
        let linear_bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|p| p.checked_mul(16))
            .ok_or(OVERFLOW)?;
        let linear_lease = governor.try_acquire(MemoryKind::CpuScratch, linear_bytes)?;
        let linear = LinearImage::from_srgb8(width, height, rgba)
            .map_err(|e| DisplayError::Colour(ColourError::Transform { reason: e.to_string() }))?;
        let frame = self.encode(governor, &linear);
        drop(linear);
        linear_lease.release();
        frame
    }
}

/// The display stage as tables: see [`DisplayTransform::stage_tables`].
#[derive(Debug, Clone, PartialEq)]
pub struct StageTables {
    /// Row-major linear Rec.709 to the target's linear RGB.
    pub matrix: [[f32; 3]; 3],
    /// Each channel's encoded value at the requested target-linear inputs.
    pub curves: [Vec<f32>; 3],
}

/// Why encoding a display frame failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DisplayError {
    /// The governor refused a lease.
    #[error("display frame: {0}")]
    Memory(#[from] MemoryError),
    /// The colour engine failed.
    #[error("display frame: {0}")]
    Colour(ColourError),
}

/// An RGBA8 frame encoded for a display target. It holds the lease for its
/// own pixels until it is dropped, including after it is handed to the UI as
/// shared bytes.
#[derive(Debug)]
pub struct DisplayFrame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    rgba: Vec<u8>,
    _lease: MemoryLease,
}

impl DisplayFrame {
    /// The encoded RGBA8 bytes.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The bytes the frame's lease holds.
    pub fn leased_bytes(&self) -> u64 {
        self._lease.bytes()
    }
}

impl AsRef<[u8]> for DisplayFrame {
    fn as_ref(&self) -> &[u8] {
        &self.rgba
    }
}

/// Find the display containing `(x, y)` (or the main display when `None`),
/// read its profile and build the transform, when `surface` is proven to pass
/// bytes through. Never fails: any reason the managed path is unavailable
/// becomes an sRGB fallback carrying that reason, after the platform's name.
///
/// The reasons are checked in this order, and the first that applies is
/// reported: the platform has no adapter (with the surface reason as well,
/// when there is one, so a stub names everything it lacks); the surface is
/// not proven to pass bytes through; the display or its profile cannot be
/// found; the profile is not a matrix-shaper or does not build a transform.
pub fn resolve_display(
    source: &dyn DisplayProfileSource,
    at: Option<(f64, f64)>,
    surface: &SurfacePassThrough,
) -> DisplayTransform {
    let display = || match at {
        Some((x, y)) => source.display_at(x, y),
        None => source.main_display(),
    };
    resolve(source, display, surface)
}

/// Read `display`'s profile and build the transform, as [`resolve_display`]
/// does for a point.
fn resolve_on(
    source: &dyn DisplayProfileSource,
    display: DisplayId,
    surface: &SurfacePassThrough,
) -> DisplayTransform {
    resolve(source, || Ok(display), surface)
}

fn resolve(
    source: &dyn DisplayProfileSource,
    display: impl FnOnce() -> Result<DisplayId, DisplayProfileError>,
    surface: &SurfacePassThrough,
) -> DisplayTransform {
    let platform = source.platform();
    let unproven = match surface {
        SurfacePassThrough::Unproven(why) => Some(why.as_str()),
        SurfacePassThrough::Proven(_) => None,
    };
    if let Some(missing) = source.adapter_missing() {
        return DisplayTransform::srgb_fallback(match unproven {
            Some(why) => format!("{platform}: {missing}; {why}"),
            None => format!("{platform}: {missing}"),
        });
    }
    if let Some(why) = unproven {
        return DisplayTransform::srgb_fallback(format!("{platform}: {why}"));
    }
    display()
        .and_then(|display| {
            let bytes = source.profile_bytes(display)?;
            let profile = Profile::parse(&bytes)
                .map_err(|source| DisplayProfileError::Unusable { display, source })?;
            DisplayTransform::managed(display, profile)
                .map_err(|source| DisplayProfileError::Unusable { display, source })
        })
        .unwrap_or_else(|e| DisplayTransform::srgb_fallback(format!("{platform}: {e}")))
}

/// Tracks the display a window is on and re-resolves the profile when the
/// window moves to another display or the surface verdict changes.
#[derive(Debug)]
pub struct DisplayTracker {
    current: Option<DisplayId>,
    centre: Option<(f64, f64)>,
    surface: SurfacePassThrough,
    transform: std::sync::Arc<DisplayTransform>,
    resolutions: u32,
}

impl DisplayTracker {
    /// Resolve for the main display, where a new window opens.
    pub fn new(source: &dyn DisplayProfileSource, surface: SurfacePassThrough) -> Self {
        let transform = resolve_display(source, None, &surface);
        Self {
            current: source.main_display().ok(),
            centre: None,
            surface,
            transform: std::sync::Arc::new(transform),
            resolutions: 1,
        }
    }

    /// A new verdict on the surface, from the live window. Returns true when
    /// it differs from the last one and the transform was rebuilt.
    pub fn set_surface(&mut self, source: &dyn DisplayProfileSource, surface: SurfacePassThrough) -> bool {
        if surface == self.surface {
            return false;
        }
        self.surface = surface;
        self.transform = std::sync::Arc::new(match self.current {
            Some(display) => resolve_on(source, display, &self.surface),
            None => resolve_display(source, self.centre, &self.surface),
        });
        self.resolutions += 1;
        true
    }

    /// The window is on `display`, as its own screen reports it. Returns
    /// true when that differs from the display tracked and the transform was
    /// rebuilt from its profile. A window can open on a display other than
    /// the main one without a move event, so the UI passes the display its
    /// surface declaration names.
    pub fn set_display(&mut self, source: &dyn DisplayProfileSource, display: DisplayId) -> bool {
        if self.current == Some(display) {
            return false;
        }
        self.current = Some(display);
        self.transform = std::sync::Arc::new(resolve_on(source, display, &self.surface));
        self.resolutions += 1;
        true
    }

    /// The window's centre moved to `(x, y)` in global points. Returns true
    /// when the window is now on another display and the transform was
    /// rebuilt from that display's profile.
    pub fn window_moved(&mut self, source: &dyn DisplayProfileSource, x: f64, y: f64) -> bool {
        self.centre = Some((x, y));
        let display = source.display_at(x, y).ok();
        if display.is_none() || display == self.current {
            return false;
        }
        self.current = display;
        self.transform = std::sync::Arc::new(resolve_display(source, Some((x, y)), &self.surface));
        self.resolutions += 1;
        true
    }

    /// The current transform, shared with render threads.
    pub fn transform(&self) -> &std::sync::Arc<DisplayTransform> {
        &self.transform
    }

    /// The display the window is on, when known.
    pub fn display(&self) -> Option<DisplayId> {
        self.current
    }

    /// The current surface verdict.
    pub fn surface(&self) -> &SurfacePassThrough {
        &self.surface
    }

    /// How many times the profile has been resolved, the first included.
    pub fn resolutions(&self) -> u32 {
        self.resolutions
    }
}

#[cfg(target_os = "macos")]
mod macos {
    //! ColorSync profile discovery through CoreGraphics display IDs.

    use super::{DisplayId, DisplayProfileError, DisplayProfileSource};
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGGetDisplaysWithPoint(
            point: CGPoint,
            max_displays: u32,
            displays: *mut u32,
            matching: *mut u32,
        ) -> i32;
    }

    #[link(name = "ColorSync", kind = "framework")]
    extern "C" {
        fn ColorSyncProfileCreateWithDisplayID(display: u32) -> *const c_void;
        fn ColorSyncProfileCopyData(profile: *const c_void, error: *mut *const c_void) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDataGetLength(data: *const c_void) -> isize;
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(object: *const c_void);
    }

    /// The macOS adapter: ColorSync's profile for a CoreGraphics display.
    pub struct ColorSync;

    impl DisplayProfileSource for ColorSync {
        fn name(&self) -> &'static str {
            "macOS ColorSync"
        }

        fn platform(&self) -> &'static str {
            "macOS"
        }

        fn display_at(&self, x: f64, y: f64) -> Result<DisplayId, DisplayProfileError> {
            let mut display = 0u32;
            let mut count = 0u32;
            // SAFETY: one output slot and one count, both live for the call;
            // CoreGraphics writes at most `max_displays` IDs.
            let err = unsafe { CGGetDisplaysWithPoint(CGPoint { x, y }, 1, &mut display, &mut count) };
            if err != 0 || count == 0 {
                return Err(DisplayProfileError::NoDisplayAt { x, y });
            }
            Ok(DisplayId(display))
        }

        fn main_display(&self) -> Result<DisplayId, DisplayProfileError> {
            // SAFETY: no arguments; returns an ID, 0 only without a display.
            let display = unsafe { CGMainDisplayID() };
            if display == 0 {
                return Err(DisplayProfileError::NoDisplayAt { x: 0.0, y: 0.0 });
            }
            Ok(DisplayId(display))
        }

        fn profile_bytes(&self, display: DisplayId) -> Result<Vec<u8>, DisplayProfileError> {
            // SAFETY: Create returns an owned reference or null; it is
            // released below on every path.
            let profile = unsafe { ColorSyncProfileCreateWithDisplayID(display.0) };
            if profile.is_null() {
                return Err(DisplayProfileError::NoProfile { display });
            }
            // SAFETY: `profile` is a live ColorSyncProfileRef; a null error
            // pointer is allowed. Copy returns an owned CFData or null.
            let data = unsafe { ColorSyncProfileCopyData(profile, std::ptr::null_mut()) };
            // SAFETY: owned by this function since Create.
            unsafe { CFRelease(profile) };
            if data.is_null() {
                return Err(DisplayProfileError::NoProfile { display });
            }
            // SAFETY: `data` is a live CFData; the pointer is valid for its
            // length until the CFData is released, after the copy.
            let bytes = unsafe {
                let len = CFDataGetLength(data).max(0) as usize;
                let ptr = CFDataGetBytePtr(data);
                let bytes = if ptr.is_null() {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(ptr, len).to_vec()
                };
                CFRelease(data);
                bytes
            };
            if bytes.is_empty() {
                return Err(DisplayProfileError::NoProfile { display });
            }
            Ok(bytes)
        }
    }
}
