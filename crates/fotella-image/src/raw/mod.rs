//! RAW decode seam: an engine-free frame type, a decoder trait, and the
//! process containment that keeps a hostile RAW file away from the UI process.
//!
//! The ratified design (section 2) requires that a malformed file cannot take
//! down the application, and rawler, the chosen engine, is alpha and may panic
//! or exhaust memory on malformed input. So the engine lives in a separate
//! worker executable (`fotella-raw-worker`, built with the `rawler` feature)
//! and the parent talks to it through [`IsolatedRawDecoder`]. Everything in
//! this module tree except [`rawler_adapter`] is engine-free and always
//! compiled, so the rest of the workspace can depend on [`RawFrame`] without
//! linking an LGPL library.

use std::path::{Path, PathBuf};

pub mod develop;
pub mod isolated;
pub mod memory;
#[cfg(feature = "rawler")]
pub mod rawler_adapter;
pub mod wire;

pub use develop::{
    develop, develop_as_shot, develop_as_shot_tiled, develop_tiled, plan, Demosaic, DevelopError,
    MatrixRule, RawDevelopRecipe, RawTileSource, WhiteBalanceSource, RAW_RECIPE_VERSION,
};
pub use isolated::{
    last_decode_run, IsolatedRawDecoder, LeasedRawFrame, WorkerLimits, WorkerReport,
};
pub use memory::{
    decode_reservation, decoder_hint, measured_decode_reservation, probe_reservation,
    DecodeReservation, DecoderIdentity, RawPhotometricLayout, RawProbeRecord, RawStorageKind,
    ReservationError, ReservationEvidence, DNG_LINEAR_3CH_MAX_PIXELS, MEASURED_RAWLER_VERSION,
    MEASURED_WORKER_SHA256, SAMPLER_OVERSHOOT_BYTES,
};
#[cfg(feature = "rawler")]
pub use rawler_adapter::RawlerDecoder;

/// A RAW decoder engine.
///
/// The trait exists so a second engine can slot in without touching callers.
/// `LibRawDecoder` is a deliberately unbuilt adapter slot: the plan adds LibRaw
/// only when the acceptance corpus holds a camera Fotella promises and rawler
/// cannot decode it correctly. LibRaw would bring a C/C++ toolchain, ABI and
/// packaging cost and a second camera database, and the no-unnecessary-
/// dependency rule forbids carrying two RAW engines before that evidence exists.
pub trait RawDecoder: Send + Sync {
    /// Stable engine name for logs and diagnostics.
    fn name(&self) -> &'static str;

    /// Decode the file at `path` into an undemosaiced [`RawFrame`].
    fn decode(&self, path: &Path) -> Result<RawFrame, RawDecodeError>;
}

/// A colour filter array pattern, row-major colour indices (0 R, 1 G, 2 B,
/// 3 the fourth colour). Copied out of the engine so no engine type leaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CfaPattern {
    /// Pattern name such as `RGGB`.
    pub name: String,
    /// Repeat width in pixels.
    pub width: u32,
    /// Repeat height in pixels.
    pub height: u32,
    /// `width * height` colour indices, row-major.
    pub colors: Vec<u8>,
}

/// How the samples of a [`RawFrame`] are to be interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SampleLayout {
    /// One sample per pixel behind a colour filter array (a mosaic).
    Cfa(CfaPattern),
    /// Three samples per pixel, already demosaiced but still sensor-linear.
    LinearRaw,
    /// Monochrome sensor data.
    BlackIsZero,
}

/// One XYZ-to-camera colour matrix tagged with the light it was measured under.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorMatrix {
    /// EXIF/DNG LightSource code, for example 17 = standard light A, 21 = D65.
    pub illuminant: u16,
    /// Row-major matrix values, 9 (3x3) or 12 (4x3).
    pub xyz_to_cam: Vec<f32>,
}

