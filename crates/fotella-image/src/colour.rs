//! ICC colour management: embedded profiles in, linear Rec.709 working
//! pixels, and the profile-to-profile transforms export needs.
//!
//! The engine is `moxcms`, a pure-Rust ICC v2/v4 engine. It is already in the
//! dependency graph as the colour engine of the pinned `image` 0.25.10, so this
//! crate names it directly instead of adding Little CMS, which would bring a C
//! build (system `liblcms2` through pkg-config, or the vendored C source
//! through `cc`) to all three platforms for a second engine doing the same
//! job. The decision is recorded in this crate's `Cargo.toml`. Every engine
//! type stays private to this module, so a later swap to Little CMS changes
//! this file and nothing that calls it.
//!
//! Rules, from the float RAW pipeline plan, section 3:
//!
//! - An embedded RGB or grey ICC profile is authoritative. It is parsed,
//!   validated, and used to convert the pixels into linear Rec.709.
//! - A file without a profile is taken as sRGB, and the decode says so through
//!   [`SourceColour::AssumedSrgb`] rather than acting silently.
//! - A profile that cannot be parsed, describes another colour space (CMYK,
//!   Lab and the rest), or has a device class that is not a colour space
//!   description is refused with a [`ColourError`]. It is never dropped.
//!
//! Transforms use the relative colorimetric intent: these are matrix-shaper
//! photo profiles, and relative colorimetric keeps in-gamut colours exact.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

#[cfg(test)]
use image::{DynamicImage, ImageDecoder, ImageReader};
use moxcms::{
    ColorProfile, DataColorSpace, Layout, ProfileClass, ProfileText, RenderingIntent,
    ToneReprCurve, TransformExecutor, TransformOptions,
};

use crate::error::{ImageError, Result};
use crate::linear::LinearImage;

/// Why a profile or a colour transform was refused.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ColourError {
    /// The bytes are not a readable ICC profile.
    #[error("malformed ICC profile: {reason}")]
    Malformed {
        /// What the parser rejected.
        reason: String,
    },

    /// The profile is well formed but describes pixels Fotella does not
    /// convert yet. Year one accepts RGB and grey sources only.
    #[error("unsupported ICC profile: {reason}")]
    Unsupported {
        /// Which property is unsupported.
        reason: String,
    },

    /// The engine could not build or run the transform between two profiles.
    #[error("colour transform failed: {reason}")]
    Transform {
        /// The engine's explanation.
        reason: String,
    },

    /// A grey profile was attached to pixels whose channels differ, so the
    /// profile cannot describe them.
    #[error("grey ICC profile attached to colour pixels")]
    GreyProfileOnColourPixels,
}

/// The colour space a supported profile describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileSpace {
    /// Three-channel RGB.
    Rgb,
    /// One-channel grey.
    Grey,
}

/// What Fotella records about a profile: enough for a diagnostic line and to
/// tell two profiles apart, without holding the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileInfo {
    /// The profile's own description tag, when it has one.
    pub description: Option<String>,
    /// RGB or grey.
    pub space: ProfileSpace,
    /// ICC version as major and minor, for example `(4, 3)`.
    pub version: (u8, u8),
    /// FNV-1a 64 of the exact profile bytes. An identity digest for
    /// diagnostics and asset metadata, not a security hash.
    pub digest: u64,
    /// Profile length in bytes.
    pub len: usize,
}

/// What described a decoded file's pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceColour {
    /// The file embedded this profile. The pixels were converted from it into
    /// linear Rec.709 through an ICC transform: the source space is measured.
    Embedded(ProfileInfo),
    /// The file embedded no profile. The pixels were taken as sRGB and
    /// decoded through the sRGB transfer: the source space is assumed.
    AssumedSrgb,
    /// A camera RAW: camera RGB taken into linear Rec.709 by the develop
    /// recipe's camera matrix, built from the file's colour matrices. No ICC
    /// profile describes the source, and none is assumed.
    CameraMatrix,
}

/// Profiles Fotella builds itself rather than reading from a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinProfile {
    /// sRGB IEC 61966-2.1: the year-one export profile.
    Srgb,
    /// Display P3 (P3 primaries, D65, sRGB transfer).
    DisplayP3,
    /// The working space: Rec.709 primaries, D65, linear transfer.
    LinearRec709,
}

/// Creation date written into every built-in profile header: 2026-10-20
/// 00:00:00, as six big-endian `u16` fields (ICC `dateTimeNumber`).
const BUILTIN_PROFILE_DATE: [u8; 12] = [0x07, 0xea, 0, 10, 0, 20, 0, 0, 0, 0, 0, 0];

/// A parsed, validated ICC profile and its exact bytes.
#[derive(Clone)]
pub struct Profile {
    inner: ColorProfile,
    bytes: Arc<[u8]>,
    info: ProfileInfo,
}

