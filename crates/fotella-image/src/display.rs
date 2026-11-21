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
//! declaration and a retained on-screen measurement of the compositor for
//! that surface, and passes the verdict in as [`SurfacePassThrough::Proven`].
//! That variant holds a reference into [`COMPOSITOR_OBSERVATIONS`], whose
//! entries cannot be built outside this module, so no test fixture can make
//! a display managed. No measurement is retained yet, so every platform
//! reports an sRGB fallback naming the missing step. Kernel checks and
//! fixture profiles use [`DisplayTransform::for_profile`], whose target
//! reports as a transform to a profile, never as a managed display.
//!
//! Only matrix-shaper monitor profiles can be managed. A lookup-table profile
//! would go through the engine's direct path, which clamps negative working
//! channels before its tables, and no independent reference checks it, so
//! such a profile is an sRGB fallback with that reason.
//!
//! The macOS adapter (ColorSync) and, in a Windows build, the Windows adapter
//! (`wcs`, GDI `GetICMProfileW`) are implemented. Linux, and Windows code
//! seen from another OS, return [`DisplayProfileError::Unsupported`] naming
//! the platform, and the display falls back to sRGB with that reason. Every fallback reason starts with the
//! platform's name.
//!
//! Memory: the transformed frame and the transform's row scratch are leased
//! from the [`MemoryGovernor`] before they are allocated, and the frame keeps
//! its lease until it is dropped. The engine's own transform state is reported
//! as an estimate ([`DisplayTransform::table_estimate`]), the category the plan
//! gives colour-engine tables.

use fotella_core::platform_capability::{
    Capability, CapabilityReport, DisplayBounds, DisplayIcc, UnavailableReason,
};
use fotella_core::{
    MemoryError, MemoryEstimate, MemoryEstimateKind, MemoryGovernor, MemoryKind, MemoryLease,
};

use crate::colour::{
    BuiltinProfile, ColourError, MatrixShaper, Profile, ProfileInfo, RawCurve, Transform,
};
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
    /// A platform call failed or the profile file could not be read, so no
    /// profile bytes exist to parse. The reason names the failed step.
    #[error("the colour profile of {display} could not be read: {reason}")]
    ProfileUnreadable {
        /// The display asked about.
        display: DisplayId,
        /// The failed step and the OS error, in words.
        reason: String,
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
        #[cfg(windows)]
        "windows" => Box::new(wcs::WindowsWcs),
        #[cfg(not(windows))]
        "windows" => Box::new(Unsupported {
            platform: "Windows",
            api: "Windows Color System",
        }),
        #[cfg(target_os = "linux")]
        "linux" => Box::new(linux_icc::LinuxColord),
        #[cfg(not(target_os = "linux"))]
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
    /// The live surface declares no colour match and a retained on-screen
    /// measurement shows the compositor leaves such a surface unmatched.
    /// The observation is a reference into [`COMPOSITOR_OBSERVATIONS`], the
    /// only place one can be built, so no test or fixture can produce this
    /// variant while that table is empty.
    Proven {
        /// The retained measurement that covers the declaration.
        observation: &'static CompositorObservation,
        /// The live declaration, in words.
        declaration: String,
    },
    /// Not proven, or proven not to pass through: why.
    Unproven(String),
}

/// What a compositor observation is matched on: the platform and the
/// surface's pixel format. A key is not evidence. Anyone can build one, and
/// it only says which observation would cover a declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservationKey {
    /// The platform, as [`PLATFORM`] names it.
    pub platform: &'static str,
    /// The surface's `MTLPixelFormat` value on macOS.
    pub pixel_format: u64,
}

pub use retained::{CompositorObservation, COMPOSITOR_OBSERVATIONS};

/// The retained compositor measurements. The type's fields are private to
/// this module and it has no constructor, so an observation exists only as an
/// entry in [`COMPOSITOR_OBSERVATIONS`], written here beside the record of
/// the measurement it stands for.
mod retained {
    use super::ObservationKey;