/// The sample buffer of a [`RawFrame`].
#[derive(Clone, PartialEq)]
pub enum RawPixels {
    /// Integer samples, the usual case.
    U16(Vec<u16>),
    /// Floating-point samples, as in some DNGs.
    F32(Vec<f32>),
}

// Hand-written for the same reason as `RawFrame`: never dump the samples.
impl std::fmt::Debug for RawPixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self {
            RawPixels::U16(_) => "U16",
            RawPixels::F32(_) => "F32",
        };
        write!(f, "RawPixels::{kind}({} samples)", self.len())
    }
}

impl RawPixels {
    /// Number of samples held.
    pub fn len(&self) -> usize {
        match self {
            RawPixels::U16(v) => v.len(),
            RawPixels::F32(v) => v.len(),
        }
    }

    /// True when no samples are held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// An undemosaiced RAW frame with the metadata needed to process it, using
/// engine-free types only.
#[derive(Clone)]
pub struct RawFrame {
    /// Width in samples.
    pub width: u32,
    /// Height in samples.
    pub height: u32,
    /// Significant bits per sample, 1 to 32.
    pub bits_per_sample: u32,
    /// Samples per pixel: 1 for CFA mosaics, 3 for LinearRaw.
    pub channels: u32,
    /// How to interpret the samples.
    pub layout: SampleLayout,
    /// Black levels (one value, or per CFA position / channel).
    pub black_levels: Vec<f32>,
    /// White (saturation) levels.
    pub white_levels: Vec<u32>,
    /// As-shot white balance multipliers in RGBE order; slot 4 may be NaN, and
    /// all of the first three are NaN when the file recorded none.
    pub wb_coeffs: [f32; 4],
    /// Colour matrices sorted by illuminant.
    pub color_matrices: Vec<ColorMatrix>,
    /// EXIF orientation `1..=8`, with `0` meaning unknown.
    pub orientation: u8,
    /// Camera make as encoded in the file.
    pub make: String,
    /// Camera model as encoded in the file.
    pub model: String,
    /// The samples, `width * height * channels` of them.
    pub pixels: RawPixels,
}

// Hand-written like `DecodedImage`: a derived Debug would dump every sample.
impl std::fmt::Debug for RawFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bits_per_sample", &self.bits_per_sample)
            .field("channels", &self.channels)
            .field("layout", &self.layout)
            .field("orientation", &self.orientation)
            .field("make", &self.make)
            .field("model", &self.model)
            .field("sample_count", &self.pixels.len())
            .finish()
    }
}

impl RawFrame {
    /// Check the invariants every consumer relies on. A frame from the worker
    /// is untrusted input, so the parent runs this before handing it on.
    pub fn validate(&self) -> Result<(), RawDecodeError> {
        let bad = |m: &str| Err(RawDecodeError::Contract(m.to_string()));
        if self.width == 0 || self.height == 0 || self.channels == 0 {
            return bad("width, height and channels must be non-zero");
        }
        let expected = u64::from(self.width)
            .checked_mul(u64::from(self.height))
            .and_then(|n| n.checked_mul(u64::from(self.channels)));
        if expected != Some(self.pixels.len() as u64) {
            return bad("sample count does not equal width * height * channels");
        }
        if !(1..=32).contains(&self.bits_per_sample) {
            return bad("bits_per_sample must be in 1..=32");
        }
        if self.black_levels.is_empty() || self.white_levels.is_empty() {
            return bad("black_levels and white_levels must be non-empty");
        }
        if self.black_levels.iter().any(|b| !b.is_finite()) {
            return bad("black levels must be finite");
        }
        let max_black = self.black_levels.iter().fold(f32::MIN, |a, &b| a.max(b));
        if self.white_levels.iter().any(|&w| (w as f32) <= max_black) {
            return bad("every white level must exceed every black level");
        }
        // All three NaN means the file recorded no as-shot white balance; the
        // develop path then picks a fallback, so that is not a contract breach.
        let wb = &self.wb_coeffs[..3];
        if !wb.iter().all(|c| c.is_nan()) && wb.iter().any(|c| !c.is_finite() || *c <= 0.0) {
            return bad("wb_coeffs[0..3] must be finite and positive, or all NaN");
        }
        for m in &self.color_matrices {
            if !matches!(m.xyz_to_cam.len(), 9 | 12) || m.xyz_to_cam.iter().any(|v| !v.is_finite())
            {
                return bad("colour matrix must have 9 or 12 finite values");
            }
        }
        if self.orientation > 8 {
            return bad("orientation must be 0..=8");
        }
        if let SampleLayout::Cfa(p) = &self.layout {
            let cells = u64::from(p.width) * u64::from(p.height);
            if p.width == 0 || p.height == 0 || p.colors.len() as u64 != cells {
                return bad("CFA pattern dimensions do not match its colours");
            }
            if self.channels != 1 {
                return bad("a CFA frame must have exactly one channel");
            }
        }
        Ok(())
    }
}