impl std::fmt::Debug for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Profile").field("info", &self.info).finish()
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn text_of(text: &ProfileText) -> Option<String> {
    let s = match text {
        ProfileText::PlainString(s) => s.clone(),
        ProfileText::Localizable(strings) => strings.first()?.value.clone(),
        ProfileText::Description(d) => {
            if d.unicode_string.is_empty() {
                d.ascii_string.clone()
            } else {
                d.unicode_string.clone()
            }
        }
    };
    let s = s.trim_end_matches('\0').trim().to_owned();
    (!s.is_empty()).then_some(s)
}

fn working_colour_profile() -> ColorProfile {
    let mut p = ColorProfile::new_srgb();
    let linear = ToneReprCurve::Parametric(vec![1.0]);
    p.red_trc = Some(linear.clone());
    p.green_trc = Some(linear.clone());
    p.blue_trc = Some(linear);
    // The transfer must come from the TRC tags above, not a CICP sRGB hint.
    p.cicp = None;
    p.description = Some(ProfileText::PlainString("Fotella linear Rec.709".into()));
    p
}

fn transform_options() -> TransformOptions {
    TransformOptions {
        rendering_intent: RenderingIntent::RelativeColorimetric,
        // The embedded TRC tags are authoritative; a CICP hint inside the
        // profile must not override them.
        allow_use_cicp_transfer: false,
        prefer_fixed_point: false,
        // Matrix-shaper transforms evaluate the curves analytically and do
        // not clamp, so wide-gamut input survives into the working space.
        // Export clips at its own boundary.
        allow_extended_range_rgb_xyz: true,
        ..TransformOptions::default()
    }
}

impl Profile {
    /// Parse and validate ICC bytes.
    ///
    /// Refuses malformed bytes, colour spaces other than RGB and grey, device
    /// links, abstract and named-colour profiles, and any profile the engine
    /// cannot build a transform from. A profile that passes can always be
    /// converted into the working space.
    pub fn parse(bytes: &[u8]) -> std::result::Result<Self, ColourError> {
        if bytes.len() < 132 || &bytes[36..40] != b"acsp" {
            return Err(ColourError::Malformed {
                reason: "missing the ICC header signature".into(),
            });
        }
        let inner = ColorProfile::new_from_slice(bytes).map_err(|e| ColourError::Malformed {
            reason: e.to_string(),
        })?;
        let space = match inner.color_space {
            DataColorSpace::Rgb => ProfileSpace::Rgb,
            DataColorSpace::Gray => ProfileSpace::Grey,
            other => {
                return Err(ColourError::Unsupported {
                    reason: format!("colour space {other:?}; Fotella converts RGB and grey"),
                });
            }
        };
        match inner.profile_class {
            ProfileClass::InputDevice
            | ProfileClass::DisplayDevice
            | ProfileClass::OutputDevice
            | ProfileClass::ColorSpace => {}
            other => {
                return Err(ColourError::Unsupported {
                    reason: format!("device class {other:?} does not describe image pixels"),
                });
            }
        }
        if !matches!(inner.pcs, DataColorSpace::Xyz | DataColorSpace::Lab) {
            return Err(ColourError::Unsupported {
                reason: format!("connection space {:?}", inner.pcs),
            });
        }
        let info = ProfileInfo {
            description: inner.description.as_ref().and_then(text_of),
            space,
            version: (bytes[8], bytes[9] >> 4),
            digest: fnv1a64(bytes),
            len: bytes.len(),
        };
        let profile = Self {
            inner,
            bytes: bytes.into(),
            info,
        };
        // Building the transform is the only way to know the engine can read
        // every tag the conversion needs.
        Transform::new(&profile, Self::builtin(BuiltinProfile::LinearRec709))?;
        Ok(profile)
    }

