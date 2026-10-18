//! The non-destructive operation set, modelled as data with local bounds.
//!
//! The ratified design (sections 6 and 10) is explicit: edits are
//! non-destructive and live in sidecars, never in the pixels, and the
//! `.picasa.ini` writer in `grainfold-catalog` is the durability path. This
//! module holds the *data* half of that promise: every operation has a declared
//! local bound or typed structural validation and an identity value, plus the
//! parse/serialise logic for the compact text form a sidecar stores.
//!
//! Nothing here touches a pixel. `render` sends this data to pure kernels in
//! `grainfold-image`; keeping the operations as data means the same stack can
//! drive a full-resolution render, a thumbnail, or a preview sent to an AI
//! adapter, and can be undone by discarding the record rather than by inverse
//! maths.
//!
//! # Bounds
//!
//! Every scalar operation carries an inclusive `[min, max]` bound and an
//! `identity` value (the no-op). Bounds are *local*, meaning each operation
//! validates its own parameter without reference to the others, which is what
//! lets an AI proposal be bounds-checked one field at a time (design section 9)
//! and what keeps a hand edit from ever producing an un-renderable value.

use crate::error::{EditError, Result};

pub use grainfold_image::NeutralBalance;

/// Compute the Bradford LMS balance that makes an sRGB sample neutral. The UI
/// can call this pure function with the picked pixel, then store the returned
/// value as [`Op::NeutralBalance`].
pub fn neutral_balance_from_sample(sample: [u8; 3]) -> NeutralBalance {
    grainfold_image::neutral_balance_from_sample(sample)
}

/// The inclusive numeric bound and identity (no-op) value of a scalar op.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// Inclusive lower bound.
    pub min: f32,
    /// Inclusive upper bound.
    pub max: f32,
    /// The value that leaves the image unchanged.
    pub identity: f32,
}

impl Bounds {
    /// Return `value` if it is finite and within `[min, max]`, else an
    /// [`EditError::OutOfBounds`] naming `op`.
    pub fn check(&self, op: &'static str, value: f32) -> Result<f32> {
        if value.is_finite() && value >= self.min && value <= self.max {
            Ok(value)
        } else {
            Err(EditError::OutOfBounds {
                op,
                value,
                min: self.min,
                max: self.max,
            })
        }
    }

    /// Clamp `value` into `[min, max]`. Non-finite input collapses to identity,
    /// so a NaN from a bad proposal can never leave the clamp.
    pub fn clamp(&self, value: f32) -> f32 {
        if value.is_finite() {
            value.clamp(self.min, self.max)
        } else {
            self.identity
        }
    }
}

/// A crop rectangle in normalised image coordinates: `(x, y)` is the top-left
/// corner and `(w, h)` the size, all in `[0, 1]` relative to the *current*
/// image. Normalised rather than pixel so the crop is resolution independent
/// and survives into a thumbnail; Picasa itself stores `crop=rect64(...)` in
/// 16-bit normalised fixed point, which maps onto this exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropRect {
    /// Left edge, `[0, 1)`.
    pub x: f32,
    /// Top edge, `[0, 1)`.
    pub y: f32,
    /// Width, `(0, 1]`.
    pub w: f32,
    /// Height, `(0, 1]`.
    pub h: f32,
}

impl CropRect {
    /// The whole-image crop, the identity for the crop operation.
    pub const FULL: CropRect = CropRect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    /// Validate that the rectangle is finite, non-negative, has positive size,
    /// and lies within the unit square.
    pub fn validate(&self) -> Result<()> {
        let fields = [self.x, self.y, self.w, self.h];
        if !fields.iter().all(|v| v.is_finite()) {
            return Err(EditError::InvalidCrop("coordinate is not finite"));
        }
        if self.w <= 0.0 || self.h <= 0.0 {
            return Err(EditError::InvalidCrop("width and height must be positive"));
        }
        if self.x < 0.0 || self.y < 0.0 {
            return Err(EditError::InvalidCrop("origin must be non-negative"));
        }
        if self.x + self.w > 1.0 || self.y + self.h > 1.0 {
            return Err(EditError::InvalidCrop("rectangle extends past the image"));
        }
        Ok(())
    }