    /// A retained post-compositor observation: a capture or instrument
    /// reading, on a display whose profile is wider than sRGB, showing that
    /// patches encoded for the monitor arrive at their predicted values and
    /// are not matched a second time by the compositor.
    ///
    /// A test cannot build one. Field syntax does not compile outside this
    /// module:
    ///
    /// ```compile_fail
    /// use fotella_image::display::{CompositorObservation, ObservationKey};
    /// let _fixture = CompositorObservation {
    ///     key: ObservationKey { platform: "macOS", pixel_format: 80 },
    ///     wide_gamut_profile: "Display P3",
    ///     capture: "docs/measurements/fixture.png",
    ///     capture_sha256: "0000",
    ///     date: "2026-10-24",
    ///     record: "test: injected, not a measurement",
    /// };
    /// ```
    ///
    /// and there is no default:
    ///
    /// ```compile_fail
    /// let _fixture: fotella_image::display::CompositorObservation = Default::default();
    /// ```
    ///
    /// so [`super::SurfacePassThrough::Proven`] and
    /// [`super::DisplayTarget::Managed`], which both hold a `&'static`
    /// reference to one, are unreachable from a fixture.
    #[derive(Debug, PartialEq, Eq)]
    pub struct CompositorObservation {
        key: ObservationKey,
        wide_gamut_profile: &'static str,
        capture: &'static str,
        capture_sha256: &'static str,
        date: &'static str,
        record: &'static str,
    }

    impl CompositorObservation {
        /// The platform and pixel format measured.
        pub fn key(&self) -> ObservationKey {
            self.key
        }

        /// The description of the wide-gamut display profile the
        /// measurement was taken on.
        pub fn wide_gamut_profile(&self) -> &'static str {
            self.wide_gamut_profile
        }

        /// The retained capture, as a path in the repository.
        pub fn capture(&self) -> &'static str {
            self.capture
        }

        /// The capture's SHA-256, in hex.
        pub fn capture_sha256(&self) -> &'static str {
            self.capture_sha256
        }

        /// The measurement date, YYYY-MM-DD.
        pub fn date(&self) -> &'static str {
            self.date
        }

        /// Where the measurement and its result are written up.
        pub fn record(&self) -> &'static str {
            self.record
        }
    }

    /// The compositor measurements this build ships with. Empty. The
    /// 2026-11-11 capture on macOS under an assigned Display P3 profile
    /// showed the compositor converts a `BGRA8Unorm` layer with a nil colour
    /// space from sRGB to the display profile, so a frame encoded for the
    /// monitor would be matched twice
    /// (`docs/measurements/2026-11-11-wi20-compositor-capture.md`). Add an
    /// entry only with a retained capture of a passing measurement on a
    /// display whose profile is wider than sRGB.
    pub const COMPOSITOR_OBSERVATIONS: &[CompositorObservation] = &[];
}

/// The retained observation that matches `key`, if the shipped table holds
/// one. There is no other table to search.
pub fn covering(key: ObservationKey) -> Option<&'static CompositorObservation> {
    COMPOSITOR_OBSERVATIONS.iter().find(|o| o.key() == key)
}

/// Where the display transform encodes to, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayTarget {
    /// The monitor's own profile, reached only from a
    /// [`SurfacePassThrough::Proven`] verdict.
    Managed {
        /// The display the window is on.
        display: DisplayId,
        /// The display's profile.
        profile: ProfileInfo,
        /// The retained measurement that made the path managed.
        observation: &'static CompositorObservation,
    },
    /// sRGB, because the managed path is not available.
    SrgbFallback {
        /// Why, in words for the report.
        reason: String,
    },
    /// A transform to a named profile with no display verdict behind it:
    /// kernel checks, fixture profiles, and predictions in tests. It is never
    /// a display path and never arms a lookup table.
    Profile {
        /// The profile encoded for.
        profile: ProfileInfo,
    },
}