    /// One of Fotella's own profiles. The bytes are the engine's ICC encoding
    /// of a profile built from published primaries and transfer curves, so
    /// they are freely redistributable, and they are identical on every call.
    pub fn builtin(which: BuiltinProfile) -> &'static Profile {
        static SRGB: OnceLock<Profile> = OnceLock::new();
        static P3: OnceLock<Profile> = OnceLock::new();
        static LINEAR: OnceLock<Profile> = OnceLock::new();
        let (cell, build): (&OnceLock<Profile>, fn() -> ColorProfile) = match which {
            BuiltinProfile::Srgb => (&SRGB, ColorProfile::new_srgb),
            BuiltinProfile::DisplayP3 => (&P3, ColorProfile::new_display_p3),
            BuiltinProfile::LinearRec709 => (&LINEAR, working_colour_profile),
        };
        cell.get_or_init(|| {
            let inner = build();
            let mut bytes = inner
                .encode()
                .expect("a built-in matrix-shaper profile always encodes");
            // The engine stamps the header's creation date with the wall
            // clock. Pin it, so the profile, its digest and every exported
            // file are identical across runs. The profile ID field stays zero
            // (the engine writes none), so nothing else depends on the date.
            bytes[24..36].copy_from_slice(&BUILTIN_PROFILE_DATE);
            let info = ProfileInfo {
                description: inner.description.as_ref().and_then(text_of),
                space: ProfileSpace::Rgb,
                version: (bytes[8], bytes[9] >> 4),
                digest: fnv1a64(&bytes),
                len: bytes.len(),
            };
            Profile {
                inner,
                bytes: bytes.into(),
                info,
            }
        })
    }

    /// The exact profile bytes, for embedding.
    pub fn icc_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The diagnostic record for this profile.
    pub fn info(&self) -> &ProfileInfo {
        &self.info
    }

    /// The profile's transfer curves and colorants, for a display report.
    /// The colorants are the profile's own tags, which ICC adapts to the D50
    /// connection space, so they compare against another profile's colorants
    /// and not against published D65 chromaticities.
    pub fn character(&self) -> ProfileCharacter {
        let xy = |c: &moxcms::Xyzd| {
            let sum = c.x + c.y + c.z;
            if sum > 0.0 {
                [c.x / sum, c.y / sum]
            } else {
                [0.0, 0.0]
            }
        };
        let p = &self.inner;
        let trcs = match self.info.space {
            ProfileSpace::Rgb => [&p.red_trc, &p.green_trc, &p.blue_trc],
            ProfileSpace::Grey => [&p.gray_trc, &p.gray_trc, &p.gray_trc],
        };
        let has_luts = p.lut_a_to_b_colorimetric.is_some()
            || p.lut_a_to_b_perceptual.is_some()
            || p.lut_b_to_a_colorimetric.is_some();
        ProfileCharacter {
            transfer: trcs.map(|t| t.as_ref().map(TransferCurve::of)),
            red_xy: xy(&p.red_colorant),
            green_xy: xy(&p.green_colorant),
            blue_xy: xy(&p.blue_colorant),
            has_luts,
        }
    }
}

/// The raw matrix-shaper tags of an RGB profile: what an independent
/// reference implementation needs to evaluate the profile without the engine.
#[derive(Clone, Debug, PartialEq)]
pub struct MatrixShaper {
    /// Red, green and blue colorant XYZ, D50-adapted, as columns in that
    /// order: `colorants[c]` is colorant `c`.
    pub colorants: [[f64; 3]; 3],
    /// Red, green and blue transfer curves, encoded value to linear.
    pub curves: [RawCurve; 3],
}

/// A transfer curve's raw tag data.
#[derive(Clone, Debug, PartialEq)]
pub enum RawCurve {
    /// ICC parametric curve parameters, `g` first.
    Parametric(Vec<f32>),
    /// Sampled curve: an empty table is identity, one entry a u8.8 gamma,
    /// more entries an evenly spaced table normalised to 65535.
    Sampled(Vec<u16>),
}

impl Profile {
    /// The matrix-shaper tags, when this is an RGB profile with colorants
    /// and three curves and no lookup tables the engine would prefer.
    pub fn matrix_shaper(&self) -> Option<MatrixShaper> {
        let p = &self.inner;
        if self.info.space != ProfileSpace::Rgb || self.character().has_luts {
            return None;
        }
        let raw = |t: &Option<ToneReprCurve>| match t.as_ref()? {
            ToneReprCurve::Parametric(v) => Some(RawCurve::Parametric(v.clone())),
            ToneReprCurve::Lut(v) => Some(RawCurve::Sampled(v.clone())),
        };
        let xyz = |c: &moxcms::Xyzd| [c.x, c.y, c.z];
        Some(MatrixShaper {
            colorants: [
                xyz(&p.red_colorant),
                xyz(&p.green_colorant),
                xyz(&p.blue_colorant),
            ],
            curves: [raw(&p.red_trc)?, raw(&p.green_trc)?, raw(&p.blue_trc)?],
        })
    }

    /// Build a display-class matrix-shaper profile from its tags, for
    /// fixtures that need a monitor profile other than sRGB. The bytes go
    /// through [`Profile::parse`], so the result is validated like any
    /// profile read from a file or the system.
    pub fn from_matrix_shaper(
        description: &str,
        tags: &MatrixShaper,
    ) -> std::result::Result<Self, ColourError> {
        let mut p = ColorProfile::new_srgb();
        p.profile_class = ProfileClass::DisplayDevice;
        let xyz = |c: [f64; 3]| moxcms::Xyzd {
            x: c[0],
            y: c[1],
            z: c[2],
        };
        p.red_colorant = xyz(tags.colorants[0]);
        p.green_colorant = xyz(tags.colorants[1]);
        p.blue_colorant = xyz(tags.colorants[2]);
        let curve = |c: &RawCurve| match c {
            RawCurve::Parametric(v) => ToneReprCurve::Parametric(v.clone()),
            RawCurve::Sampled(v) => ToneReprCurve::Lut(v.clone()),
        };
        p.red_trc = Some(curve(&tags.curves[0]));
        p.green_trc = Some(curve(&tags.curves[1]));
        p.blue_trc = Some(curve(&tags.curves[2]));
        p.cicp = None;
        p.description = Some(ProfileText::PlainString(description.into()));
        let mut bytes = p.encode().map_err(|e| ColourError::Malformed {
            reason: e.to_string(),
        })?;
        bytes[24..36].copy_from_slice(&BUILTIN_PROFILE_DATE);
        Self::parse(&bytes)
    }
}