    /// Whether this crop is the whole image (the identity).
    pub fn is_full(&self) -> bool {
        *self == CropRect::FULL
    }
}

/// Fixed 90-degree rotation steps, counter-clockwise, matching Picasa's
/// `rotate=rotate(n)` where `n` is the number of clockwise quarter turns.
/// Orientation is a discrete choice, not a scalar, so it has no `Bounds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotate {
    /// No rotation.
    None,
    /// 90 degrees clockwise.
    Cw90,
    /// 180 degrees.
    Cw180,
    /// 270 degrees clockwise (90 counter-clockwise).
    Cw270,
}

/// Parameters for the user-colour duotone effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tint {
    color: [u8; 3],
    amount: f32,
}

impl Tint {
    /// Build a tint from an sRGB picker colour and blend amount in `[0, 1]`.
    pub fn new(color: [u8; 3], amount: f32) -> Result<Self> {
        OpKind::Tint.bounds().unwrap().check("tint", amount)?;
        Ok(Self { color, amount })
    }

    /// The selected sRGB colour.
    pub fn color(self) -> [u8; 3] {
        self.color
    }

    /// Duotone blend amount. Zero is neutral and one is the full effect.
    pub fn amount(self) -> f32 {
        self.amount
    }

    /// A byte-exact neutral tint for the supplied picker colour.
    pub fn identity(color: [u8; 3]) -> Self {
        Self { color, amount: 0.0 }
    }
}

/// Parameters for deterministic film grain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilmGrain {
    amount: f32,
    seed: u64,
}

impl FilmGrain {
    /// Build film grain with amount in `[0, 1]` and an explicit durable seed.
    pub fn new(amount: f32, seed: u64) -> Result<Self> {
        OpKind::FilmGrain
            .bounds()
            .unwrap()
            .check("filmgrain", amount)?;
        Ok(Self { amount, seed })
    }

    /// Grain strength. Zero is neutral and one is the strongest setting.
    pub fn amount(self) -> f32 {
        self.amount
    }

    /// Durable seed mixed with a photo fingerprint by the renderer.
    pub fn seed(self) -> u64 {
        self.seed
    }

    /// A byte-exact neutral grain operation for the supplied seed.
    pub fn identity(seed: u64) -> Self {
        Self { amount: 0.0, seed }
    }
}

impl Rotate {
    /// The number of clockwise quarter turns, `0..=3`, as Picasa stores it.
    pub fn quarter_turns(self) -> u8 {
        match self {
            Rotate::None => 0,
            Rotate::Cw90 => 1,
            Rotate::Cw180 => 2,
            Rotate::Cw270 => 3,
        }
    }

    /// Build from a quarter-turn count, taking it modulo 4 so any integer maps
    /// to a valid orientation (there is no out-of-bounds rotation).
    pub fn from_quarter_turns(n: i64) -> Rotate {
        match n.rem_euclid(4) {
            0 => Rotate::None,
            1 => Rotate::Cw90,
            2 => Rotate::Cw180,
            _ => Rotate::Cw270,
        }
    }
}