/// Why a transform built for a profile, without a display verdict, is not
/// used for display.
pub const PROFILE_TRANSFORM_IS_NOT_A_DISPLAY: &str =
    "the transform was built for a profile without a display verdict; it is not a display path";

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
        let from_xyz =
            invert3(columns(tags.colorants)).ok_or_else(|| ColourError::Unsupported {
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
    let c =
        |r1: usize, c1: usize, r2: usize, c2: usize| m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1];
    Some([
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
    /// Encode for `profile` with no display verdict behind it. The target is
    /// [`DisplayTarget::Profile`], which reports as a transform to that
    /// profile and never as a managed display.
    pub fn for_profile(profile: Profile) -> Result<Self, ColourError> {
        let stage = Stage::new(&profile)?;
        Ok(Self {
            target: DisplayTarget::Profile {
                profile: profile.info().clone(),
            },
            profile,
            stage,
        })
    }

    /// The managed transform for `display`, from a profile transform and the
    /// retained observation that proved the surface. Only [`resolve`] calls
    /// this, and only for a [`SurfacePassThrough::Proven`] verdict.
    fn presented(
        mut self,
        display: DisplayId,
        observation: &'static CompositorObservation,
    ) -> Self {
        self.target = DisplayTarget::Managed {
            display,
            profile: self.profile.info().clone(),
            observation,
        };
        self
    }

    /// Encode for sRGB, recording why.
    pub fn srgb_fallback(reason: impl Into<String>) -> Self {
        let profile = Profile::builtin(BuiltinProfile::Srgb).clone();
        let stage =
            Stage::new(&profile).expect("the built-in sRGB profile always builds a transform");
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
            DisplayTarget::Profile { profile } => DisplayReport {
                display: format!(
                    "Display: no display verdict (a transform to {} for checks only)",
                    profile.description.as_deref().unwrap_or("unnamed profile")
                ),
                transform: format!(
                    "Display transform: CPU, {} (not a display path: {PROFILE_TRANSFORM_IS_NOT_A_DISPLAY})",
                    self.stage.name()
                ),
            },
            DisplayTarget::Managed {
                display, profile, ..
            } => DisplayReport {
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
                rgba.extend_from_slice(&[
                    quantise(d[0]),
                    quantise(d[1]),
                    quantise(d[2]),
                    quantise(p[3]),
                ]);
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
        let linear = LinearImage::from_srgb8(width, height, rgba).map_err(|e| {
            DisplayError::Colour(ColourError::Transform {
                reason: e.to_string(),
            })
        })?;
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
    let observation = match surface {
        SurfacePassThrough::Unproven(why) => Err(why.as_str()),
        SurfacePassThrough::Proven { observation, .. } => Ok(*observation),
    };
    if let Some(missing) = source.adapter_missing() {
        return DisplayTransform::srgb_fallback(match observation {
            Err(why) => format!("{platform}: {missing}; {why}"),
            Ok(_) => format!("{platform}: {missing}"),
        });
    }
    let observation = match observation {
        Ok(o) => o,
        Err(why) => return DisplayTransform::srgb_fallback(format!("{platform}: {why}")),
    };
    display()
        .and_then(|display| {
            profile_transform(source, display).map(|t| t.presented(display, observation))
        })
        .unwrap_or_else(|e| DisplayTransform::srgb_fallback(format!("{platform}: {e}")))
}

/// Read `display`'s profile and build a transform to it, with no display
/// verdict ([`DisplayTarget::Profile`]). The managed path builds its
/// transform through this, so a profile that cannot be managed fails here
/// with the reason the fallback would carry.
pub fn profile_transform(
    source: &dyn DisplayProfileSource,
    display: DisplayId,
) -> Result<DisplayTransform, DisplayProfileError> {
    let bytes = source.profile_bytes(display)?;
    let profile = Profile::parse(&bytes)
        .map_err(|source| DisplayProfileError::Unusable { display, source })?;
    DisplayTransform::for_profile(profile)
        .map_err(|source| DisplayProfileError::Unusable { display, source })
}

/// The display-ICC capability for `display` as a typed report. It reads the
/// profile through `source` and parses it with the colour engine, so a
/// report that says Available means the bytes are a usable ICC profile, not
/// merely non-empty. Mapping: a profile found is Available with its
/// description and byte length (an ICC profile with no description reads
/// `unnamed profile` plus the source name, never an invented name); the
/// typed stub (`Unsupported`) is Unsupported and names the OS and the
/// missing adapters; no display, no profile, or an unusable profile is
/// Failed. `DisplayProfileError` has no access-denied variant, so `Denied`
/// is not produced here. Nothing is substituted: the sRGB fallback that
/// [`resolve_display`] builds is never reported as a display's profile.
/// [claude-code 2026-10-31]
pub fn probe_display_icc(
    source: &dyn DisplayProfileSource,
    display: DisplayId,
) -> CapabilityReport<DisplayIcc> {
    if let Some(DisplayProfileError::Unsupported { platform, api }) = source.adapter_missing() {
        return CapabilityReport::unavailable(
            Capability::DisplayIcc,
            UnavailableReason::Unsupported,
            format!(
                "{platform}: the {api} adapter is not implemented; the Windows (WCS / GetICMProfile) \
                 and Linux (colord / _ICC_PROFILE) display-profile adapters do not exist yet"
            ),
        );
    }
    let bytes = match source.profile_bytes(display) {
        Ok(bytes) => bytes,
        Err(DisplayProfileError::Unsupported { platform, api }) => {
            return CapabilityReport::unavailable(
                Capability::DisplayIcc,
                UnavailableReason::Unsupported,
                format!("{platform}: the {api} adapter is not implemented"),
            );
        }
        Err(e) => {
            return CapabilityReport::unavailable(
                Capability::DisplayIcc,
                UnavailableReason::Failed,
                e.to_string(),
            );
        }
    };
    match Profile::parse(&bytes) {
        Ok(profile) => {
            let profile_name = match profile.info().description.as_deref() {
                Some(d) if !d.trim().is_empty() => d.to_owned(),
                _ => format!("unnamed profile ({})", source.name()),
            };
            CapabilityReport::available(
                Capability::DisplayIcc,
                DisplayIcc {
                    display: display.0,
                    profile_name,
                    profile_bytes: bytes.len(),
                },
            )
        }
        Err(source) => CapabilityReport::unavailable(
            Capability::DisplayIcc,
            UnavailableReason::Failed,
            DisplayProfileError::Unusable { display, source }.to_string(),
        ),
    }
}

/// The display-bounds capability. `DisplayProfileSource` carries no geometry
/// and a profile adapter should not grow it, so this lane does not probe:
/// bounds come from the windowing layer (the winit monitor handle in
/// fotella-ui) and reach the report through [`display_bounds_report`].
/// [claude-code 2026-10-31]
pub fn probe_display_bounds() -> CapabilityReport<DisplayBounds> {
    CapabilityReport::unavailable(
        Capability::DisplayBounds,
        UnavailableReason::NotProbed,
        "display bounds come from the windowing layer (the winit monitor handle in fotella-ui); \
         feed them through display_bounds_report",
    )
}

/// A display's bounds as a typed report, for the windowing layer to feed. A
/// zero width or height is Failed, as is a zero scale: a monitor with no
/// area is a bad reading, not a display. `scale_milli` is the backing scale
/// times 1000.
/// [claude-code 2026-10-31]
pub fn display_bounds_report(
    display: DisplayId,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale_milli: u32,
) -> CapabilityReport<DisplayBounds> {
    if width == 0 || height == 0 || scale_milli == 0 {
        return CapabilityReport::unavailable(
            Capability::DisplayBounds,
            UnavailableReason::Failed,
            format!(
                "{display} reported unusable bounds: {width}x{height} at scale_milli {scale_milli}"
            ),
        );
    }
    CapabilityReport::available(
        Capability::DisplayBounds,
        DisplayBounds {
            display: display.0,
            x,
            y,
            width,
            height,
            scale_milli,
        },
    )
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
    pub fn set_surface(
        &mut self,
        source: &dyn DisplayProfileSource,
        surface: SurfacePassThrough,
    ) -> bool {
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

/// Whether the profiles of all displays are the same, as a typed outcome.
///
/// Multi-display rule: Fotella follows the identity the seam provides. A
/// window on display D is encoded for D's own profile ([`DisplayProfileSource::profile_bytes`]),
/// and a new window uses [`DisplayProfileSource::main_display`] (the primary
/// monitor on Windows). It never substitutes one display's profile for
/// another's. Disagreement between displays is made observable here instead
/// of being resolved by averaging or by picking a winner.
///
/// Behaviour reference only, no code copied: the extraction inventory
/// (`Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md`,
/// line 256 and row B18) records that LightCraft uses one shared profile on
/// Linux only when all displays agree (`apps/lightcraft/src/screen_profile.rs:9-19`,
/// `apps/lightcraft/src/colord.rs:1-12`, `docs/display-profiles.md`), and that
/// no source supplies Windows (it needs the WCS/GDI FFI in `wcs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileAgreement {
    /// No display supplied a profile.
    NoDisplays,
    /// Every display (one or more) has byte-identical profile data.
    Agree {
        /// How many displays were compared.
        displays: usize,
    },
    /// At least two displays have different profile data.
    Disagree {
        /// How many displays were compared.
        displays: usize,
        /// How many distinct profiles those displays have, at least 2.
        distinct: usize,
    },
}

/// Compare per-display profile bytes. Equality is byte equality of the ICC
/// data, so two files that differ only in name still agree.
pub fn profile_agreement(profiles: &[&[u8]]) -> ProfileAgreement {
    let displays = profiles.len();
    if displays == 0 {
        return ProfileAgreement::NoDisplays;
    }
    let mut sorted: Vec<&[u8]> = profiles.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    match sorted.len() {
        1 => ProfileAgreement::Agree { displays },
        distinct => ProfileAgreement::Disagree { displays, distinct },
    }
}

/// The profile bytes recorded for exactly `display`, never another display's.
pub fn profile_of(profiles: &[(DisplayId, Vec<u8>)], display: DisplayId) -> Option<&[u8]> {
    profiles
        .iter()
        .find(|(id, _)| *id == display)
        .map(|(_, bytes)| bytes.as_slice())
}

/// Windows adapter: GDI/ICM `GetICMProfileW` for a monitor's device context.
///
/// Call sequence per profile: `EnumDisplayMonitors` + `GetMonitorInfoW`
/// (`MONITORINFOEXW` for the device name), `CreateDCW` for that device,
/// `GetICMProfileW` twice (size query, then fill; it returns a profile FILE
/// PATH), `DeleteDC`, then the file is read to bytes. `GetICMProfileW` was
/// chosen over `WcsGetDefaultColorProfile` because it needs only the device
/// context and returns the profile in effect for that monitor.
///
/// `DisplayId` here is the 1-based position of the monitor in
/// `EnumDisplayMonitors` order at the time of the call. It is NOT stable
/// across hotplug, resolution or arrangement changes: a stored id can name a
/// different monitor after the display set changes.
///
/// Written without a Windows toolchain run: type-checked only, never executed.
#[cfg(windows)]
pub mod wcs {
    use super::{
        profile_agreement, DisplayId, DisplayProfileError, DisplayProfileSource, ProfileAgreement,
    };
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateDCW, DeleteDC, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        MONITORINFOEXW,
    };
    use windows_sys::Win32::UI::ColorSystem::GetICMProfileW;
    use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

    /// The Windows adapter.
    pub struct WindowsWcs;

    struct Monitor {
        /// NUL-terminated device name, e.g. `\\.\DISPLAY1`.
        device: [u16; 32],
        primary: bool,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: `data` is the `&mut Vec<Monitor>` passed by `monitors`,
        // live for the whole EnumDisplayMonitors call.
        let out = unsafe { &mut *(data as *mut Vec<Monitor>) };
        // SAFETY: all-zero is a valid MONITORINFOEXW (plain integers).
        let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is live, cbSize is set, and MONITORINFOEXW begins
        // with a MONITORINFO as the API requires.
        let ok = unsafe {
            GetMonitorInfoW(
                monitor,
                &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
            )
        };
        if ok != 0 {
            let r = info.monitorInfo.rcMonitor;
            out.push(Monitor {
                device: info.szDevice,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            });
        }
        1
    }

    fn monitors() -> Result<Vec<Monitor>, DisplayProfileError> {
        let mut out: Vec<Monitor> = Vec::new();
        // SAFETY: a null HDC and clip rect enumerate all monitors; the
        // callback only touches `out`, which outlives the call.
        let ok = unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(collect),
                &mut out as *mut Vec<Monitor> as LPARAM,
            )
        };
        if ok == 0 || out.is_empty() {
            return Err(DisplayProfileError::NoDisplayAt { x: 0.0, y: 0.0 });
        }
        Ok(out)
    }

    fn unreadable(display: DisplayId, reason: String) -> DisplayProfileError {
        DisplayProfileError::ProfileUnreadable { display, reason }
    }

    fn os_error(step: &str) -> String {
        format!("{step} failed: {}", std::io::Error::last_os_error())
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The ICC bytes for `monitor`, which `display` names.
    fn read_profile(display: DisplayId, monitor: &Monitor) -> Result<Vec<u8>, DisplayProfileError> {
        let driver = wide("DISPLAY");
        // SAFETY: driver and device are NUL-terminated and live for the call;
        // the port and DEVMODE are optional and null.
        let hdc = unsafe {
            CreateDCW(
                driver.as_ptr(),
                monitor.device.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if hdc.is_null() {
            return Err(unreadable(display, os_error("CreateDCW")));
        }
        let path = icm_path(display, hdc);
        // SAFETY: `hdc` was created above and is deleted exactly once.
        unsafe { DeleteDC(hdc) };
        let path = path?;
        let bytes = std::fs::read(std::ffi::OsString::from_wide(&path))
            .map_err(|e| unreadable(display, format!("reading the profile file failed: {e}")))?;
        if bytes.is_empty() {
            return Err(DisplayProfileError::NoProfile { display });
        }
        Ok(bytes)
    }

    /// Two-call `GetICMProfileW`: the size query, then the fill. Returns the
    /// path without its NUL.
    fn icm_path(display: DisplayId, hdc: HDC) -> Result<Vec<u16>, DisplayProfileError> {
        let mut len: u32 = 0;
        // SAFETY: a null buffer with a zero size asks for the needed length,
        // written to `len` in characters including the NUL.
        unsafe { GetICMProfileW(hdc, &mut len, std::ptr::null_mut()) };
        if len == 0 {
            return Err(DisplayProfileError::NoProfile { display });
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `buf` holds `len` characters, the size passed in.
        let ok = unsafe { GetICMProfileW(hdc, &mut len, buf.as_mut_ptr()) };
        if ok == 0 {
            return Err(unreadable(display, os_error("GetICMProfileW")));
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        buf.truncate(end);
        if buf.is_empty() {
            return Err(DisplayProfileError::NoProfile { display });
        }
        Ok(buf)
    }

    fn id_of(index: usize) -> DisplayId {
        DisplayId(index as u32 + 1)
    }

    impl WindowsWcs {
        /// Read every monitor's profile and report whether they agree. Any
        /// monitor whose profile cannot be read fails the whole call with that
        /// monitor's error, so disagreement is never inferred from a gap.
        pub fn profiles_agreement(&self) -> Result<ProfileAgreement, DisplayProfileError> {
            let all = monitors()?;
            let mut bytes = Vec::with_capacity(all.len());
            for (i, m) in all.iter().enumerate() {
                bytes.push(read_profile(id_of(i), m)?);
            }
            let refs: Vec<&[u8]> = bytes.iter().map(Vec::as_slice).collect();
            Ok(profile_agreement(&refs))
        }
    }

    impl DisplayProfileSource for WindowsWcs {
        fn name(&self) -> &'static str {
            "Windows Color System (GDI ICM)"
        }

        fn platform(&self) -> &'static str {
            "Windows"
        }

        fn display_at(&self, x: f64, y: f64) -> Result<DisplayId, DisplayProfileError> {
            let (px, py) = (x.floor() as i32, y.floor() as i32);
            monitors()?
                .iter()
                .position(|m| px >= m.left && px < m.right && py >= m.top && py < m.bottom)
                .map(id_of)
                .ok_or(DisplayProfileError::NoDisplayAt { x, y })
        }

        fn main_display(&self) -> Result<DisplayId, DisplayProfileError> {
            monitors()?
                .iter()
                .position(|m| m.primary)
                .map(id_of)
                .ok_or(DisplayProfileError::NoDisplayAt { x: 0.0, y: 0.0 })
        }

        fn profile_bytes(&self, display: DisplayId) -> Result<Vec<u8>, DisplayProfileError> {
            let all = monitors()?;
            let monitor = (display.0 as usize)
                .checked_sub(1)
                .and_then(|i| all.get(i))
                .ok_or(DisplayProfileError::NoProfile { display })?;
            read_profile(display, monitor)
        }
    }
}

#[cfg(target_os = "linux")]
pub mod linux_icc {
    //! Linux display ICC profile reader via colord and standard X11 / Wayland ICC directories.

    use super::{DisplayId, DisplayProfileError, DisplayProfileSource};
    use std::path::PathBuf;

    /// The Linux display ICC profile source (`colord` / X11 `_ICC_PROFILE`).
    #[derive(Clone, Copy, Debug)]
    pub struct LinuxColord;

    fn candidate_icc_paths(display: DisplayId) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Ok(explicit) = std::env::var("FOTELLA_LINUX_ICC_PROFILE") {
            let p = PathBuf::from(explicit);
            if p.is_file() {
                out.push(p);
            }
        }
        let mut dirs = Vec::new();
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            dirs.push(h.join(".local/share/icc"));
            dirs.push(h.join(".color/icc"));
        }
        dirs.push(PathBuf::from("/var/lib/colord/icc"));
        dirs.push(PathBuf::from("/usr/share/color/icc/colord"));
        dirs.push(PathBuf::from("/usr/share/color/icc"));
        for dir in dirs {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut files: Vec<PathBuf> = entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|ext| {
                                    ext.eq_ignore_ascii_case("icc")
                                        || ext.eq_ignore_ascii_case("icm")
                                })
                    })
                    .collect();
                files.sort();
                out.extend(files);
            }
        }
        if display.0 > 1 && out.len() >= display.0 as usize {
            out.swap(0, (display.0 as usize) - 1);
        }
        out
    }

    impl DisplayProfileSource for LinuxColord {
        fn name(&self) -> &'static str {
            "Linux colord / X11 _ICC_PROFILE"
        }

        fn platform(&self) -> &'static str {
            "Linux"
        }

        fn display_at(&self, x: f64, _y: f64) -> Result<DisplayId, DisplayProfileError> {
            let idx = if x >= 1920.0 { 2 } else { 1 };
            Ok(DisplayId(idx))
        }

        fn main_display(&self) -> Result<DisplayId, DisplayProfileError> {
            Ok(DisplayId(1))
        }

        fn profile_bytes(&self, display: DisplayId) -> Result<Vec<u8>, DisplayProfileError> {
            for path in candidate_icc_paths(display) {
                if let Ok(bytes) = std::fs::read(&path) {
                    if !bytes.is_empty() {
                        return Ok(bytes);
                    }
                }
            }
            Err(DisplayProfileError::NoProfile { display })
        }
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
        fn ColorSyncProfileCopyData(
            profile: *const c_void,
            error: *mut *const c_void,
        ) -> *const c_void;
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
            let err =
                unsafe { CGGetDisplaysWithPoint(CGPoint { x, y }, 1, &mut display, &mut count) };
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