/// One channel's transfer curve, as the profile states it.
#[derive(Clone, Debug, PartialEq)]
pub enum TransferCurve {
    /// An ICC parametric curve: its function type's parameters, `g` first.
    Parametric(Vec<f32>),
    /// A sampled curve with this many entries. One entry is a pure gamma
    /// encoded as u8.8, given in `gamma`.
    Sampled {
        /// Number of samples.
        entries: usize,
        /// The exponent, when the curve is a single-entry gamma.
        gamma: Option<f32>,
    },
}

impl TransferCurve {
    fn of(curve: &ToneReprCurve) -> Self {
        match curve {
            ToneReprCurve::Parametric(params) => Self::Parametric(params.clone()),
            ToneReprCurve::Lut(samples) => Self::Sampled {
                entries: samples.len(),
                gamma: (samples.len() == 1).then(|| f32::from(samples[0]) / 256.0),
            },
        }
    }

    /// Whether this is the sRGB piecewise curve: ICC parametric type 3 with
    /// the IEC 61966-2.1 constants, to four decimal places.
    pub fn is_srgb(&self) -> bool {
        const SRGB: [f32; 5] = [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045];
        match self {
            Self::Parametric(p) if p.len() == 5 => {
                p.iter().zip(SRGB).all(|(a, b)| (a - b).abs() < 1e-4)
            }
            _ => false,
        }
    }
}

impl std::fmt::Display for TransferCurve {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            _ if self.is_srgb() => write!(f, "sRGB piecewise"),
            Self::Parametric(p) if p.len() == 1 => write!(f, "gamma {:.4}", p[0]),
            Self::Parametric(p) => write!(f, "parametric {p:?}"),
            Self::Sampled { gamma: Some(g), .. } => write!(f, "gamma {g:.4}"),
            Self::Sampled { entries, .. } => write!(f, "sampled, {entries} entries"),
        }
    }
}

/// What a profile says about its transfer and gamut.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileCharacter {
    /// Red, green and blue transfer curves. A grey profile repeats its one
    /// curve. `None` where the profile has no curve tag (a LUT profile).
    pub transfer: [Option<TransferCurve>; 3],
    /// Red colorant chromaticity, D50-adapted.
    pub red_xy: [f64; 2],
    /// Green colorant chromaticity, D50-adapted.
    pub green_xy: [f64; 2],
    /// Blue colorant chromaticity, D50-adapted.
    pub blue_xy: [f64; 2],
    /// Whether the profile carries A2B or B2A lookup tables. The engine then
    /// prefers the tables over the matrix and curves.
    pub has_luts: bool,
}

impl ProfileCharacter {
    /// The largest chromaticity distance between this profile's colorants
    /// and `other`'s.
    pub fn colorant_distance(&self, other: &ProfileCharacter) -> f64 {
        [
            (self.red_xy, other.red_xy),
            (self.green_xy, other.green_xy),
            (self.blue_xy, other.blue_xy),
        ]
        .iter()
        .map(|(a, b)| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt())
        .fold(0.0, f64::max)
    }

    /// The built-in profile whose colorants lie within 0.005 in xy of these,
    /// if one does. Gamut only: the transfer is reported separately.
    pub fn nearest_gamut(&self) -> Option<BuiltinProfile> {
        [BuiltinProfile::Srgb, BuiltinProfile::DisplayP3]
            .into_iter()
            .find(|b| self.colorant_distance(&Profile::builtin(*b).character()) < 0.005)
    }
}

impl std::fmt::Display for ProfileCharacter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let curve = |c: &Option<TransferCurve>| {
            c.as_ref()
                .map_or_else(|| "none".to_owned(), ToString::to_string)
        };
        if self.transfer[0] == self.transfer[1] && self.transfer[1] == self.transfer[2] {
            write!(f, "transfer {}", curve(&self.transfer[0]))?;
        } else {
            write!(
                f,
                "transfer R {} / G {} / B {}",
                curve(&self.transfer[0]),
                curve(&self.transfer[1]),
                curve(&self.transfer[2])
            )?;
        }
        let gamut = match self.nearest_gamut() {
            Some(BuiltinProfile::Srgb) => "sRGB primaries",
            Some(BuiltinProfile::DisplayP3) => "Display P3 primaries",
            _ => "custom primaries",
        };
        write!(
            f,
            "; {gamut} (D50 xy R {:.4},{:.4} G {:.4},{:.4} B {:.4},{:.4})",
            self.red_xy[0],
            self.red_xy[1],
            self.green_xy[0],
            self.green_xy[1],
            self.blue_xy[0],
            self.blue_xy[1]
        )?;
        if self.has_luts {
            write!(f, "; lookup tables present")?;
        }
        Ok(())
    }
}