/// One non-destructive operation. Each variant carries its parameter; the
/// bounds live on the [`OpKind`] so they can be queried without an instance.
///
/// Geometry is followed by tone, colour, and effects in a stable canonical
/// order. Existing B&W, Warmify, and Saturation controls use `Saturation(0)`,
/// `WhiteBalance(40)`, and `Saturation(value)` respectively, so they share this
/// operation model without duplicate variants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    /// Fixed 90-degree orientation.
    Rotate(Rotate),
    /// Crop to a normalised rectangle.
    Crop(CropRect),
    /// Fine rotation in degrees to level a horizon, `[-45, 45]`.
    Straighten(f32),
    /// Exposure in stops, `[-5, 5]`, identity `0`.
    Exposure(f32),
    /// Contrast as a multiplier, `[0, 2]`, identity `1`.
    Contrast(f32),
    /// White-balance temperature shift, `[-100, 100]`, identity `0`
    /// (negative cools, positive warms).
    WhiteBalance(f32),
    /// Saturation as a multiplier, `[0, 2]`, identity `1`.
    Saturation(f32),
    /// Shadow and midtone lift, `[0, 1]`, identity `0`.
    FillLight(f32),
    /// Bright-end adjustment, `[-1, 1]`, identity `0`.
    Highlights(f32),
    /// Dark-end adjustment, `[-1, 1]`, identity `0`.
    Shadows(f32),
    /// Bradford CIE XYZ temperature shift, `[-1, 1]`, identity `0`.
    ColorTemperature(f32),
    /// Bradford LMS colour balance computed from a neutral sample.
    NeutralBalance(NeutralBalance),
    /// Radius-1 unsharp mask, amount `[0, 2]`, identity `0`.
    Sharpen(f32),
    /// Warm duotone blend, `[0, 1]`, identity `0`.
    Sepia(f32),
    /// User-colour duotone.
    Tint(Tint),
    /// Deterministic monochrome grain.
    FilmGrain(FilmGrain),
}

/// The kind of an [`Op`] without its value. Used to query bounds, the stable
/// serialisation key, and the identity, and to deduplicate a stack so that
/// setting the same operation twice replaces rather than stacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpKind {
    /// See [`Op::Rotate`].
    Rotate,
    /// See [`Op::Crop`].
    Crop,
    /// See [`Op::Straighten`].
    Straighten,
    /// See [`Op::Exposure`].
    Exposure,
    /// See [`Op::Contrast`].
    Contrast,
    /// See [`Op::WhiteBalance`].
    WhiteBalance,
    /// See [`Op::Saturation`].
    Saturation,
    /// See [`Op::FillLight`].
    FillLight,
    /// See [`Op::Highlights`].
    Highlights,
    /// See [`Op::Shadows`].
    Shadows,
    /// See [`Op::ColorTemperature`].
    ColorTemperature,
    /// See [`Op::NeutralBalance`].
    NeutralBalance,
    /// See [`Op::Sharpen`].
    Sharpen,
    /// See [`Op::Sepia`].
    Sepia,
    /// See [`Op::Tint`].
    Tint,
    /// See [`Op::FilmGrain`].
    FilmGrain,
}

impl OpKind {
    /// Every operation kind, in canonical pipeline order: geometry first
    /// (rotate, crop, straighten), then tone and colour. A deterministic order
    /// means a serialised stack is stable and two equal stacks compare equal.
    pub const ALL: [OpKind; 16] = [
        OpKind::Rotate,
        OpKind::Crop,
        OpKind::Straighten,
        OpKind::Exposure,
        OpKind::Contrast,
        OpKind::FillLight,
        OpKind::Highlights,
        OpKind::Shadows,
        OpKind::WhiteBalance,
        OpKind::ColorTemperature,
        OpKind::NeutralBalance,
        OpKind::Saturation,
        OpKind::Sharpen,
        OpKind::Sepia,
        OpKind::Tint,
        OpKind::FilmGrain,
    ];