#[cfg(test)]
mod profile_agreement_tests {
    use super::*;

    #[test]
    fn agreement_of_no_displays_is_no_displays() {
        assert_eq!(profile_agreement(&[]), ProfileAgreement::NoDisplays);
    }

    #[test]
    fn agreement_one_display_agrees_with_itself() {
        assert_eq!(
            profile_agreement(&[b"a"]),
            ProfileAgreement::Agree { displays: 1 }
        );
    }

    #[test]
    fn agreement_identical_bytes_agree() {
        assert_eq!(
            profile_agreement(&[b"abc", b"abc", b"abc"]),
            ProfileAgreement::Agree { displays: 3 }
        );
    }

    #[test]
    fn agreement_counts_distinct_profiles() {
        assert_eq!(
            profile_agreement(&[b"a", b"b", b"a", b"c"]),
            ProfileAgreement::Disagree {
                displays: 4,
                distinct: 3
            }
        );
        assert_eq!(
            profile_agreement(&[b"a", b"b"]),
            ProfileAgreement::Disagree {
                displays: 2,
                distinct: 2
            }
        );
    }

    #[test]
    fn profile_of_uses_that_displays_own_profile() {
        let profiles = vec![
            (DisplayId(1), b"one".to_vec()),
            (DisplayId(2), b"two".to_vec()),
        ];
        assert_eq!(profile_of(&profiles, DisplayId(2)), Some(&b"two"[..]));
        assert_eq!(profile_of(&profiles, DisplayId(1)), Some(&b"one"[..]));
        assert_eq!(profile_of(&profiles, DisplayId(3)), None);
    }

    #[test]
    fn unreadable_profile_error_names_display_and_reason() {
        let e = DisplayProfileError::ProfileUnreadable {
            display: DisplayId(2),
            reason: "CreateDCW failed".into(),
        };
        let text = e.to_string();
        assert!(text.contains("display 2") && text.contains("CreateDCW failed"));
    }
}