/// A conversion from one profile's encoding to another's, on `f32` samples
/// normalised to `0.0..=1.0`. Output may fall outside that range; callers
/// that quantise clip at their own boundary.
pub struct Transform {
    executor: Arc<dyn TransformExecutor<f32> + Send + Sync>,
    grey_source: bool,
}

impl Transform {
    /// Build the transform from `src` to `dst`. `dst` must be RGB.
    pub fn new(src: &Profile, dst: &Profile) -> std::result::Result<Self, ColourError> {
        if dst.info.space != ProfileSpace::Rgb {
            return Err(ColourError::Unsupported {
                reason: "a grey profile cannot be a conversion target".into(),
            });
        }
        let grey_source = src.info.space == ProfileSpace::Grey;
        let layout = if grey_source {
            Layout::Gray
        } else {
            Layout::Rgb
        };
        let executor = src
            .inner
            .create_transform_f32(layout, &dst.inner, Layout::Rgb, transform_options())
            .map_err(|e| ColourError::Transform {
                reason: e.to_string(),
            })?;
        Ok(Self {
            executor,
            grey_source,
        })
    }

    /// From `profile` into linear Rec.709.
    pub fn to_working(profile: &Profile) -> std::result::Result<Self, ColourError> {
        Self::new(profile, Profile::builtin(BuiltinProfile::LinearRec709))
    }

    /// From linear Rec.709 into `profile`.
    pub fn from_working(profile: &Profile) -> std::result::Result<Self, ColourError> {
        Self::new(Profile::builtin(BuiltinProfile::LinearRec709), profile)
    }

    /// Convert interleaved RGB `f32` samples from an RGB source into `dst`,
    /// without allocating. `dst` must be as long as `src`. Non-finite results
    /// become 0, as in [`Self::convert_rgb`].
    pub fn convert_flat(
        &self,
        src: &[f32],
        dst: &mut [f32],
    ) -> std::result::Result<(), ColourError> {
        if self.grey_source {
            return Err(ColourError::Unsupported {
                reason: "convert_flat takes an RGB source".into(),
            });
        }
        self.executor
            .transform(src, dst)
            .map_err(|e| ColourError::Transform {
                reason: e.to_string(),
            })?;
        for c in dst.iter_mut() {
            if !c.is_finite() {
                *c = 0.0;
            }
        }
        Ok(())
    }

    /// Whether the source profile is grey, so [`Self::convert_grey_flat`]
    /// is the call to make.
    pub(crate) fn grey_source(&self) -> bool {
        self.grey_source
    }

    /// Convert grey `f32` samples from a grey source into interleaved RGB
    /// `dst`, without allocating. `dst` must be three times as long as `src`.
    /// Non-finite results become 0, as in [`Self::convert_rgb`].
    pub(crate) fn convert_grey_flat(
        &self,
        src: &[f32],
        dst: &mut [f32],
    ) -> std::result::Result<(), ColourError> {
        if !self.grey_source {
            return Err(ColourError::Unsupported {
                reason: "convert_grey_flat takes a grey source".into(),
            });
        }
        self.executor
            .transform(src, dst)
            .map_err(|e| ColourError::Transform {
                reason: e.to_string(),
            })?;
        for c in dst.iter_mut() {
            if !c.is_finite() {
                *c = 0.0;
            }
        }
        Ok(())
    }

    /// Convert RGB samples. For a grey source profile every pixel must have
    /// equal channels, which is how decode expands grey; the grey value is
    /// then converted.
    pub fn convert_rgb(&self, rgb: &[[f32; 3]]) -> std::result::Result<Vec<[f32; 3]>, ColourError> {
        let src: Vec<f32> = if self.grey_source {
            rgb.iter()
                .map(|p| {
                    if p[0] == p[1] && p[1] == p[2] {
                        Ok(p[0])
                    } else {
                        Err(ColourError::GreyProfileOnColourPixels)
                    }
                })
                .collect::<std::result::Result<_, _>>()?
        } else {
            rgb.as_flattened().to_vec()
        };
        let mut dst = vec![0.0f32; rgb.len() * 3];
        self.executor
            .transform(&src, &mut dst)
            .map_err(|e| ColourError::Transform {
                reason: e.to_string(),
            })?;
        Ok(dst
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| {
                // A non-finite engine result would break the LinearImage
                // invariant; treat it as black rather than propagate NaN.
                p.map(|c| if c.is_finite() { c } else { 0.0 })
            })
            .collect())
    }
}