    /// The stable lower-case key used in the sidecar serialisation. These are
    /// grainfold's own keys written under a grainfold section, not Picasa's, so
    /// they never collide with Picasa's `rotate`/`crop`/`filters` keys and a
    /// round-trip through the lossless writer is byte-exact.
    pub fn key(self) -> &'static str {
        match self {
            OpKind::Rotate => "rotate",
            OpKind::Crop => "crop",
            OpKind::Straighten => "straighten",
            OpKind::Exposure => "exposure",
            OpKind::Contrast => "contrast",
            OpKind::WhiteBalance => "whitebalance",
            OpKind::Saturation => "saturation",
            OpKind::FillLight => "filllight",
            OpKind::Highlights => "highlights",
            OpKind::Shadows => "shadows",
            OpKind::ColorTemperature => "colortemperature",
            OpKind::NeutralBalance => "neutralbalance",
            OpKind::Sharpen => "sharpen",
            OpKind::Sepia => "sepia",
            OpKind::Tint => "tint",
            OpKind::FilmGrain => "filmgrain",
        }
    }

    /// Parse a serialisation key back to a kind.
    pub fn from_key(key: &str) -> Option<OpKind> {
        OpKind::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The slider bounds for this kind, or `None` for operations whose values
    /// validate structurally. For tint and film grain this describes the
    /// `amount` member.
    pub fn bounds(self) -> Option<Bounds> {
        let b = |min, max, identity| Some(Bounds { min, max, identity });
        match self {
            OpKind::Rotate | OpKind::Crop | OpKind::NeutralBalance => None,
            OpKind::Straighten => b(-45.0, 45.0, 0.0),
            OpKind::Exposure => b(-5.0, 5.0, 0.0),
            OpKind::Contrast => b(0.0, 2.0, 1.0),
            OpKind::WhiteBalance => b(-100.0, 100.0, 0.0),
            OpKind::Saturation => b(0.0, 2.0, 1.0),
            OpKind::FillLight => b(0.0, 1.0, 0.0),
            OpKind::Highlights | OpKind::Shadows | OpKind::ColorTemperature => b(-1.0, 1.0, 0.0),
            OpKind::Sharpen => b(0.0, 2.0, 0.0),
            OpKind::Sepia | OpKind::Tint | OpKind::FilmGrain => b(0.0, 1.0, 0.0),
        }
    }

    /// The identity (no-op) value for a scalar kind.
    pub fn identity(self) -> Option<f32> {
        self.bounds().map(|b| b.identity)
    }
}

impl Op {
    /// The kind of this operation.
    pub fn kind(&self) -> OpKind {
        match self {
            Op::Rotate(_) => OpKind::Rotate,
            Op::Crop(_) => OpKind::Crop,
            Op::Straighten(_) => OpKind::Straighten,
            Op::Exposure(_) => OpKind::Exposure,
            Op::Contrast(_) => OpKind::Contrast,
            Op::WhiteBalance(_) => OpKind::WhiteBalance,
            Op::Saturation(_) => OpKind::Saturation,
            Op::FillLight(_) => OpKind::FillLight,
            Op::Highlights(_) => OpKind::Highlights,
            Op::Shadows(_) => OpKind::Shadows,
            Op::ColorTemperature(_) => OpKind::ColorTemperature,
            Op::NeutralBalance(_) => OpKind::NeutralBalance,
            Op::Sharpen(_) => OpKind::Sharpen,
            Op::Sepia(_) => OpKind::Sepia,
            Op::Tint(_) => OpKind::Tint,
            Op::FilmGrain(_) => OpKind::FilmGrain,
        }
    }

    /// Validate this operation against its local bounds, returning it unchanged
    /// on success. Scalar ops check their range; crop checks its geometry;
    /// rotate is always valid.
    pub fn validate(&self) -> Result<Op> {
        match self {
            Op::Rotate(_) => Ok(*self),
            Op::Crop(r) => {
                r.validate()?;
                Ok(*self)
            }
            Op::Straighten(v) => {
                OpKind::Straighten
                    .bounds()
                    .unwrap()
                    .check("straighten", *v)?;
                Ok(*self)
            }
            Op::Exposure(v) => {
                OpKind::Exposure.bounds().unwrap().check("exposure", *v)?;
                Ok(*self)
            }
            Op::Contrast(v) => {
                OpKind::Contrast.bounds().unwrap().check("contrast", *v)?;
                Ok(*self)
            }
            Op::WhiteBalance(v) => {
                OpKind::WhiteBalance
                    .bounds()
                    .unwrap()
                    .check("whitebalance", *v)?;
                Ok(*self)
            }
            Op::Saturation(v) => {
                OpKind::Saturation
                    .bounds()
                    .unwrap()
                    .check("saturation", *v)?;
                Ok(*self)
            }
            Op::FillLight(v) => validate_scalar(*self, OpKind::FillLight, "filllight", *v),
            Op::Highlights(v) => validate_scalar(*self, OpKind::Highlights, "highlights", *v),
            Op::Shadows(v) => validate_scalar(*self, OpKind::Shadows, "shadows", *v),
            Op::ColorTemperature(v) => {
                validate_scalar(*self, OpKind::ColorTemperature, "colortemperature", *v)
            }
            Op::NeutralBalance(v) => {
                for gain in [v.l, v.m, v.s] {
                    if !gain.is_finite() || !(0.25..=4.0).contains(&gain) {
                        return Err(EditError::OutOfBounds {
                            op: "neutralbalance",
                            value: gain,
                            min: 0.25,
                            max: 4.0,
                        });
                    }
                }
                Ok(*self)
            }
            Op::Sharpen(v) => validate_scalar(*self, OpKind::Sharpen, "sharpen", *v),
            Op::Sepia(v) => validate_scalar(*self, OpKind::Sepia, "sepia", *v),
            Op::Tint(v) => validate_scalar(*self, OpKind::Tint, "tint", v.amount),
            Op::FilmGrain(v) => validate_scalar(*self, OpKind::FilmGrain, "filmgrain", v.amount),
        }
    }