/// Everything that can go wrong decoding a RAW file. Every variant is
/// recoverable: the caller shows a placeholder and carries on.
#[derive(Debug, thiserror::Error)]
pub enum RawDecodeError {
    /// The file could not be read.
    #[error("reading {path}: {source}")]
    Io {
        /// Path of the file.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The file exceeds the preflight size limit; no worker was spawned.
    #[error("{path} is {bytes} bytes, over the {limit} byte limit")]
    TooLarge {
        /// Path of the file.
        path: PathBuf,
        /// Actual size.
        bytes: u64,
        /// Configured limit.
        limit: u64,
    },

    /// The engine rejected the file (worker exit status 2).
    #[error("decoding {path}: {message}")]
    Decode {
        /// Path of the file.
        path: PathBuf,
        /// The worker's one-line explanation.
        message: String,
    },

    /// The worker exited with a status other than 0 or 2, or died by signal.
    #[error("RAW worker crashed decoding {path}: {status}")]
    WorkerCrashed {
        /// Path of the file.
        path: PathBuf,
        /// Rendered exit status or signal.
        status: String,
    },

    /// The worker ran past its time limit and was killed.
    #[error("RAW worker timed out after {limit_ms} ms decoding {path}")]
    Timeout {
        /// Path of the file.
        path: PathBuf,
        /// The limit that was exceeded.
        limit_ms: u64,
    },

    /// The worker's resident memory passed the ceiling and it was killed.
    #[error("RAW worker used {peak_bytes} bytes (limit {limit_bytes}) decoding {path}")]
    MemoryCeiling {
        /// Path of the file.
        path: PathBuf,
        /// Resident bytes at the sample that tripped the ceiling.
        peak_bytes: u64,
        /// The ceiling.
        limit_bytes: u64,
        /// Bytes observed above the reservation at the killing sample.
        overrun_bytes: u64,
    },

    /// The shared governor or measured reservation refused the decode.
    #[error("RAW decode admission refused for {path}: {message}")]
    Admission {
        /// Path that was not admitted.
        path: PathBuf,
        /// Checked arithmetic, budget, key, or evidence-cap reason.
        message: String,
    },

    /// The frame file was missing, malformed or truncated.
    #[error("bad frame from RAW worker for {path}: {message}")]
    Protocol {
        /// Path of the file.
        path: PathBuf,
        /// What was wrong with the frame file.
        message: String,
    },

    /// The worker executable could not be started.
    #[error("spawning RAW worker {worker}: {source}")]
    Spawn {
        /// Worker executable path.
        worker: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// A frame broke the [`RawFrame::validate`] invariants.
    #[error("RAW frame violates its contract: {0}")]
    Contract(String),

    /// The file is valid but uses something this engine cannot handle.
    #[error("unsupported RAW file: {0}")]
    Unsupported(String),
}