/// A raster decoded into the working space, with the record of how.
#[derive(Clone, Debug)]
pub struct WorkingDecode {
    /// Linear Rec.709 pixels in display order.
    pub image: LinearImage,
    /// The EXIF orientation that was applied, as in
    /// [`crate::DecodedImage::orientation`].
    pub orientation: u8,
    /// What described the source pixels and therefore what conversion ran.
    pub source: SourceColour,
}

/// Decode a JPEG or PNG file into linear Rec.709 through its embedded profile,
/// or through sRGB when it has none. See [`decode_working_bytes`].
pub fn decode_working_file(path: impl AsRef<std::path::Path>) -> Result<WorkingDecode> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|e| ImageError::io(path, e))?;
    decode_working_bytes(&bytes, path)
}

/// Decode JPEG, PNG or TIFF bytes into the working space.
///
/// Pixels are read at their native depth (8 or 16 bits). With an embedded
/// profile they go through an ICC transform into linear Rec.709 and the result
/// carries [`SourceColour::Embedded`]. Without one they take the sRGB
/// transfer, exactly as [`LinearImage::from_srgb8`] and
/// [`LinearImage::from_srgb16`] do, and the result carries
/// [`SourceColour::AssumedSrgb`]. A profile that fails [`Profile::parse`] is
/// an [`ImageError::Colour`]; the pixels are not decoded under a guess.
///
/// Since increment 10 this runs through the still decoder contract
/// ([`crate::source::decode_source_bytes`], then
/// [`crate::source::EncodedRaster`]'s conversion). JPEG and PNG output is
/// bit-identical to the earlier direct path, which
/// `tests::contract_matches_the_earlier_working_decode` keeps as a reference.
/// Formats outside the contract's families (BMP, WebP and the rest that
/// feature unification can link) are now refused instead of decoded.
pub fn decode_working_bytes(bytes: &[u8], path: impl Into<PathBuf>) -> Result<WorkingDecode> {
    let source = crate::source::decode_source_bytes(bytes, path)?;
    let orientation = source.metadata.orientation;
    let colour = source
        .metadata
        .colour
        .source_colour()
        .cloned()
        .expect("the contract's raster families describe raster colour");
    let raster = source
        .raster()
        .expect("decode_source_bytes returns encoded rasters");
    Ok(WorkingDecode {
        image: raster.to_working_unleased()?,
        orientation,
        source: colour,
    })
}