    /// Whether this operation is a no-op (equal to its identity). A stack drops
    /// identity ops before serialising so a reset edit leaves no sidecar key.
    pub fn is_identity(&self) -> bool {
        match self {
            Op::Rotate(r) => *r == Rotate::None,
            Op::Crop(r) => r.is_full(),
            Op::Straighten(v) => *v == 0.0,
            Op::Exposure(v) => *v == 0.0,
            Op::Contrast(v) => *v == 1.0,
            Op::WhiteBalance(v) => *v == 0.0,
            Op::Saturation(v) => *v == 1.0,
            Op::FillLight(v)
            | Op::Highlights(v)
            | Op::Shadows(v)
            | Op::ColorTemperature(v)
            | Op::Sharpen(v)
            | Op::Sepia(v) => *v == 0.0,
            Op::NeutralBalance(v) => v.is_identity(),
            Op::Tint(v) => v.amount == 0.0,
            Op::FilmGrain(v) => v.amount == 0.0,
        }
    }

    /// Serialise the operation's *value* to the compact text a sidecar stores.
    /// The key is [`OpKind::key`]; this is the value half.
    pub fn serialize_value(&self) -> String {
        match self {
            Op::Rotate(r) => format!("rotate({})", r.quarter_turns()),
            Op::Crop(c) => format!("rect({},{},{},{})", fmt(c.x), fmt(c.y), fmt(c.w), fmt(c.h)),
            Op::Straighten(v)
            | Op::Exposure(v)
            | Op::Contrast(v)
            | Op::WhiteBalance(v)
            | Op::Saturation(v)
            | Op::FillLight(v)
            | Op::Highlights(v)
            | Op::Shadows(v)
            | Op::ColorTemperature(v)
            | Op::Sharpen(v)
            | Op::Sepia(v) => fmt(*v),
            Op::NeutralBalance(v) => format!("balance({},{},{})", fmt(v.l), fmt(v.m), fmt(v.s)),
            Op::Tint(v) => format!(
                "tint({},{},{},{})",
                v.color[0],
                v.color[1],
                v.color[2],
                fmt(v.amount)
            ),
            Op::FilmGrain(v) => format!("grain({},{})", fmt(v.amount), v.seed),
        }
    }