/// The direct working decode before increment 10, kept verbatim as the
/// reference the contract is held to.
#[cfg(test)]
fn legacy_decode_working_bytes(bytes: &[u8], path: impl Into<PathBuf>) -> Result<WorkingDecode> {
    let path = path.into();
    let reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| ImageError::io(&path, e))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| ImageError::decode(&path, e))?;
    let icc = decoder
        .icc_profile()
        .map_err(|e| ImageError::decode(&path, e))?;
    let profile = icc
        .as_deref()
        .map(Profile::parse)
        .transpose()
        .map_err(|source| ImageError::Colour {
            path: path.clone(),
            source,
        })?;
    let orientation = decoder
        .orientation()
        .map_err(|e| ImageError::decode(&path, e))?;
    let mut dynimg =
        DynamicImage::from_decoder(decoder).map_err(|e| ImageError::decode(&path, e))?;
    dynimg.apply_orientation(orientation);
    let (width, height) = (dynimg.width(), dynimg.height());
    let colour_err = |source| ImageError::Colour {
        path: path.clone(),
        source,
    };
    let linear_err = |e: crate::LinearImageError| ImageError::Colour {
        path: path.clone(),
        source: ColourError::Transform {
            reason: e.to_string(),
        },
    };

    let Some(profile) = profile else {
        let image = if dynimg.color().bytes_per_pixel() / dynimg.color().channel_count() > 1 {
            LinearImage::from_srgb16(width, height, dynimg.to_rgba16().as_raw())
        } else {
            LinearImage::from_srgb8(width, height, dynimg.to_rgba8().as_raw())
        }
        .map_err(linear_err)?;
        return Ok(WorkingDecode {
            image,
            orientation: orientation.to_exif(),
            source: SourceColour::AssumedSrgb,
        });
    };

    let rgba = dynimg.to_rgba32f();
    let (pixels, _) = rgba.as_raw().as_chunks::<4>();
    let rgb: Vec<[f32; 3]> = pixels.iter().map(|p| [p[0], p[1], p[2]]).collect();
    let converted = Transform::to_working(&profile)
        .and_then(|t| t.convert_rgb(&rgb))
        .map_err(colour_err)?;
    let linear = converted
        .iter()
        .zip(pixels)
        .map(|(c, p)| [c[0], c[1], c[2], p[3].clamp(0.0, 1.0)])
        .collect();
    let image = LinearImage::from_linear_rgba(width, height, linear).map_err(linear_err)?;
    Ok(WorkingDecode {
        image,
        orientation: orientation.to_exif(),
        source: SourceColour::Embedded(profile.info().clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder};

    fn png(rgb: &[u8], w: u32, h: u32, icc: Option<&[u8]>) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut enc = PngEncoder::new(&mut buf);
        if let Some(icc) = icc {
            enc.set_icc_profile(icc.to_vec()).unwrap();
        }
        enc.write_image(rgb, w, h, ExtendedColorType::Rgb8).unwrap();
        buf
    }

    #[test]
    fn no_profile_falls_back_to_srgb_and_records_the_assumption() {
        let rgb = [10u8, 128, 250, 0, 64, 255];
        let decoded = decode_working_bytes(&png(&rgb, 2, 1, None), "untagged.png").unwrap();

        assert_eq!(decoded.source, SourceColour::AssumedSrgb);
        let rgba = [10u8, 128, 250, 255, 0, 64, 255, 255];
        let expected = LinearImage::from_srgb8(2, 1, &rgba).unwrap();
        assert_eq!(decoded.image, expected, "assumed sRGB is the sRGB transfer");
    }

    #[test]
    fn embedded_profile_is_converted_and_recorded() {
        let p3 = Profile::builtin(BuiltinProfile::DisplayP3);
        let bytes = png(&[255, 0, 0], 1, 1, Some(p3.icc_bytes()));
        let decoded = decode_working_bytes(&bytes, "p3.png").unwrap();

        assert_eq!(decoded.source, SourceColour::Embedded(p3.info().clone()));
        // P3 red is outside sRGB: in linear Rec.709 it has R above 1 and
        // negative G and B. Linear P3 red (1, 0, 0) maps to the first column
        // of the P3-to-Rec.709 matrix, (1.2249, -0.0421, -0.0196).
        let px = decoded.image.pixels()[0];
        for (got, want) in px[..3].iter().zip([1.2249f32, -0.0421, -0.0196]) {
            assert!((got - want).abs() < 2e-3, "got {px:?}");
        }
        assert_eq!(px[3], 1.0);
    }

    /// Linear Rec.709 into Display P3 and back over a 9x9x9 patch cube. With
    /// `extended_range` the matrix-shaper path evaluates the curves
    /// analytically in f32, so the stated tolerance is 1e-5 in linear light,
    /// about a fortieth of one 16-bit step. Measured worst: 3.6e-7.
    #[test]
    fn profile_round_trip_within_tolerance() {
        const TOLERANCE: f32 = 1e-5;
        let p3 = Profile::builtin(BuiltinProfile::DisplayP3);
        let to_p3 = Transform::from_working(p3).unwrap();
        let back = Transform::to_working(p3).unwrap();
        let mut patches = Vec::new();
        for r in 0..=8 {
            for g in 0..=8 {
                for b in 0..=8 {
                    patches.push([r as f32 / 8.0, g as f32 / 8.0, b as f32 / 8.0]);
                }
            }
        }
        let round = back
            .convert_rgb(&to_p3.convert_rgb(&patches).unwrap())
            .unwrap();
        let worst = patches
            .iter()
            .zip(&round)
            .flat_map(|(a, b)| (0..3).map(move |i| (a[i] - b[i]).abs()))
            .fold(0.0f32, f32::max);
        assert!(worst <= TOLERANCE, "worst round-trip error {worst}");
        println!("round trip via Display P3: worst error {worst:e} in linear light");
    }

    #[test]
    fn broken_or_unknown_profile_is_refused_with_a_clear_error() {
        let good = Profile::builtin(BuiltinProfile::Srgb).icc_bytes().to_vec();

        let garbage: Vec<u8> = (0..512).map(|i| (i % 251) as u8).collect();
        assert!(matches!(
            Profile::parse(&garbage),
            Err(ColourError::Malformed { .. })
        ));

        let truncated = &good[..good.len() / 2];
        assert!(Profile::parse(truncated).is_err(), "truncated must fail");

        let mut cmyk = good.clone();
        cmyk[16..20].copy_from_slice(b"CMYK");
        let err = Profile::parse(&cmyk).unwrap_err();
        assert!(matches!(err, ColourError::Unsupported { .. }), "{err}");
        assert!(err.to_string().contains("Cmyk"), "{err}");

        let mut link = good.clone();
        link[12..16].copy_from_slice(b"link");
        assert!(matches!(
            Profile::parse(&link),
            Err(ColourError::Unsupported { .. })
        ));

        // The decode path refuses rather than guessing sRGB.
        let err =
            decode_working_bytes(&png(&[1, 2, 3], 1, 1, Some(&garbage)), "bad.png").unwrap_err();
        assert!(matches!(err, ImageError::Colour { .. }), "{err}");
        assert!(err.to_string().contains("bad.png"), "{err}");
    }

    /// Increment 10 moved the working decode behind the decoder contract.
    /// The contract must give the earlier direct path's pixels bit for bit,
    /// with the same orientation and colour record, over every sample
    /// layout JPEG and PNG produce: 8 and 16 bits, grey, grey and alpha, RGB,
    /// RGBA, untagged and tagged.
    #[test]
    fn contract_matches_the_earlier_working_decode() {
        use image::codecs::jpeg::JpegEncoder;
        let p3 = Profile::builtin(BuiltinProfile::DisplayP3)
            .icc_bytes()
            .to_vec();
        let (w, h) = (37u32, 5u32);
        let n = (w * h) as usize;
        let ramp8 = |ch: usize| -> Vec<u8> { (0..n * ch).map(|i| (i * 7 % 256) as u8).collect() };
        let ramp16 = |ch: usize| -> Vec<u8> {
            (0..n * ch)
                .flat_map(|i| (((i * 2731) % 65536) as u16).to_be_bytes())
                .collect()
        };
        let encode = |data: &[u8], ty: ExtendedColorType, icc: Option<&[u8]>| -> Vec<u8> {
            let mut buf = Vec::new();
            let mut enc = PngEncoder::new(&mut buf);
            if let Some(icc) = icc {
                enc.set_icc_profile(icc.to_vec()).unwrap();
            }
            // PngEncoder takes 16-bit samples in native byte order.
            let native: Vec<u8> = if matches!(
                ty,
                ExtendedColorType::L16
                    | ExtendedColorType::La16
                    | ExtendedColorType::Rgb16
                    | ExtendedColorType::Rgba16
            ) {
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .flat_map(|b| u16::from_be_bytes(*b).to_ne_bytes())
                    .collect()
            } else {
                data.to_vec()
            };
            enc.write_image(&native, w, h, ty).unwrap();
            buf
        };
        let mut jpeg = Vec::new();
        JpegEncoder::new(&mut jpeg)
            .write_image(&ramp8(3), w, h, ExtendedColorType::Rgb8)
            .unwrap();
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("rgb8", encode(&ramp8(3), ExtendedColorType::Rgb8, None)),
            ("rgba8", encode(&ramp8(4), ExtendedColorType::Rgba8, None)),
            ("l8", encode(&ramp8(1), ExtendedColorType::L8, None)),
            ("la8", encode(&ramp8(2), ExtendedColorType::La8, None)),
            ("rgb16", encode(&ramp16(3), ExtendedColorType::Rgb16, None)),
            (
                "rgba16",
                encode(&ramp16(4), ExtendedColorType::Rgba16, None),
            ),
            ("l16", encode(&ramp16(1), ExtendedColorType::L16, None)),
            (
                "rgb8 p3",
                encode(&ramp8(3), ExtendedColorType::Rgb8, Some(&p3)),
            ),
            (
                "rgba16 p3",
                encode(&ramp16(4), ExtendedColorType::Rgba16, Some(&p3)),
            ),
            ("jpeg", jpeg),
        ];
        for (name, bytes) in cases {
            let old = legacy_decode_working_bytes(&bytes, name).unwrap();
            let new = decode_working_bytes(&bytes, name).unwrap();
            assert_eq!(new.source, old.source, "{name}: colour record");
            assert_eq!(new.orientation, old.orientation, "{name}: orientation");
            let bits = |img: &LinearImage| -> Vec<u32> {
                img.pixels().iter().flatten().map(|c| c.to_bits()).collect()
            };
            assert_eq!(
                (new.image.width(), new.image.height()),
                (old.image.width(), old.image.height()),
                "{name}: dimensions"
            );
            assert_eq!(bits(&new.image), bits(&old.image), "{name}: pixels differ");
        }
    }

    /// FNV-1a 64 of the built-in sRGB profile bytes.
    const SRGB_DIGEST: u64 = 0x2903_9e4f_9989_00c5;

    #[test]
    fn builtin_profiles_parse_and_are_stable() {
        for which in [
            BuiltinProfile::Srgb,
            BuiltinProfile::DisplayP3,
            BuiltinProfile::LinearRec709,
        ] {
            let p = Profile::builtin(which);
            let parsed = Profile::parse(p.icc_bytes()).unwrap();
            assert_eq!(parsed.info(), p.info());
            assert_eq!(p.icc_bytes(), Profile::builtin(which).icc_bytes());
            assert_eq!(p.icc_bytes()[24..36], BUILTIN_PROFILE_DATE, "no wall clock");
            assert_eq!(
                p.icc_bytes()[84..100],
                [0; 16],
                "no profile ID to invalidate"
            );
        }
        // Pinned across processes and builds: a change here changes every
        // exported file, so it must be deliberate.
        assert_eq!(
            Profile::builtin(BuiltinProfile::Srgb).info().digest,
            SRGB_DIGEST
        );
    }
}