    /// Parse an operation from its kind and serialised value, validating it.
    pub fn parse(kind: OpKind, value: &str) -> Result<Op> {
        let op = match kind {
            OpKind::Rotate => {
                let n = parse_wrapped(value, "rotate")
                    .ok_or_else(|| EditError::Parse(value.to_string()))?;
                let n: i64 = n
                    .trim()
                    .parse()
                    .map_err(|_| EditError::Parse(value.to_string()))?;
                Op::Rotate(Rotate::from_quarter_turns(n))
            }
            OpKind::Crop => {
                let inner = parse_wrapped(value, "rect")
                    .ok_or_else(|| EditError::Parse(value.to_string()))?;
                let parts: Vec<f32> = inner
                    .split(',')
                    .map(|p| p.trim().parse::<f32>())
                    .collect::<std::result::Result<_, _>>()
                    .map_err(|_| EditError::Parse(value.to_string()))?;
                if parts.len() != 4 {
                    return Err(EditError::Parse(value.to_string()));
                }
                Op::Crop(CropRect {
                    x: parts[0],
                    y: parts[1],
                    w: parts[2],
                    h: parts[3],
                })
            }
            OpKind::NeutralBalance => {
                let values = parse_float_list(value, "balance", 3)?;
                Op::NeutralBalance(NeutralBalance {
                    l: values[0],
                    m: values[1],
                    s: values[2],
                })
            }
            OpKind::Tint => {
                let inner = parse_wrapped(value, "tint")
                    .ok_or_else(|| EditError::Parse(value.to_string()))?;
                let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
                if parts.len() != 4 {
                    return Err(EditError::Parse(value.to_string()));
                }
                let color = [
                    parse_u8(parts[0], value)?,
                    parse_u8(parts[1], value)?,
                    parse_u8(parts[2], value)?,
                ];
                let amount = parts[3]
                    .parse::<f32>()
                    .map_err(|_| EditError::Parse(value.to_string()))?;
                Op::Tint(Tint { color, amount })
            }
            OpKind::FilmGrain => {
                let inner = parse_wrapped(value, "grain")
                    .ok_or_else(|| EditError::Parse(value.to_string()))?;
                let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
                if parts.len() != 2 {
                    return Err(EditError::Parse(value.to_string()));
                }
                let amount = parts[0]
                    .parse::<f32>()
                    .map_err(|_| EditError::Parse(value.to_string()))?;
                let seed = parts[1]
                    .parse::<u64>()
                    .map_err(|_| EditError::Parse(value.to_string()))?;
                Op::FilmGrain(FilmGrain { amount, seed })
            }
            scalar => {
                let v: f32 = value
                    .trim()
                    .parse()
                    .map_err(|_| EditError::Parse(value.to_string()))?;
                match scalar {
                    OpKind::Straighten => Op::Straighten(v),
                    OpKind::Exposure => Op::Exposure(v),
                    OpKind::Contrast => Op::Contrast(v),
                    OpKind::WhiteBalance => Op::WhiteBalance(v),
                    OpKind::Saturation => Op::Saturation(v),
                    OpKind::FillLight => Op::FillLight(v),
                    OpKind::Highlights => Op::Highlights(v),
                    OpKind::Shadows => Op::Shadows(v),
                    OpKind::ColorTemperature => Op::ColorTemperature(v),
                    OpKind::Sharpen => Op::Sharpen(v),
                    OpKind::Sepia => Op::Sepia(v),
                    OpKind::Rotate
                    | OpKind::Crop
                    | OpKind::NeutralBalance
                    | OpKind::Tint
                    | OpKind::FilmGrain => unreachable!("handled above"),
                }
            }
        };
        op.validate()
    }
}

fn validate_scalar(op: Op, kind: OpKind, name: &'static str, value: f32) -> Result<Op> {
    kind.bounds().unwrap().check(name, value)?;
    Ok(op)
}

fn parse_float_list(value: &str, name: &str, count: usize) -> Result<Vec<f32>> {
    let inner = parse_wrapped(value, name).ok_or_else(|| EditError::Parse(value.to_string()))?;
    let values = inner
        .split(',')
        .map(|part| part.trim().parse::<f32>())
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| EditError::Parse(value.to_string()))?;
    if values.len() != count {
        return Err(EditError::Parse(value.to_string()));
    }
    Ok(values)
}

fn parse_u8(part: &str, whole: &str) -> Result<u8> {
    part.parse::<u8>()
        .map_err(|_| EditError::Parse(whole.to_string()))
}

/// Format a float compactly without a trailing `.0` noise but keeping enough
/// precision for a normalised crop coordinate to round-trip.
fn fmt(v: f32) -> String {
    // {} on f32 already gives the shortest round-tripping representation.
    format!("{v}")
}

/// Pull the inner text out of `name(...)`, e.g. `rotate(1)` -> `1`.
fn parse_wrapped<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let value = value.trim();
    let prefix = format!("{name}(");
    value
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(')'))
}
