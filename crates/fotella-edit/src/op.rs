//! The non-destructive operation set, modelled as data with local bounds.
//!
//! The ratified design (sections 6 and 10) is explicit: edits are
//! non-destructive and live in sidecars, never in the pixels, and the
//! legacy sidecar writer in `fotella-catalog` is the durability path. This
//! module holds the *data* half of that promise: every operation has a declared
//! local bound or typed structural validation and an identity value, plus the
//! parse/serialise logic for the compact text form a sidecar stores.
//!
//! Nothing here touches a pixel. `render` sends this data to pure kernels in
//! `fotella-image`; keeping the operations as data means the same stack can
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

pub use fotella_image::{Band, NeutralBalance};

/// Maximum number of red-eye regions one [`RedEye`] operation can hold.
pub const MAX_RED_EYE_REGIONS: usize = fotella_image::RED_EYE_MAX_REGIONS;

/// Smallest allowed `white - black` for [`Levels`], in linear light. Rejects
/// degenerate stretches that would blow noise up to full range.
pub const MIN_LEVELS_SPAN: f32 = fotella_image::ops::MIN_LEVELS_SPAN;

/// Compute the Bradford LMS balance that makes an sRGB sample neutral. The UI
/// can call this pure function with the picked pixel, then store the returned
/// value as [`Op::NeutralBalance`].
pub fn neutral_balance_from_sample(sample: [u8; 3]) -> NeutralBalance {
    fotella_image::neutral_balance_from_sample(sample)
}

/// Picasa's Auto Color (see [`fotella_image::auto_color`]): analyse RGBA8
/// pixels and return the balance for a parity (render version 4 or 5) stack,
/// or `None` when Picasa's white estimate is neutral. Stored as
/// [`Op::NeutralBalance`].
pub fn auto_color(rgba: &[u8]) -> Option<NeutralBalance> {
    fotella_image::auto_color(rgba)
}

/// [`auto_color`] for a stack that renders with the parity kernels (`parity`)
/// or the version 1 to 3 Bradford kernel; see [`fotella_image::auto_color_with`].
pub fn auto_color_with(rgba: &[u8], parity: bool) -> Option<NeutralBalance> {
    fotella_image::auto_color_with(rgba, parity)
}

/// [`auto_color_with`] for an [`analysis_sample`](fotella_image::analysis_sample)
/// of a larger photo; `scale` is [`analysis_scale`] of the photo's size. See
/// [`fotella_image::auto_color_sampled`].
pub fn auto_color_sampled(rgba: &[u8], parity: bool, scale: f64) -> Option<NeutralBalance> {
    fotella_image::auto_color_sampled(rgba, parity, scale)
}

/// The one constructor of a stored Auto Color balance, used by the lightbox
/// button, I'm Feeling Lucky and batch Auto Color. Every new Auto Color edit
/// estimates the white with the render version 6 refinement
/// ([`fotella_image::auto_color_v6`]), whatever else the record holds; `parity`
/// only picks the kernel the gains are expressed for (the cone gains of
/// versions 4 and 5, or the Bradford gains of versions 1 to 3, which refine
/// the same white). The result is rounded to four decimals, the precision a
/// stored balance keeps, and is `None` when the photo needs no correction.
/// Nothing is stored about the estimator: the op carries the gains, and a saved
/// op renders from them alone, so a stored balance never re-estimates.
pub fn auto_color_balance(rgba: &[u8], parity: bool, scale: f64) -> Option<NeutralBalance> {
    let tidy = |v: f32| (v * 1e4).round() / 1e4;
    let found = if parity {
        fotella_image::auto_color_v6(rgba, scale)
    } else {
        let t = fotella_image::refine_trace(rgba, scale, &fotella_image::REFINE_V6)?;
        if t.refined {
            let level = |ratio: f64| (ratio * 128.0).round().clamp(0.0, 255.0) as u8;
            let b = fotella_image::neutral_balance_from_sample([
                level(t.white[0]),
                128,
                level(t.white[1]),
            ]);
            (tidy(b.l) != 1.0 || tidy(b.m) != 1.0 || tidy(b.s) != 1.0).then_some(b)
        } else {
            fotella_image::auto_color_sampled(rgba, false, scale)
        }
    }?;
    Some(NeutralBalance {
        l: tidy(found.l),
        m: tidy(found.m),
        s: tidy(found.s),
    })
}

/// Source pixels per pixel of the analysis sample of a `w` by `h` photo whose
/// RGBA buffer is `rgba_len` bytes (`1.0` when the length does not match).
pub fn analysis_scale(w: u32, h: u32, rgba_len: usize) -> f64 {
    fotella_image::analysis_scale(w, h, rgba_len)
}

/// The balance Picasa's neutral colour picker stores for a picked sample on a
/// parity (render version 4 or 5) stack; see
/// [`fotella_image::picasa_neutral_balance_from_sample`].
pub fn picasa_neutral_balance_from_sample(sample: [u8; 3]) -> NeutralBalance {
    fotella_image::picasa_neutral_balance_from_sample(sample)
}

/// Automatic red-eye for one photo's pixels: run the heuristic
/// [`fotella_image::detect_red_eyes`] and wrap what it finds in one full
/// strength [`Op::RedEye`], or return `None` when it finds nothing (so the
/// caller writes no edit). Regions are in the frame of `rgba`, which must be
/// the frame the manual tool draws in (after crop, rotate and flip). Batch
/// code calls this once per photo.
pub fn auto_redeye_for(rgba: &[u8], width: u32, height: u32) -> Option<Op> {
    let regions = fotella_image::detect_red_eyes(rgba, width, height);
    if regions.is_empty() {
        return None;
    }
    RedEye::new(1.0, &regions).ok().map(Op::RedEye)
}

/// Analyse RGBA8 pixels and return validated [`Levels`] for Auto Contrast, or
/// `None` when the photo already uses its range. See
/// [`fotella_image::auto_levels`].
pub fn auto_levels(rgba: &[u8]) -> Option<Levels> {
    let (black, white) = fotella_image::auto_levels(rgba)?;
    Levels::new(black, white).ok()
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
/// and survives into a thumbnail; the legacy app itself stores `crop=rect64(...)` in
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

/// Fixed 90-degree rotation steps, counter-clockwise, matching the legacy app's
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

/// A mirror of the turned photo, applied after [`Rotate`]: `h` swaps left and
/// right, `v` swaps top and bottom. Serialised as `flip=flipped(n)` where bit 1
/// of `n` is horizontal and bit 2 is vertical (the legacy app's `flipped=`
/// values: `flipped(1)` horizontal, `flipped(3)` both). Geometry only: the
/// frame keeps its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Flip {
    /// Mirror left to right.
    pub h: bool,
    /// Mirror top to bottom.
    pub v: bool,
}

impl Flip {
    /// No mirror.
    pub const NONE: Flip = Flip { h: false, v: false };

    /// The serialised bit set: 1 for horizontal, 2 for vertical.
    pub fn bits(self) -> u8 {
        u8::from(self.h) | (u8::from(self.v) << 1)
    }

    /// Build from the bit set, ignoring bits above 2.
    pub fn from_bits(n: i64) -> Flip {
        Flip {
            h: n & 1 != 0,
            v: n & 2 != 0,
        }
    }
}

/// Black and white points for a linear-light levels stretch (Auto Contrast).
/// Both are linear-light fractions, identity `(0, 1)`. Every channel uses the
/// same pair, so the stretch adds no colour cast.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    black: f32,
    white: f32,
}

impl Levels {
    /// The identity: nothing is stretched.
    pub const IDENTITY: Levels = Levels {
        black: 0.0,
        white: 1.0,
    };

    /// Build levels. Both values must be finite with `0 <= black < white <= 1`
    /// and `white - black >= 0.05`; anything else is rejected, never clamped.
    pub fn new(black: f32, white: f32) -> Result<Self> {
        let levels = Self { black, white };
        levels.check()?;
        Ok(levels)
    }

    fn check(&self) -> Result<()> {
        for v in [self.black, self.white] {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err(EditError::OutOfBounds {
                    op: "levels",
                    value: v,
                    min: 0.0,
                    max: 1.0,
                });
            }
        }
        let span = self.white - self.black;
        if span < MIN_LEVELS_SPAN {
            return Err(EditError::OutOfBounds {
                op: "levels",
                value: span,
                min: MIN_LEVELS_SPAN,
                max: 1.0,
            });
        }
        Ok(())
    }

    /// Linear-light black point.
    pub fn black(self) -> f32 {
        self.black
    }

    /// Linear-light white point.
    pub fn white(self) -> f32 {
        self.white
    }

    /// Whether this is the identity `(0, 1)`.
    pub fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }
}

/// Manual red-eye reduction: up to [`MAX_RED_EYE_REGIONS`] normalised
/// rectangles (the same `x, y, w, h` rules as [`CropRect`]) and one strength in
/// `[0, 1]`. Fixed-capacity storage keeps the op small and `Copy`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RedEye {
    strength: f32,
    regions: [[f32; 4]; MAX_RED_EYE_REGIONS],
    count: u8,
}

impl RedEye {
    /// An empty, neutral red-eye op at full strength.
    pub const EMPTY: RedEye = RedEye {
        strength: 1.0,
        regions: [[0.0; 4]; MAX_RED_EYE_REGIONS],
        count: 0,
    };

    /// Build from a strength and a region list. Rejects a strength outside
    /// `[0, 1]`, more than 8 regions, and any region that is not finite, has
    /// non-positive size, a negative origin, or extends past the unit square.
    pub fn new(strength: f32, regions: &[[f32; 4]]) -> Result<Self> {
        if regions.len() > MAX_RED_EYE_REGIONS {
            return Err(EditError::InvalidCrop("too many red-eye regions"));
        }
        let mut out = Self {
            strength,
            regions: [[0.0; 4]; MAX_RED_EYE_REGIONS],
            count: 0,
        };
        for region in regions {
            out.push_region(*region)?;
        }
        out.check()?;
        Ok(out)
    }

    fn check(&self) -> Result<()> {
        Bounds {
            min: 0.0,
            max: 1.0,
            identity: 0.0,
        }
        .check("redeye", self.strength)?;
        if self.count as usize > MAX_RED_EYE_REGIONS {
            return Err(EditError::InvalidCrop("too many red-eye regions"));
        }
        for region in self.regions() {
            CropRect {
                x: region[0],
                y: region[1],
                w: region[2],
                h: region[3],
            }
            .validate()?;
        }
        Ok(())
    }

    /// Append a validated region, rejecting it when full or malformed.
    pub fn push_region(&mut self, region: [f32; 4]) -> Result<()> {
        if self.count as usize >= MAX_RED_EYE_REGIONS {
            return Err(EditError::InvalidCrop("too many red-eye regions"));
        }
        CropRect {
            x: region[0],
            y: region[1],
            w: region[2],
            h: region[3],
        }
        .validate()?;
        self.regions[self.count as usize] = region;
        self.count += 1;
        Ok(())
    }

    /// The same op with one more validated region.
    pub fn with_region(mut self, region: [f32; 4]) -> Result<Self> {
        self.push_region(region)?;
        Ok(self)
    }

    /// The same regions with a new, validated strength.
    pub fn with_strength(self, strength: f32) -> Result<Self> {
        let out = Self { strength, ..self };
        out.check()?;
        Ok(out)
    }

    /// Correction strength. Zero is neutral.
    pub fn strength(self) -> f32 {
        self.strength
    }

    /// The stored regions as `[x, y, w, h]`.
    pub fn regions(&self) -> &[[f32; 4]] {
        &self.regions[..(self.count as usize).min(MAX_RED_EYE_REGIONS)]
    }

    /// Whether this op changes nothing: no regions, or zero strength.
    pub fn is_identity(self) -> bool {
        self.count == 0 || self.strength == 0.0
    }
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

/// Parameters for black and white through a coloured optical filter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilteredBw {
    color: [u8; 3],
    amount: f32,
}

impl FilteredBw {
    /// Build a filtered black and white from an sRGB filter colour and blend
    /// amount in `[0, 1]`.
    pub fn new(color: [u8; 3], amount: f32) -> Result<Self> {
        OpKind::FilteredBw
            .bounds()
            .unwrap()
            .check("filteredbw", amount)?;
        Ok(Self { color, amount })
    }

    /// The optical filter's sRGB colour.
    pub fn color(self) -> [u8; 3] {
        self.color
    }

    /// Blend amount. Zero is neutral and one is full black and white.
    pub fn amount(self) -> f32 {
        self.amount
    }

    /// A byte-exact neutral filtered black and white for the supplied colour.
    pub fn identity(color: [u8; 3]) -> Self {
        Self { color, amount: 0.0 }
    }
}

/// Parameters for focal black and white: colour inside a radial region,
/// monochrome outside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocalBw {
    amount: f32,
    size: f32,
    sharpness: f32,
    cx: f32,
    cy: f32,
}

impl FocalBw {
    /// A neutral focal black and white with a centred, medium-sized,
    /// medium-sharpness region. The UI starts from this shape.
    pub const DEFAULT: FocalBw = FocalBw {
        amount: 0.0,
        size: 0.3,
        sharpness: 0.5,
        cx: 0.5,
        cy: 0.5,
    };

    /// Build a focal black and white. Every parameter must be finite and in
    /// `[0, 1]`: `amount` is the monochrome strength, `size` the colour radius
    /// as a fraction of half the longer side, `sharpness` how hard the edge is,
    /// and `cx`/`cy` the region's centre as fractions of width and height.
    pub fn new(amount: f32, size: f32, sharpness: f32, cx: f32, cy: f32) -> Result<Self> {
        let bounds = OpKind::FocalBw.bounds().unwrap();
        for value in [amount, size, sharpness, cx, cy] {
            bounds.check("focalbw", value)?;
        }
        Ok(Self {
            amount,
            size,
            sharpness,
            cx,
            cy,
        })
    }

    /// Monochrome strength outside the region. Zero is neutral.
    pub fn amount(self) -> f32 {
        self.amount
    }

    /// Colour radius as a fraction of half the longer side.
    pub fn size(self) -> f32 {
        self.size
    }

    /// Edge hardness; one is the narrowest feather.
    pub fn sharpness(self) -> f32 {
        self.sharpness
    }

    /// Region centre as fractions of the image width and height.
    pub fn centre(self) -> [f32; 2] {
        [self.cx, self.cy]
    }

    /// A byte-exact neutral focal black and white keeping the supplied shape.
    pub fn identity(size: f32, sharpness: f32, cx: f32, cy: f32) -> Self {
        Self {
            amount: 0.0,
            size,
            sharpness,
            cx,
            cy,
        }
    }

    /// The same shape with a new, validated amount.
    pub fn with_amount(self, amount: f32) -> Result<Self> {
        Self::new(amount, self.size, self.sharpness, self.cx, self.cy)
    }
}

/// Parameters for the vignette: the frame edges pulled toward a colour.
///
/// `amount` is the strength at the corners (`[0, 1]`, zero is neutral), `size`
/// the distance from the centre where darkening starts, as a fraction of the
/// corner distance (`[0, 1]`; larger leaves more of the frame clear), and
/// `color` what the edges fade to (black by default). The mask is centred on
/// the frame. Picasa's `Vignette=1,35,1.4,0,00000000` is the default here
/// (see [`Vignette::DEFAULT`]); its second and third numbers are not decoded
/// further than the fall-off fitted in `fotella_image::vignette`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vignette {
    amount: f32,
    size: f32,
    color: [u8; 3],
}

impl Vignette {
    /// What one click on the Vignette tile applies: full strength, black,
    /// starting at the fitted Picasa radius.
    pub const DEFAULT: Vignette = Vignette {
        amount: 1.0,
        size: fotella_image::VIGNETTE_DEFAULT_SIZE,
        color: [0, 0, 0],
    };

    /// Build a vignette. `amount` and `size` must be finite and in `[0, 1]`.
    pub fn new(amount: f32, size: f32, color: [u8; 3]) -> Result<Self> {
        let bounds = OpKind::Vignette.bounds().unwrap();
        bounds.check("vignette", amount)?;
        bounds.check("vignette", size)?;
        Ok(Self {
            amount,
            size,
            color,
        })
    }

    /// Strength at the corners. Zero is neutral.
    pub fn amount(self) -> f32 {
        self.amount
    }

    /// Where the darkening starts, as a fraction of the corner distance.
    pub fn size(self) -> f32 {
        self.size
    }

    /// The colour the edges fade to.
    pub fn color(self) -> [u8; 3] {
        self.color
    }
}

/// Largest width, as a fraction of the longer side, a frame band or margin
/// may have.
pub const FRAME_MAX_WIDTH: f32 = 0.1;

/// Parameters of the four frame effects that carry widths and colours:
/// [`Op::Border`], [`Op::Polaroid`], [`Op::DropShadow`] and
/// [`Op::MuseumMatte`]. Every width is a fraction of the longer side, so a
/// frame scales with the resolution, and each effect keeps the output the same
/// size as the photo (see the constants for what each field means to each
/// effect).
///
/// Picasa's default lines are kept verbatim in the constants' documentation;
/// the meaning of most of their numbers is undecoded, so the widths here are
/// fotella's own choices. Colours are `00RRGGBB` read as red, green, blue
/// (an assumption; the symmetric defaults cannot tell). Parity with Picasa's
/// pixels is unverified.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    width: f32,
    inner: f32,
    angle: f32,
    color: [u8; 3],
    color2: [u8; 3],
}

impl Frame {
    /// `Border=1,20.000000,5.000000,0.000000,00000000,00ffffff,0.000000;`
    /// read as an outer band of 20, an inner band of 5, an outer colour black
    /// and an inner colour white. Border is an overlay: both bands are drawn
    /// over the photo's outer edge, the photo is not scaled, and the inner
    /// band lies inside the outer one. `width` is the outer band, `inner` the
    /// inner band, `color` the outer colour, `color2` the inner colour.
    pub const BORDER: Frame = Frame {
        width: 0.02,
        inner: 0.005,
        angle: 0.0,
        color: [0, 0, 0],
        color2: [255, 255, 255],
    };

    /// `Polaroid=1,5.000000,00e2e2e2;`. The photo is scaled down onto a card
    /// whose bottom margin is [`fotella_image::POLAROID_BOTTOM`] times its
    /// side margin, and the card sits on a background. `width` is the card's
    /// side and top margin, `inner` the background margin around the card,
    /// `color` the card (white) and `color2` the background (light grey). The
    /// card is not tilted.
    pub const POLAROID: Frame = Frame {
        width: 0.035,
        inner: 0.012,
        angle: 0.0,
        color: [255, 255, 255],
        color2: [226, 226, 226],
    };

    /// `DropShadow=1,4.000000,90.000000,10.000000,00000000,00ffffff,30.000000;`.
    /// The photo is scaled down onto a plain background with a soft shadow.
    /// `width` is the margin around the photo, `inner` how far the shadow is
    /// offset (and how soft its edge is), `angle` the direction the light
    /// comes from (90 degrees is straight above, so the shadow falls below),
    /// `color` the shadow and `color2` the background.
    pub const DROP_SHADOW: Frame = Frame {
        width: 0.05,
        inner: 0.012,
        angle: 90.0,
        color: [0, 0, 0],
        color2: [255, 255, 255],
    };

    /// `MuseumMatte=1,25.000000,40.000000,001a0e03,00f0eae4;`. The photo is
    /// scaled down inside a matte, inside a frame band at the edge of the
    /// canvas. `width` is the least matte between photo and frame, `inner` the
    /// frame band, `color` the matte (the first colour, dark brown) and
    /// `color2` the frame (the second, cream); which is which is a guess from
    /// the order of the line.
    pub const MUSEUM_MATTE: Frame = Frame {
        width: 0.06,
        inner: 0.012,
        angle: 0.0,
        color: [0x1a, 0x0e, 0x03],
        color2: [0xf0, 0xea, 0xe4],
    };

    /// Build a frame. `width` and `inner` must be finite and in
    /// `[0, FRAME_MAX_WIDTH]`, `angle` finite and in `[0, 360]`.
    pub fn new(
        width: f32,
        inner: f32,
        angle: f32,
        color: [u8; 3],
        color2: [u8; 3],
    ) -> Result<Self> {
        let frame = Self {
            width,
            inner,
            angle,
            color,
            color2,
        };
        frame.check("frame")?;
        Ok(frame)
    }

    fn check(&self, op: &'static str) -> Result<()> {
        let widths = Bounds {
            min: 0.0,
            max: FRAME_MAX_WIDTH,
            identity: 0.0,
        };
        widths.check(op, self.width)?;
        widths.check(op, self.inner)?;
        Bounds {
            min: 0.0,
            max: 360.0,
            identity: 0.0,
        }
        .check(op, self.angle)?;
        Ok(())
    }

    /// The main width, as a fraction of the longer side.
    pub fn width(self) -> f32 {
        self.width
    }

    /// The second width, as a fraction of the longer side.
    pub fn inner(self) -> f32 {
        self.inner
    }

    /// The light direction in degrees (drop shadow).
    pub fn angle(self) -> f32 {
        self.angle
    }

    /// The first colour.
    pub fn color(self) -> [u8; 3] {
        self.color
    }

    /// The second colour.
    pub fn color2(self) -> [u8; 3] {
        self.color2
    }

    /// This frame with another angle.
    pub fn with_angle(self, angle: f32) -> Result<Self> {
        Self::new(self.width, self.inner, angle, self.color, self.color2)
    }
}

/// Parameters for soft focus: a blur that fades out toward a sharp radial
/// region. Same shape as [`FocalBw`]. It is a whole-buffer neighbourhood op.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoftFocus {
    amount: f32,
    size: f32,
    sharpness: f32,
    cx: f32,
    cy: f32,
}

impl SoftFocus {
    /// A neutral soft focus with a centred, medium-sized, medium-sharpness
    /// sharp region. Same shape values as [`FocalBw::DEFAULT`].
    pub const DEFAULT: SoftFocus = SoftFocus {
        amount: 0.0,
        size: 0.3,
        sharpness: 0.5,
        cx: 0.5,
        cy: 0.5,
    };

    /// Build a soft focus. Every parameter must be finite and in `[0, 1]`.
    pub fn new(amount: f32, size: f32, sharpness: f32, cx: f32, cy: f32) -> Result<Self> {
        let bounds = OpKind::SoftFocus.bounds().unwrap();
        for value in [amount, size, sharpness, cx, cy] {
            bounds.check("softfocus", value)?;
        }
        Ok(Self {
            amount,
            size,
            sharpness,
            cx,
            cy,
        })
    }

    /// Blur strength outside the sharp region. Zero is neutral.
    pub fn amount(self) -> f32 {
        self.amount
    }

    /// Sharp-region radius as a fraction of half the longer side.
    pub fn size(self) -> f32 {
        self.size
    }

    /// Edge hardness; one is the narrowest feather.
    pub fn sharpness(self) -> f32 {
        self.sharpness
    }

    /// Region centre as fractions of the image width and height.
    pub fn centre(self) -> [f32; 2] {
        [self.cx, self.cy]
    }

    /// A byte-exact neutral soft focus keeping the supplied shape.
    pub fn identity(size: f32, sharpness: f32, cx: f32, cy: f32) -> Self {
        Self {
            amount: 0.0,
            size,
            sharpness,
            cx,
            cy,
        }
    }

    /// The same shape with a new, validated amount.
    pub fn with_amount(self, amount: f32) -> Result<Self> {
        Self::new(amount, self.size, self.sharpness, self.cx, self.cy)
    }
}

/// Parameters for glow: a bloom from the bright areas. It is a whole-buffer
/// neighbourhood op.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glow {
    intensity: f32,
    radius: f32,
}

impl Glow {
    /// A neutral glow with a medium radius. The UI starts from this shape.
    pub const DEFAULT: Glow = Glow {
        intensity: 0.0,
        radius: 0.35,
    };

    /// Build a glow. Both parameters must be finite and in `[0, 1]`.
    pub fn new(intensity: f32, radius: f32) -> Result<Self> {
        let bounds = OpKind::Glow.bounds().unwrap();
        for value in [intensity, radius] {
            bounds.check("glow", value)?;
        }
        Ok(Self { intensity, radius })
    }

    /// Bloom strength. Zero is neutral.
    pub fn intensity(self) -> f32 {
        self.intensity
    }

    /// Bloom spread.
    pub fn radius(self) -> f32 {
        self.radius
    }

    /// A byte-exact neutral glow keeping the supplied radius.
    pub fn identity(radius: f32) -> Self {
        Self {
            intensity: 0.0,
            radius,
        }
    }

    /// The same radius with a new, validated intensity.
    pub fn with_intensity(self, intensity: f32) -> Result<Self> {
        Self::new(intensity, self.radius)
    }
}

/// Parameters for a graduated tint: a coloured, darkened band fading out
/// down the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraduatedTint {
    color: [u8; 3],
    amount: f32,
    shade: f32,
    feather: f32,
    split: f32,
}

impl GraduatedTint {
    /// the legacy app's preset: its blue, off, half shade, a wide feather, split at
    /// mid-frame. The UI starts from this shape.
    pub const DEFAULT: GraduatedTint = GraduatedTint {
        color: [123, 180, 216],
        amount: 0.0,
        shade: 0.5,
        feather: 0.6,
        split: 0.5,
    };

    /// Build a graduated tint. `amount`, `shade`, `feather` and `split` must be
    /// finite and in `[0, 1]`; values are rejected, never clamped.
    pub fn new(color: [u8; 3], amount: f32, shade: f32, feather: f32, split: f32) -> Result<Self> {
        let bounds = OpKind::GraduatedTint.bounds().unwrap();
        for value in [amount, shade, feather, split] {
            bounds.check("graduatedtint", value)?;
        }
        Ok(Self {
            color,
            amount,
            shade,
            feather,
            split,
        })
    }

    /// Tint colour in sRGB.
    pub fn color(self) -> [u8; 3] {
        self.color
    }

    /// Strength. Zero is neutral.
    pub fn amount(self) -> f32 {
        self.amount
    }

    /// Darkening strength within the tinted region.
    pub fn shade(self) -> f32 {
        self.shade
    }

    /// Width of the fade, as a fraction of the image height.
    pub fn feather(self) -> f32 {
        self.feather
    }

    /// Fade midpoint as a fraction of the image height from the top.
    pub fn split(self) -> f32 {
        self.split
    }

    /// A byte-exact neutral graduated tint keeping the supplied shape.
    pub fn identity(color: [u8; 3], shade: f32, feather: f32, split: f32) -> Self {
        Self {
            color,
            amount: 0.0,
            shade,
            feather,
            split,
        }
    }

    /// The same shape with a new, validated amount.
    pub fn with_amount(self, amount: f32) -> Result<Self> {
        Self::new(self.color, amount, self.shade, self.feather, self.split)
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

/// Longest text string a [`TextBox`] holds, in UTF-8 bytes.
pub const MAX_TEXT_BYTES: usize = 1024;

/// Longest font family name a [`TextBox`] holds, in UTF-8 bytes.
pub const MAX_FONT_FAMILY_BYTES: usize = 128;

/// How the lines of a multi-line [`TextBox`] line up against each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    /// Lines share a left edge.
    Left,
    /// Lines share a centre.
    Center,
    /// Lines share a right edge.
    Right,
}

impl TextAlign {
    /// The stable word the sidecar stores.
    pub fn key(self) -> &'static str {
        match self {
            TextAlign::Left => "left",
            TextAlign::Center => "center",
            TextAlign::Right => "right",
        }
    }

    /// Parse the word [`key`](Self::key) writes.
    pub fn from_key(key: &str) -> Option<TextAlign> {
        [TextAlign::Left, TextAlign::Center, TextAlign::Right]
            .into_iter()
            .find(|a| a.key() == key)
    }
}

/// One box of text drawn over the finished photo.
///
/// Every field is something the edit screen authors: the string, the font
/// family, the box centre `(x, y)` as fractions of the image width and height,
/// the size in points, the clockwise rotation in radians about the centre, the
/// fill and outline colours as ARGB, the outline width as a fraction of the
/// font size, the numeric weight and the line alignment. A size of `pt` points
/// draws an em of `pt / 360` of the image's longer side, the same scale the
/// decoded legacy app record uses, so a preview and a full-size export agree.
///
/// The family is stored exactly as chosen. A family the host lacks falls back
/// at render time and is never rewritten here.
#[derive(Debug, Clone, PartialEq)]
pub struct TextBox {
    text: String,
    family: String,
    x: f32,
    y: f32,
    size: f32,
    rotation: f32,
    fill: u32,
    outline: u32,
    outline_width: f32,
    weight: u16,
    align: TextAlign,
}

impl TextBox {
    /// The family a new box starts with.
    pub const DEFAULT_FAMILY: &'static str = "Arial";
    /// The size in points a new box starts with.
    pub const DEFAULT_SIZE: f32 = 24.0;
    /// Inclusive size bounds in points.
    pub const SIZE_BOUNDS: Bounds = Bounds {
        min: 1.0,
        max: 400.0,
        identity: TextBox::DEFAULT_SIZE,
    };
    /// Inclusive bounds for the centre coordinates. A box may sit partly or
    /// wholly off the frame, as the legacy app allowed; the render clips it.
    pub const POSITION_BOUNDS: Bounds = Bounds {
        min: -2.0,
        max: 3.0,
        identity: 0.5,
    };
    /// Inclusive rotation bounds in radians, one turn either way.
    pub const ROTATION_BOUNDS: Bounds = Bounds {
        min: -std::f32::consts::TAU,
        max: std::f32::consts::TAU,
        identity: 0.0,
    };
    /// Inclusive outline width bounds, as a fraction of the font size.
    pub const OUTLINE_WIDTH_BOUNDS: Bounds = Bounds {
        min: 0.0,
        max: 0.25,
        identity: 0.0,
    };

    /// A centred box with the given string and family, white fill, black
    /// outline, regular weight and centred lines. The string may be empty
    /// (an empty box is the identity and is not stored); both strings must fit
    /// [`MAX_TEXT_BYTES`] and [`MAX_FONT_FAMILY_BYTES`], and the family must
    /// not be blank.
    pub fn new(text: &str, family: &str) -> Result<Self> {
        let out = Self {
            text: text.to_string(),
            family: family.to_string(),
            x: 0.5,
            y: 0.5,
            size: Self::DEFAULT_SIZE,
            rotation: 0.0,
            fill: 0xFFFF_FFFF,
            outline: 0xFF00_0000,
            outline_width: 0.06,
            weight: 400,
            align: TextAlign::Center,
        };
        out.check()?;
        Ok(out)
    }

    fn check(&self) -> Result<()> {
        if self.text.len() > MAX_TEXT_BYTES {
            return Err(EditError::InvalidText("text is too long"));
        }
        if self.family.len() > MAX_FONT_FAMILY_BYTES {
            return Err(EditError::InvalidText("font family is too long"));
        }
        if self.family.trim().is_empty() {
            return Err(EditError::InvalidText("font family is blank"));
        }
        Self::POSITION_BOUNDS.check("text", self.x)?;
        Self::POSITION_BOUNDS.check("text", self.y)?;
        Self::SIZE_BOUNDS.check("text", self.size)?;
        Self::ROTATION_BOUNDS.check("text", self.rotation)?;
        Self::OUTLINE_WIDTH_BOUNDS.check("text", self.outline_width)?;
        if !(100..=900).contains(&self.weight) {
            return Err(EditError::OutOfBounds {
                op: "text",
                value: f32::from(self.weight),
                min: 100.0,
                max: 900.0,
            });
        }
        Ok(())
    }

    fn checked(self) -> Result<Self> {
        self.check()?;
        Ok(self)
    }

    /// The same box with a new string.
    pub fn with_text(self, text: &str) -> Result<Self> {
        Self {
            text: text.to_string(),
            ..self
        }
        .checked()
    }

    /// The same box with a new font family.
    pub fn with_family(self, family: &str) -> Result<Self> {
        Self {
            family: family.to_string(),
            ..self
        }
        .checked()
    }

    /// The same box centred at `(x, y)`, fractions of width and height.
    pub fn with_position(self, x: f32, y: f32) -> Result<Self> {
        Self { x, y, ..self }.checked()
    }

    /// The same box at a new size in points.
    pub fn with_size(self, size: f32) -> Result<Self> {
        Self { size, ..self }.checked()
    }

    /// The same box turned to `rotation` radians, clockwise.
    pub fn with_rotation(self, rotation: f32) -> Result<Self> {
        Self { rotation, ..self }.checked()
    }

    /// The same box with a new ARGB fill.
    pub fn with_fill(self, fill: u32) -> Result<Self> {
        Self { fill, ..self }.checked()
    }

    /// The same box with a new ARGB outline colour.
    pub fn with_outline(self, outline: u32) -> Result<Self> {
        Self { outline, ..self }.checked()
    }

    /// The same box with a new outline width, a fraction of the font size.
    pub fn with_outline_width(self, outline_width: f32) -> Result<Self> {
        Self {
            outline_width,
            ..self
        }
        .checked()
    }

    /// The same box at a new numeric weight, `100..=900`.
    pub fn with_weight(self, weight: u16) -> Result<Self> {
        Self { weight, ..self }.checked()
    }

    /// The same box with a new line alignment.
    pub fn with_align(self, align: TextAlign) -> Result<Self> {
        Self { align, ..self }.checked()
    }

    /// The string drawn.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The font family as chosen, never the render-time substitute.
    pub fn family(&self) -> &str {
        &self.family
    }

    /// Box centre as fractions of the image width and height.
    pub fn position(&self) -> [f32; 2] {
        [self.x, self.y]
    }

    /// Size in points.
    pub fn size(&self) -> f32 {
        self.size
    }

    /// Clockwise rotation in radians.
    pub fn rotation(&self) -> f32 {
        self.rotation
    }

    /// Fill colour, ARGB.
    pub fn fill(&self) -> u32 {
        self.fill
    }

    /// Outline colour, ARGB.
    pub fn outline(&self) -> u32 {
        self.outline
    }

    /// Outline width as a fraction of the font size. Zero draws no outline.
    pub fn outline_width(&self) -> f32 {
        self.outline_width
    }

    /// Numeric font weight, `100..=900`.
    pub fn weight(&self) -> u16 {
        self.weight
    }

    /// Line alignment.
    pub fn align(&self) -> TextAlign {
        self.align
    }

    /// Whether the box draws nothing because its string is empty.
    pub fn is_identity(&self) -> bool {
        self.text.is_empty()
    }

    /// Decode the legacy app's legacy `text=` value, the part after `text=`, into a
    /// box. A one-way courtesy read: Fotella never writes this record.
    ///
    /// The value is `1;<len>;<strlen>;<string>;<family>;<x>,<y>,<size>,<rot>;
    /// v1,<fill>,<outline>,...,<weight>,...;;`. The string is read by its byte
    /// length, so a `;` inside it does not split it. `size` is points over 360
    /// and the colours are ARGB in decimal. Fields Fotella cannot interpret are
    /// skipped. Returns `None` for anything that does not have this shape.
    pub fn from_legacy_record(value: &str) -> Option<TextBox> {
        let rest = value.trim().strip_prefix("1;")?;
        let (_, rest) = rest.split_once(';')?;
        let (strlen, rest) = rest.split_once(';')?;
        let strlen: usize = strlen.trim().parse().ok()?;
        let text = rest.get(..strlen)?;
        let rest = rest.get(strlen..)?.strip_prefix(';')?;
        let (family, rest) = rest.split_once(';')?;
        let (geometry, rest) = rest.split_once(';')?;
        let geometry = geometry
            .split(',')
            .map(|p| p.trim().parse::<f32>().ok())
            .collect::<Option<Vec<_>>>()?;
        let [x, y, size, rotation] = geometry[..] else {
            return None;
        };
        let style = rest.split(';').next()?;
        let style: Vec<&str> = style.split(',').map(str::trim).collect();
        if style.first() != Some(&"v1") || style.len() < 8 {
            return None;
        }
        let fill = style[1].parse::<u32>().ok()?;
        let outline = style[2].parse::<u32>().ok()?;
        let weight = style[7].parse::<u16>().ok()?;
        TextBox::new(text, family)
            .and_then(|b| b.with_position(x, y))
            .and_then(|b| b.with_size(size * 360.0))
            .and_then(|b| b.with_rotation(rotation))
            .and_then(|b| b.with_fill(fill))
            .and_then(|b| b.with_outline(outline))
            .and_then(|b| b.with_weight(weight.clamp(100, 900)))
            .and_then(|b| b.with_align(TextAlign::Left))
            .ok()
    }

    fn serialize(&self) -> String {
        format!(
            "text({},{},{},{},{},{},{:08x},{:08x},{},{},{})",
            escape(&self.text),
            escape(&self.family),
            fmt(self.x),
            fmt(self.y),
            fmt(self.size),
            fmt(self.rotation),
            self.fill,
            self.outline,
            fmt(self.outline_width),
            self.weight,
            self.align.key()
        )
    }

    fn parse(value: &str) -> Result<TextBox> {
        let bad = || EditError::Parse(value.to_string());
        let inner = parse_wrapped(value, "text").ok_or_else(bad)?;
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 11 {
            return Err(bad());
        }
        let float = |p: &str| p.parse::<f32>().map_err(|_| bad());
        let argb = |p: &str| {
            if p.len() == 8 && p.bytes().all(|b| b.is_ascii_hexdigit()) {
                u32::from_str_radix(p, 16).map_err(|_| bad())
            } else {
                Err(bad())
            }
        };
        Ok(TextBox {
            text: unescape(parts[0]).ok_or_else(bad)?,
            family: unescape(parts[1]).ok_or_else(bad)?,
            x: float(parts[2])?,
            y: float(parts[3])?,
            size: float(parts[4])?,
            rotation: float(parts[5])?,
            fill: argb(parts[6])?,
            outline: argb(parts[7])?,
            outline_width: float(parts[8])?,
            weight: parts[9].parse::<u16>().map_err(|_| bad())?,
            align: TextAlign::from_key(parts[10]).ok_or_else(bad)?,
        })
    }
}

/// Percent-encode a string so it holds only ASCII letters, digits, `.`, `_`
/// and `-`. Everything the sidecar grammar reserves (`,` between fields, `)`
/// closing the value, `:` in the undo journal, line breaks in the INI file,
/// spaces the field parser trims) is encoded, as is any non-ASCII byte, so a
/// stored string survives every layer byte for byte.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Reverse [`escape`]. `None` for a malformed escape or non-UTF-8 result.
fn unescape(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Longest list of patches one [`RetouchStack`] holds.
///
/// Capped at 64 because the undo journal is quadratic in patch count: each
/// journal entry stores the whole list before an edit and the whole list after
/// it, so n adds leave about `n * (n + 1)` patch records in the sidecar. At 64
/// that is about 200 KB with the edit screen's 4-place coordinates and under
/// 300 KB at full precision; past 64 spots a photo is no longer spot healing.
pub const MAX_RETOUCH_PATCHES: usize = 64;

/// The render contract new retouch records are written under, written as the
/// first field of the record. Version 1 copies the source disc as it is,
/// interpolating and blending in linear light over the RGBA8 buffer. Version 2
/// first shifts the copy, per channel in linear light, so its mean over the
/// target disc equals the mean of the ring of pixels just outside the disc, then
/// blends as version 1 does. A change to that maths that would alter an
/// existing photo's render must write a new version, and a reader refuses a
/// version it does not know rather than render it with the wrong maths.
pub const RETOUCH_RENDER_VERSION: u32 = 2;

/// The oldest retouch record version a reader still renders, as written.
pub const RETOUCH_MIN_RENDER_VERSION: u32 = 1;

/// One clone-heal patch: copy a disc of the photo from `source` to `target`,
/// feathered into what is already there.
///
/// Both points are fractions of the width and height of the ORIGINAL frame,
/// the decoded, EXIF-oriented photo before any rotate, crop or straighten, so
/// a patch stays on its blemish when an earlier geometry edit changes later.
/// The renderer maps them into the current frame (see
/// [`FrameMap`](crate::render::FrameMap)). `radius` is a fraction of half the
/// original frame's longer side, so a patch stays round on a non-square photo
/// and is the same size in pixels after any crop. `feather` is the soft edge
/// as a fraction of the radius and `opacity` how fully the source replaces the
/// target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Patch {
    target: [f32; 2],
    source: [f32; 2],
    radius: f32,
    feather: f32,
    opacity: f32,
}

impl Patch {
    /// Inclusive bounds for each coordinate. A disc may sit partly or wholly
    /// off the frame; the render clips the target and gives the missing source
    /// no coverage.
    pub const POSITION_BOUNDS: Bounds = Bounds {
        min: -0.5,
        max: 1.5,
        identity: 0.5,
    };
    /// Inclusive radius bounds, a fraction of half the longer side.
    pub const RADIUS_BOUNDS: Bounds = Bounds {
        min: 0.002,
        max: 0.5,
        identity: 0.05,
    };
    /// Inclusive feather bounds, a fraction of the radius. The floor is not
    /// zero: a zero feather would put both smoothstep edges on the radius and
    /// divide by zero.
    pub const FEATHER_BOUNDS: Bounds = Bounds {
        min: fotella_image::RETOUCH_MIN_FEATHER,
        max: 1.0,
        identity: 0.5,
    };
    /// Inclusive opacity bounds.
    pub const OPACITY_BOUNDS: Bounds = Bounds {
        min: 0.0,
        max: 1.0,
        identity: 1.0,
    };

    /// Build a patch. Every field must be finite and inside its bounds; a value
    /// outside them is rejected, never clamped.
    pub fn new(
        target: [f32; 2],
        source: [f32; 2],
        radius: f32,
        feather: f32,
        opacity: f32,
    ) -> Result<Self> {
        let out = Self {
            target,
            source,
            radius,
            feather,
            opacity,
        };
        out.check()?;
        Ok(out)
    }

    fn check(&self) -> Result<()> {
        for v in self.target.iter().chain(&self.source) {
            Self::POSITION_BOUNDS.check("retouch", *v)?;
        }
        Self::RADIUS_BOUNDS.check("retouch", self.radius)?;
        Self::FEATHER_BOUNDS.check("retouch", self.feather)?;
        Self::OPACITY_BOUNDS.check("retouch", self.opacity)?;
        Ok(())
    }

    /// Centre of the healed disc, fractions of the original frame.
    pub fn target(&self) -> [f32; 2] {
        self.target
    }

    /// Centre of the sampled disc, fractions of the original frame.
    pub fn source(&self) -> [f32; 2] {
        self.source
    }

    /// Radius, a fraction of half the original frame's longer side.
    pub fn radius(&self) -> f32 {
        self.radius
    }

    /// Soft edge, a fraction of the radius.
    pub fn feather(&self) -> f32 {
        self.feather
    }

    /// How fully the source replaces the target, `[0, 1]`.
    pub fn opacity(&self) -> f32 {
        self.opacity
    }
}

/// The ordered patches on one photo, carried behind the one
/// [`OpKind::Retouch`] slot the stack allows, as [`RedEye`] carries its
/// regions. Order is application order: each patch samples the photo with
/// every earlier patch already applied, so a later patch can clone over an
/// earlier one. An empty list is the identity and is never stored.
///
/// Adding or removing a patch is one [`EditStack::set`](crate::EditStack::set)
/// of the next whole list, so each is one undo step.
///
/// The list carries the [`RETOUCH_RENDER_VERSION`] its record was written under
/// and renders under it: a list read from a version 1 record keeps rendering
/// as version 1 (patches added to it included), so an existing photo never
/// changes. Every list built here starts at the current version.
#[derive(Debug, Clone, PartialEq)]
pub struct RetouchStack {
    patches: Vec<Patch>,
    version: u32,
}

impl Default for RetouchStack {
    fn default() -> Self {
        Self {
            patches: Vec::new(),
            version: RETOUCH_RENDER_VERSION,
        }
    }
}

impl RetouchStack {
    /// An empty list, the identity.
    pub fn new() -> Self {
        Self::default()
    }

    /// Build from patches in application order. More than
    /// [`MAX_RETOUCH_PATCHES`] is rejected.
    pub fn from_patches(patches: Vec<Patch>) -> Result<Self> {
        let out = Self {
            patches,
            version: RETOUCH_RENDER_VERSION,
        };
        out.check()?;
        Ok(out)
    }

    /// The same list rendering under `version`, which must be one of
    /// [`RETOUCH_MIN_RENDER_VERSION`]..=[`RETOUCH_RENDER_VERSION`]. This is how
    /// a version 1 list is built.
    pub fn with_render_version(mut self, version: u32) -> Result<Self> {
        if !(RETOUCH_MIN_RENDER_VERSION..=RETOUCH_RENDER_VERSION).contains(&version) {
            return Err(EditError::InvalidRetouch("unknown retouch render version"));
        }
        self.version = version;
        Ok(self)
    }

    /// The render version this list was written under and renders with.
    pub fn render_version(&self) -> u32 {
        self.version
    }

    /// Whether this list renders with the target-adapted copy (version 2 on).
    pub fn adapts(&self) -> bool {
        self.version >= 2
    }

    fn check(&self) -> Result<()> {
        if self.patches.len() > MAX_RETOUCH_PATCHES {
            return Err(EditError::InvalidRetouch("too many retouch patches"));
        }
        for patch in &self.patches {
            patch.check()?;
        }
        Ok(())
    }

    /// Append a patch, rejecting it when the list is full.
    pub fn push(&mut self, patch: Patch) -> Result<()> {
        if self.patches.len() >= MAX_RETOUCH_PATCHES {
            return Err(EditError::InvalidRetouch("too many retouch patches"));
        }
        patch.check()?;
        self.patches.push(patch);
        Ok(())
    }

    /// The same list with one more patch at the end.
    pub fn with_patch(mut self, patch: Patch) -> Result<Self> {
        self.push(patch)?;
        Ok(self)
    }

    /// Remove and return the patch at `index`, or `None` past the end. The
    /// patches after it move up one and now sample without it.
    pub fn remove(&mut self, index: usize) -> Option<Patch> {
        (index < self.patches.len()).then(|| self.patches.remove(index))
    }

    /// The same list without the patch at `index`.
    pub fn without(mut self, index: usize) -> Self {
        self.remove(index);
        self
    }

    /// The patches in application order.
    pub fn patches(&self) -> &[Patch] {
        &self.patches
    }

    /// Number of patches.
    pub fn len(&self) -> usize {
        self.patches.len()
    }

    /// Whether there are no patches.
    pub fn is_empty(&self) -> bool {
        self.patches.is_empty()
    }

    /// Whether this changes nothing: no patches.
    pub fn is_identity(&self) -> bool {
        self.patches.is_empty()
    }

    /// `retouch(<version>;<patch>;<patch>...)`, each patch
    /// `tx,ty,sx,sy,radius,feather,opacity`.
    fn serialize(&self) -> String {
        let mut text = format!("retouch({}", self.version);
        for p in &self.patches {
            text.push_str(&format!(
                ";{},{},{},{},{},{},{}",
                fmt(p.target[0]),
                fmt(p.target[1]),
                fmt(p.source[0]),
                fmt(p.source[1]),
                fmt(p.radius),
                fmt(p.feather),
                fmt(p.opacity)
            ));
        }
        text.push(')');
        text
    }

    /// Parse [`serialize`](Self::serialize)'s form. Strict: an unknown render
    /// version, a patch without exactly seven numbers, a value out of bounds
    /// or more than [`MAX_RETOUCH_PATCHES`] patches is an error. The patch
    /// count is checked before anything is allocated for it.
    fn parse(value: &str) -> Result<Self> {
        let bad = || EditError::Parse(value.to_string());
        let inner = parse_wrapped(value, "retouch").ok_or_else(bad)?;
        if inner.split(';').count() > MAX_RETOUCH_PATCHES + 1 {
            return Err(bad());
        }
        let mut groups = inner.split(';');
        let version = groups
            .next()
            .ok_or_else(bad)?
            .trim()
            .parse::<u32>()
            .map_err(|_| bad())?;
        if !(RETOUCH_MIN_RENDER_VERSION..=RETOUCH_RENDER_VERSION).contains(&version) {
            return Err(bad());
        }
        let mut patches = Vec::new();
        for group in groups {
            let f = group
                .split(',')
                .map(|p| p.trim().parse::<f32>())
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|_| bad())?;
            let [tx, ty, sx, sy, radius, feather, opacity] = f[..] else {
                return Err(bad());
            };
            patches.push(Patch::new([tx, ty], [sx, sy], radius, feather, opacity)?);
        }
        Self::from_patches(patches)?.with_render_version(version)
    }
}

impl Rotate {
    /// The number of clockwise quarter turns, `0..=3`, as the legacy app stores it.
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
/// Geometry is followed by red eye and levels, then tone, colour, and effects in a stable canonical
/// order. Existing B&W, Warmify, and Saturation controls use `Saturation(0)`,
/// `WhiteBalance(40)`, and `Saturation(value)` respectively, so they share this
/// operation model without duplicate variants. [`Op::FilteredBw`] is separate:
/// it is a linear-light kernel with its own filter colour, not a `Saturation`
/// preset. [`Op::FocalBw`] and [`Op::GraduatedTint`] are spatial: their mask depends on position in the whole
/// image, so it is rendered with a [`Band`] saying where the buffer sits.
/// [`Op::SoftFocus`] and [`Op::Glow`] are neither pixel-local nor positional
/// bands: they blur across neighbouring rows, so they run as a whole-buffer
/// stage after Tint and before film grain, and callers must not band them.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    /// Fixed 90-degree orientation.
    Rotate(Rotate),
    /// Mirror the turned photo horizontally and/or vertically.
    Flip(Flip),
    /// Crop to a normalised rectangle.
    Crop(CropRect),
    /// Fine rotation in degrees to level a horizon, `[-45, 45]`.
    Straighten(f32),
    /// Manual red-eye reduction over up to eight regions.
    RedEye(RedEye),
    /// Clone-heal patches, in order. A whole-buffer op: a patch reads a
    /// source disc that can sit in another row band, so never band it.
    Retouch(RetouchStack),
    /// Linear-light black and white points (Auto Contrast).
    Levels(Levels),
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
    /// Black and white through a coloured filter, linear-light Rec.709.
    FilteredBw(FilteredBw),
    /// Colour inside a radial region, linear-light Rec.709 monochrome outside.
    FocalBw(FocalBw),
    /// Coloured, darkened band fading down the frame, linear light.
    GraduatedTint(GraduatedTint),
    /// Warm duotone blend, `[0, 1]`, identity `0`.
    Sepia(f32),
    /// Picasa's warm tone: a per-channel gain and offset on the encoded colour,
    /// blended in linear light. `[0, 1]`, identity `0`; the tile applies `1`.
    Warmify(f32),
    /// User-colour duotone.
    Tint(Tint),
    /// Invert Colors: the encoded channels move toward their mirror by this
    /// amount, `[0, 1]`, identity `0`; the tile applies `1`, exactly `255 - v`.
    Invert(f32),
    /// Posterize to this many levels per channel, `[2, 255]`, or `0` for off
    /// (the identity); the tile applies 8.
    Posterize(u8),
    /// Pixelate into square cells whose side is this fraction of the longer
    /// side, `[0, 1]`, identity `0`; the tile applies `0.02`. A whole-buffer
    /// neighbourhood op: never render it in row bands.
    Pixelate(f32),
    /// Blur that fades out toward a sharp radial region. A whole-buffer
    /// neighbourhood op: never render it in row bands.
    SoftFocus(SoftFocus),
    /// Bloom from the bright areas. A whole-buffer neighbourhood op: never
    /// render it in row bands.
    Glow(Glow),
    /// Edges pulled toward a colour, centred on the frame. Spatial: rendered
    /// with a [`Band`] saying where the buffer sits.
    Vignette(Vignette),
    /// Deterministic monochrome grain.
    FilmGrain(FilmGrain),
    /// Border: two coloured bands over the photo's outer edge, the size kept.
    /// Positional, so it may be rendered in row bands. Identity: both bands
    /// zero.
    Border(Frame),
    /// Polaroid: the photo scaled down onto a card with a thicker bottom
    /// margin, the size kept. A whole-buffer op: never render it in row bands.
    /// Identity: both widths zero.
    Polaroid(Frame),
    /// Drop Shadow: the photo scaled down onto a background with a soft
    /// shadow, the size kept. A whole-buffer op. Identity: width zero.
    DropShadow(Frame),
    /// Museum Matte: the photo scaled down inside a matte and a frame band,
    /// the size kept. A whole-buffer op. Identity: both widths zero.
    MuseumMatte(Frame),
    /// Cinemascope: black letterbox bars to a 2.35:1 picture, the size kept.
    /// The value is the share of the full bar height drawn, `[0, 1]`,
    /// identity `0`; the tile applies `1`. A photo already wider than 2.35:1
    /// gets no bars. Positional, so it may be rendered in row bands.
    Cinemascope(f32),
    /// Infrared Film: a false-colour infrared look. Foliage greens go bright, sky
    /// blues go dark. `[0, 1]`, identity `0`; the tile applies `1`.
    Infrared(f32),
    /// Heat Map: the luminance mapped onto a thermal gradient, blue through cyan,
    /// green and yellow to red. `[0, 1]`, identity `0`; the tile applies `1`.
    HeatMap(f32),
    /// Duo-Tone: the luminance mapped between dark `004488` and light `ffff00`.
    /// `[0, 1]`, identity `0`; the tile applies `1`.
    DuoTone(f32),
    /// Pencil Sketch: a grey edge sketch, a colour dodge of the grey by its
    /// blurred inverse. `[0, 1]`, identity `0`; the tile applies `1`. A
    /// whole-buffer neighbourhood op: never render it in row bands.
    PencilSketch(f32),
    /// Neon: red glowing edges on black. `[0, 1]`, identity `0`; the tile
    /// applies `1`. A whole-buffer neighbourhood op: never render it in row
    /// bands.
    Neon(f32),
    /// Comic Book: posterised colour with dark edge outlines. `[0, 1]`, identity
    /// `0`; the tile applies `1`. A whole-buffer neighbourhood op: never render
    /// it in row bands.
    ComicBook(f32),
    /// Lomo-ish: raised contrast and saturation under a dark vignette. `[0, 1]`, identity `0`; the tile applies `1`.
    Lomo(f32),
    /// Holga-ish: a strong vignette, a blur that grows toward the edges and a slight colour shift. A whole-buffer neighbourhood op. `[0, 1]`, identity `0`; the tile applies `1`. Never render it in row bands.
    Holga(f32),
    /// HDR-ish: local contrast, an unsharp mask with a large radius. A whole-buffer neighbourhood op. `[0, 1]`, identity `0`; the tile applies `1`. Never render it in row bands.
    Hdr(f32),
    /// Orton-ish: the photo screened with a blurred, brightened copy, a dreamy glow. A whole-buffer neighbourhood op. `[0, 1]`, identity `0`; the tile applies `1`. Never render it in row bands.
    Orton(f32),
    /// 1960's, colour part only (the optional rounded white border is not drawn): faded, warm, lower contrast. `[0, 1]`, identity `0`; the tile applies `1`.
    Sixties(f32),
    /// Cross Process: per-channel S-curves, green and yellow highlights over blue shadows. `[0, 1]`, identity `0`; the tile applies `1`.
    CrossProcess(f32),
    /// Boost: more contrast and more saturation. `[0, 1]`, identity `0`; the tile applies `1`.
    Boost(f32),
    /// Soften: a blend toward a blurred copy. A whole-buffer neighbourhood op. `[0, 1]`, identity `0`; the tile applies `1`. Never render it in row bands.
    Soften(f32),
    /// Focal Zoom: a radial zoom blur outside a sharp centre at 0.5, 0.5. A whole-buffer neighbourhood op. `[0, 1]`, identity `0`; the tile applies `1`. Never render it in row bands.
    FocalZoom(f32),
    /// A box of text composited over the finished photo. A whole-buffer op:
    /// a rotated glyph crosses row bands, so never render it in bands.
    Text(TextBox),
}

/// The kind of an [`Op`] without its value. Used to query bounds, the stable
/// serialisation key, and the identity, and to deduplicate a stack so that
/// setting the same operation twice replaces rather than stacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpKind {
    /// See [`Op::Rotate`].
    Rotate,
    /// See [`Op::Flip`].
    Flip,
    /// See [`Op::Crop`].
    Crop,
    /// See [`Op::Straighten`].
    Straighten,
    /// See [`Op::RedEye`].
    RedEye,
    /// See [`Op::Retouch`].
    Retouch,
    /// See [`Op::Levels`].
    Levels,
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
    /// See [`Op::FilteredBw`].
    FilteredBw,
    /// See [`Op::FocalBw`].
    FocalBw,
    /// See [`Op::GraduatedTint`].
    GraduatedTint,
    /// See [`Op::Sepia`].
    Sepia,
    /// See [`Op::Warmify`].
    Warmify,
    /// See [`Op::Tint`].
    Tint,
    /// See [`Op::Invert`].
    Invert,
    /// See [`Op::Posterize`].
    Posterize,
    /// See [`Op::Pixelate`].
    Pixelate,
    /// See [`Op::SoftFocus`].
    SoftFocus,
    /// See [`Op::Glow`].
    Glow,
    /// See [`Op::Vignette`].
    Vignette,
    /// See [`Op::FilmGrain`].
    FilmGrain,
    /// See [`Op::Border`].
    Border,
    /// See [`Op::Polaroid`].
    Polaroid,
    /// See [`Op::DropShadow`].
    DropShadow,
    /// See [`Op::MuseumMatte`].
    MuseumMatte,
    /// See [`Op::Cinemascope`].
    Cinemascope,
    /// See [`Op::Infrared`].
    Infrared,
    /// See [`Op::HeatMap`].
    HeatMap,
    /// See [`Op::DuoTone`].
    DuoTone,
    /// See [`Op::PencilSketch`].
    PencilSketch,
    /// See [`Op::Neon`].
    Neon,
    /// See [`Op::ComicBook`].
    ComicBook,
    /// See [`Op::Lomo`].
    Lomo,
    /// See [`Op::Holga`].
    Holga,
    /// See [`Op::Hdr`].
    Hdr,
    /// See [`Op::Orton`].
    Orton,
    /// See [`Op::Sixties`].
    Sixties,
    /// See [`Op::CrossProcess`].
    CrossProcess,
    /// See [`Op::Boost`].
    Boost,
    /// See [`Op::Soften`].
    Soften,
    /// See [`Op::FocalZoom`].
    FocalZoom,
    /// See [`Op::Text`].
    Text,
}

/// The colour model the linear-light ops compute in: linear-light sRGB with
/// Rec.709 luminance weights. Written after the op value as `;color_model=` on save
/// and optional on read, so sidecars from before the marker still load.
pub const LINEAR_REC709: &str = "linear-rec709";

/// Fewest and most levels per channel an active posterize may keep (`0` is off).
pub const POSTERIZE_MIN: u8 = 2;
/// See [`POSTERIZE_MIN`].
pub const POSTERIZE_MAX: u8 = 255;

/// The sidecar key of the colour-model marker.
const COLOR_MODEL_KEY: &str = "color_model";

impl OpKind {
    /// The colour model this kind computes in, if it records one: the
    /// linear-light ops (black and white, tints, blurs, red eye, levels,
    /// neutral balance) name [`LINEAR_REC709`]; the rest return `None`.
    pub fn color_model(self) -> Option<&'static str> {
        match self {
            OpKind::FilteredBw
            | OpKind::FocalBw
            | OpKind::GraduatedTint
            | OpKind::Glow
            | OpKind::SoftFocus
            | OpKind::RedEye
            | OpKind::Levels
            | OpKind::NeutralBalance => Some(LINEAR_REC709),
            _ => None,
        }
    }

    /// Every operation kind, in canonical pipeline order: geometry first
    /// (rotate, crop, straighten), then red eye (so it reads source colours),
    /// retouch (so every tone, colour and effect op sees one healed photo)
    /// and levels, then tone and colour, then the two
    /// whole-buffer blurs (soft focus, then glow, so the bloom is not blurred
    /// twice), then film grain, with text last so it is never toned, blurred
    /// or grained. The picture-wide effects of Picasa's tabs 4 and 5 (invert,
    /// posterize, pixelate, vignette) follow film grain, each acting on the
    /// finished tone, colour, blur and grain, and the five frame effects of tab 5
    /// (border, polaroid, drop shadow, museum matte, cinemascope) follow them,
    /// then the stylise effects (infrared, heat map, duo-tone, pencil sketch,
    /// neon, comic book), then the looks of tabs 4 and 5 (lomo, holga, hdr,
    /// orton, 1960's, cross process, boost, soften, focal zoom),
    /// framing the finished picture. A deterministic order
    /// means a serialised stack is stable and two equal stacks compare equal.
    pub const ALL: [OpKind; 51] = [
        OpKind::Rotate,
        OpKind::Flip,
        OpKind::Crop,
        OpKind::Straighten,
        OpKind::RedEye,
        OpKind::Retouch,
        OpKind::Levels,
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
        OpKind::FilteredBw,
        OpKind::FocalBw,
        OpKind::GraduatedTint,
        OpKind::Sepia,
        OpKind::Warmify,
        OpKind::Tint,
        OpKind::SoftFocus,
        OpKind::Glow,
        OpKind::FilmGrain,
        OpKind::Invert,
        OpKind::Posterize,
        OpKind::Pixelate,
        OpKind::Vignette,
        OpKind::Border,
        OpKind::Polaroid,
        OpKind::DropShadow,
        OpKind::MuseumMatte,
        OpKind::Cinemascope,
        OpKind::Infrared,
        OpKind::HeatMap,
        OpKind::DuoTone,
        OpKind::PencilSketch,
        OpKind::Neon,
        OpKind::ComicBook,
        OpKind::Lomo,
        OpKind::Holga,
        OpKind::Hdr,
        OpKind::Orton,
        OpKind::Sixties,
        OpKind::CrossProcess,
        OpKind::Boost,
        OpKind::Soften,
        OpKind::FocalZoom,
        OpKind::Text,
    ];

    /// The stable lower-case key used in the sidecar serialisation. These are
    /// fotella's own keys written under a fotella section, not the legacy app's, so
    /// they never collide with the legacy app's `rotate`/`crop`/`filters` keys and a
    /// round-trip through the lossless writer is byte-exact.
    pub fn key(self) -> &'static str {
        match self {
            OpKind::Rotate => "rotate",
            OpKind::Flip => "flip",
            OpKind::Crop => "crop",
            OpKind::Straighten => "straighten",
            OpKind::RedEye => "redeye",
            OpKind::Retouch => "retouch",
            OpKind::Levels => "levels",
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
            OpKind::FilteredBw => "filteredbw",
            OpKind::FocalBw => "focalbw",
            OpKind::GraduatedTint => "graduatedtint",
            OpKind::Sepia => "sepia",
            OpKind::Warmify => "warmify",
            OpKind::Tint => "tint",
            OpKind::Invert => "invert",
            OpKind::Posterize => "posterize",
            OpKind::Pixelate => "pixelate",
            OpKind::Vignette => "vignette",
            OpKind::SoftFocus => "softfocus",
            OpKind::Glow => "glow",
            OpKind::FilmGrain => "filmgrain",
            OpKind::Border => "border",
            OpKind::Polaroid => "polaroid",
            OpKind::DropShadow => "dropshadow",
            OpKind::MuseumMatte => "museummatte",
            OpKind::Cinemascope => "cinemascope",
            OpKind::Infrared => "infrared",
            OpKind::HeatMap => "heatmap",
            OpKind::DuoTone => "duotone",
            OpKind::PencilSketch => "pencilsketch",
            OpKind::Neon => "neon",
            OpKind::ComicBook => "comicbook",
            OpKind::Lomo => "lomo",
            OpKind::Holga => "holga",
            OpKind::Hdr => "hdr",
            OpKind::Orton => "orton",
            OpKind::Sixties => "sixties",
            OpKind::CrossProcess => "crossprocess",
            OpKind::Boost => "boost",
            OpKind::Soften => "soften",
            OpKind::FocalZoom => "focalzoom",
            OpKind::Text => "text",
        }
    }

    /// Parse a serialisation key back to a kind.
    pub fn from_key(key: &str) -> Option<OpKind> {
        OpKind::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The slider bounds for this kind, or `None` for operations whose values
    /// validate structurally. For tint, filtered and focal black and white, and
    /// film grain this describes the `amount` member.
    pub fn bounds(self) -> Option<Bounds> {
        let b = |min, max, identity| Some(Bounds { min, max, identity });
        match self {
            OpKind::Rotate
            | OpKind::Flip
            | OpKind::Crop
            | OpKind::NeutralBalance
            | OpKind::RedEye
            | OpKind::Retouch
            | OpKind::Levels
            | OpKind::Posterize
            | OpKind::Border
            | OpKind::Polaroid
            | OpKind::DropShadow
            | OpKind::MuseumMatte
            | OpKind::Text => None,
            OpKind::Straighten => b(-45.0, 45.0, 0.0),
            OpKind::Exposure => b(-5.0, 5.0, 0.0),
            OpKind::Contrast => b(0.0, 2.0, 1.0),
            OpKind::WhiteBalance => b(-100.0, 100.0, 0.0),
            OpKind::Saturation => b(0.0, 2.0, 1.0),
            OpKind::FillLight => b(0.0, 1.0, 0.0),
            OpKind::Highlights | OpKind::Shadows | OpKind::ColorTemperature => b(-1.0, 1.0, 0.0),
            OpKind::Sharpen => b(0.0, 2.0, 0.0),
            OpKind::Sepia
            | OpKind::Warmify
            | OpKind::Tint
            | OpKind::Pixelate
            | OpKind::Invert
            | OpKind::Cinemascope
            | OpKind::Infrared
            | OpKind::HeatMap
            | OpKind::DuoTone
            | OpKind::PencilSketch
            | OpKind::Neon
            | OpKind::ComicBook
            | OpKind::Lomo
            | OpKind::Holga
            | OpKind::Hdr
            | OpKind::Orton
            | OpKind::Sixties
            | OpKind::CrossProcess
            | OpKind::Boost
            | OpKind::Soften
            | OpKind::FocalZoom
            | OpKind::Vignette
            | OpKind::FilteredBw
            | OpKind::FocalBw
            | OpKind::GraduatedTint
            | OpKind::SoftFocus
            | OpKind::Glow
            | OpKind::FilmGrain => b(0.0, 1.0, 0.0),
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
            Op::Flip(_) => OpKind::Flip,
            Op::Crop(_) => OpKind::Crop,
            Op::Straighten(_) => OpKind::Straighten,
            Op::RedEye(_) => OpKind::RedEye,
            Op::Retouch(_) => OpKind::Retouch,
            Op::Levels(_) => OpKind::Levels,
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
            Op::FilteredBw(_) => OpKind::FilteredBw,
            Op::FocalBw(_) => OpKind::FocalBw,
            Op::GraduatedTint(_) => OpKind::GraduatedTint,
            Op::SoftFocus(_) => OpKind::SoftFocus,
            Op::Glow(_) => OpKind::Glow,
            Op::Sepia(_) => OpKind::Sepia,
            Op::Warmify(_) => OpKind::Warmify,
            Op::Tint(_) => OpKind::Tint,
            Op::Invert(_) => OpKind::Invert,
            Op::Posterize(_) => OpKind::Posterize,
            Op::Pixelate(_) => OpKind::Pixelate,
            Op::Vignette(_) => OpKind::Vignette,
            Op::FilmGrain(_) => OpKind::FilmGrain,
            Op::Border(_) => OpKind::Border,
            Op::Polaroid(_) => OpKind::Polaroid,
            Op::DropShadow(_) => OpKind::DropShadow,
            Op::MuseumMatte(_) => OpKind::MuseumMatte,
            Op::Cinemascope(_) => OpKind::Cinemascope,
            Op::Infrared(_) => OpKind::Infrared,
            Op::HeatMap(_) => OpKind::HeatMap,
            Op::DuoTone(_) => OpKind::DuoTone,
            Op::PencilSketch(_) => OpKind::PencilSketch,
            Op::Neon(_) => OpKind::Neon,
            Op::ComicBook(_) => OpKind::ComicBook,
            Op::Lomo(_) => OpKind::Lomo,
            Op::Holga(_) => OpKind::Holga,
            Op::Hdr(_) => OpKind::Hdr,
            Op::Orton(_) => OpKind::Orton,
            Op::Sixties(_) => OpKind::Sixties,
            Op::CrossProcess(_) => OpKind::CrossProcess,
            Op::Boost(_) => OpKind::Boost,
            Op::Soften(_) => OpKind::Soften,
            Op::FocalZoom(_) => OpKind::FocalZoom,
            Op::Text(_) => OpKind::Text,
        }
    }

    /// Validate this operation against its local bounds, returning it unchanged
    /// on success. Scalar ops check their range; crop checks its geometry;
    /// rotate is always valid.
    pub fn validate(&self) -> Result<Op> {
        match self {
            Op::Rotate(_) | Op::Flip(_) => Ok(self.clone()),
            Op::Crop(r) => {
                r.validate()?;
                Ok(self.clone())
            }
            Op::Straighten(v) => {
                OpKind::Straighten
                    .bounds()
                    .unwrap()
                    .check("straighten", *v)?;
                Ok(self.clone())
            }
            Op::RedEye(v) => {
                v.check()?;
                Ok(self.clone())
            }
            Op::Retouch(v) => {
                v.check()?;
                Ok(self.clone())
            }
            Op::Levels(v) => {
                v.check()?;
                Ok(self.clone())
            }
            Op::Exposure(v) => {
                OpKind::Exposure.bounds().unwrap().check("exposure", *v)?;
                Ok(self.clone())
            }
            Op::Contrast(v) => {
                OpKind::Contrast.bounds().unwrap().check("contrast", *v)?;
                Ok(self.clone())
            }
            Op::WhiteBalance(v) => {
                OpKind::WhiteBalance
                    .bounds()
                    .unwrap()
                    .check("whitebalance", *v)?;
                Ok(self.clone())
            }
            Op::Saturation(v) => {
                OpKind::Saturation
                    .bounds()
                    .unwrap()
                    .check("saturation", *v)?;
                Ok(self.clone())
            }
            Op::FillLight(v) => validate_scalar(self.clone(), OpKind::FillLight, "filllight", *v),
            Op::Highlights(v) => {
                validate_scalar(self.clone(), OpKind::Highlights, "highlights", *v)
            }
            Op::Shadows(v) => validate_scalar(self.clone(), OpKind::Shadows, "shadows", *v),
            Op::ColorTemperature(v) => validate_scalar(
                self.clone(),
                OpKind::ColorTemperature,
                "colortemperature",
                *v,
            ),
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
                Ok(self.clone())
            }
            Op::Sharpen(v) => validate_scalar(self.clone(), OpKind::Sharpen, "sharpen", *v),
            Op::Sepia(v) => validate_scalar(self.clone(), OpKind::Sepia, "sepia", *v),
            Op::Warmify(v) => validate_scalar(self.clone(), OpKind::Warmify, "warmify", *v),
            Op::FilteredBw(v) => {
                validate_scalar(self.clone(), OpKind::FilteredBw, "filteredbw", v.amount)
            }
            Op::FocalBw(v) => {
                for value in [v.amount, v.size, v.sharpness, v.cx, v.cy] {
                    OpKind::FocalBw.bounds().unwrap().check("focalbw", value)?;
                }
                Ok(self.clone())
            }
            Op::SoftFocus(v) => {
                let bounds = OpKind::SoftFocus.bounds().unwrap();
                for value in [v.amount, v.size, v.sharpness, v.cx, v.cy] {
                    bounds.check("softfocus", value)?;
                }
                Ok(self.clone())
            }
            Op::Glow(v) => {
                let bounds = OpKind::Glow.bounds().unwrap();
                for value in [v.intensity, v.radius] {
                    bounds.check("glow", value)?;
                }
                Ok(self.clone())
            }
            Op::GraduatedTint(v) => {
                let bounds = OpKind::GraduatedTint.bounds().unwrap();
                for value in [v.amount, v.shade, v.feather, v.split] {
                    bounds.check("graduatedtint", value)?;
                }
                Ok(self.clone())
            }
            Op::Tint(v) => validate_scalar(self.clone(), OpKind::Tint, "tint", v.amount),
            Op::Invert(v) => validate_scalar(self.clone(), OpKind::Invert, "invert", *v),
            Op::Posterize(levels) => {
                if *levels == 0 || (POSTERIZE_MIN..=POSTERIZE_MAX).contains(levels) {
                    Ok(self.clone())
                } else {
                    Err(EditError::OutOfBounds {
                        op: "posterize",
                        value: f32::from(*levels),
                        min: f32::from(POSTERIZE_MIN),
                        max: f32::from(POSTERIZE_MAX),
                    })
                }
            }
            Op::Pixelate(v) => validate_scalar(self.clone(), OpKind::Pixelate, "pixelate", *v),
            Op::Vignette(v) => {
                let bounds = OpKind::Vignette.bounds().unwrap();
                bounds.check("vignette", v.amount)?;
                bounds.check("vignette", v.size)?;
                Ok(self.clone())
            }
            Op::FilmGrain(v) => {
                validate_scalar(self.clone(), OpKind::FilmGrain, "filmgrain", v.amount)
            }
            Op::Border(f) => f.check("border").map(|()| self.clone()),
            Op::Polaroid(f) => f.check("polaroid").map(|()| self.clone()),
            Op::DropShadow(f) => f.check("dropshadow").map(|()| self.clone()),
            Op::MuseumMatte(f) => f.check("museummatte").map(|()| self.clone()),
            Op::Cinemascope(v) => {
                validate_scalar(self.clone(), OpKind::Cinemascope, "cinemascope", *v)
            }
            Op::Infrared(v) => validate_scalar(self.clone(), OpKind::Infrared, "infrared", *v),
            Op::HeatMap(v) => validate_scalar(self.clone(), OpKind::HeatMap, "heatmap", *v),
            Op::DuoTone(v) => validate_scalar(self.clone(), OpKind::DuoTone, "duotone", *v),
            Op::PencilSketch(v) => {
                validate_scalar(self.clone(), OpKind::PencilSketch, "pencilsketch", *v)
            }
            Op::Neon(v) => validate_scalar(self.clone(), OpKind::Neon, "neon", *v),
            Op::ComicBook(v) => validate_scalar(self.clone(), OpKind::ComicBook, "comicbook", *v),
            Op::Lomo(v) => validate_scalar(self.clone(), OpKind::Lomo, "lomo", *v),
            Op::Holga(v) => validate_scalar(self.clone(), OpKind::Holga, "holga", *v),
            Op::Hdr(v) => validate_scalar(self.clone(), OpKind::Hdr, "hdr", *v),
            Op::Orton(v) => validate_scalar(self.clone(), OpKind::Orton, "orton", *v),
            Op::Sixties(v) => validate_scalar(self.clone(), OpKind::Sixties, "sixties", *v),
            Op::CrossProcess(v) => {
                validate_scalar(self.clone(), OpKind::CrossProcess, "crossprocess", *v)
            }
            Op::Boost(v) => validate_scalar(self.clone(), OpKind::Boost, "boost", *v),
            Op::Soften(v) => validate_scalar(self.clone(), OpKind::Soften, "soften", *v),
            Op::FocalZoom(v) => validate_scalar(self.clone(), OpKind::FocalZoom, "focalzoom", *v),
            Op::Text(v) => {
                v.check()?;
                Ok(self.clone())
            }
        }
    }

    /// Whether this operation is a no-op (equal to its identity). A stack drops
    /// identity ops before serialising so a reset edit leaves no sidecar key.
    pub fn is_identity(&self) -> bool {
        match self {
            Op::Rotate(r) => *r == Rotate::None,
            Op::Flip(f) => *f == Flip::NONE,
            Op::Crop(r) => r.is_full(),
            Op::Straighten(v) => *v == 0.0,
            Op::RedEye(v) => v.is_identity(),
            Op::Retouch(v) => v.is_identity(),
            Op::Levels(v) => v.is_identity(),
            Op::Exposure(v) => *v == 0.0,
            Op::Contrast(v) => *v == 1.0,
            Op::WhiteBalance(v) => *v == 0.0,
            Op::Saturation(v) => *v == 1.0,
            Op::FillLight(v)
            | Op::Highlights(v)
            | Op::Shadows(v)
            | Op::ColorTemperature(v)
            | Op::Sharpen(v)
            | Op::Sepia(v)
            | Op::Warmify(v)
            | Op::Pixelate(v)
            | Op::Cinemascope(v)
            | Op::Infrared(v)
            | Op::HeatMap(v)
            | Op::DuoTone(v)
            | Op::PencilSketch(v)
            | Op::Neon(v)
            | Op::ComicBook(v)
            | Op::Lomo(v)
            | Op::Holga(v)
            | Op::Hdr(v)
            | Op::Orton(v)
            | Op::Sixties(v)
            | Op::CrossProcess(v)
            | Op::Boost(v)
            | Op::Soften(v)
            | Op::FocalZoom(v)
            | Op::Invert(v) => *v == 0.0,
            Op::Posterize(levels) => *levels == 0,
            Op::Vignette(v) => v.amount == 0.0,
            Op::Border(f) | Op::Polaroid(f) | Op::MuseumMatte(f) => {
                f.width == 0.0 && f.inner == 0.0
            }
            Op::DropShadow(f) => f.width == 0.0,
            Op::NeutralBalance(v) => v.is_identity(),
            Op::FilteredBw(v) => v.amount == 0.0,
            Op::FocalBw(v) => v.amount == 0.0,
            Op::GraduatedTint(v) => v.amount == 0.0,
            Op::SoftFocus(v) => v.amount == 0.0,
            Op::Glow(v) => v.intensity == 0.0,
            Op::Tint(v) => v.amount == 0.0,
            Op::FilmGrain(v) => v.amount == 0.0,
            Op::Text(v) => v.is_identity(),
        }
    }

    /// Serialise the operation's *value* to the compact text a sidecar stores.
    /// The key is [`OpKind::key`]; this is the value half.
    ///
    /// Ops that compute in linear light carry a trailing
    /// `;color_model=linear-rec709` (see [`LINEAR_REC709`]).
    pub fn serialize_value(&self) -> String {
        let mut text = self.serialize_body();
        if let Some(model) = self.color_model() {
            text.push_str(&format!(";{COLOR_MODEL_KEY}={model}"));
        }
        text
    }

    /// The colour model this operation computes in, when it names one:
    /// `Some(`[`LINEAR_REC709`]`)` for the linear-light ops, `None` for the
    /// scalar, geometry, tint and grain ops that work on encoded values.
    pub fn color_model(&self) -> Option<&'static str> {
        self.kind().color_model()
    }

    fn serialize_body(&self) -> String {
        match self {
            Op::Rotate(r) => format!("rotate({})", r.quarter_turns()),
            Op::Flip(f) => format!("flipped({})", f.bits()),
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
            | Op::Sepia(v)
            | Op::Warmify(v)
            | Op::Pixelate(v)
            | Op::Cinemascope(v)
            | Op::Infrared(v)
            | Op::HeatMap(v)
            | Op::DuoTone(v)
            | Op::PencilSketch(v)
            | Op::Neon(v)
            | Op::ComicBook(v)
            | Op::Lomo(v)
            | Op::Holga(v)
            | Op::Hdr(v)
            | Op::Orton(v)
            | Op::Sixties(v)
            | Op::CrossProcess(v)
            | Op::Boost(v)
            | Op::Soften(v)
            | Op::FocalZoom(v)
            | Op::Invert(v) => fmt(*v),
            Op::Posterize(levels) => levels.to_string(),
            Op::Vignette(v) => format!(
                "vignette({},{},{},{},{})",
                fmt(v.amount),
                fmt(v.size),
                v.color[0],
                v.color[1],
                v.color[2]
            ),
            Op::Border(f) => f.serialize("border"),
            Op::Polaroid(f) => f.serialize("polaroid"),
            Op::DropShadow(f) => f.serialize("dropshadow"),
            Op::MuseumMatte(f) => f.serialize("museummatte"),
            Op::RedEye(v) => {
                let mut text = format!("redeye({}", fmt(v.strength));
                for r in v.regions() {
                    text.push_str(&format!(
                        ";{},{},{},{}",
                        fmt(r[0]),
                        fmt(r[1]),
                        fmt(r[2]),
                        fmt(r[3])
                    ));
                }
                text.push(')');
                text
            }
            Op::Levels(v) => format!("levels({},{})", fmt(v.black), fmt(v.white)),
            Op::NeutralBalance(v) => format!("balance({},{},{})", fmt(v.l), fmt(v.m), fmt(v.s)),
            Op::FilteredBw(v) => format!(
                "filteredbw({},{},{},{})",
                v.color[0],
                v.color[1],
                v.color[2],
                fmt(v.amount)
            ),
            Op::FocalBw(v) => format!(
                "focalbw({},{},{},{},{})",
                fmt(v.amount),
                fmt(v.size),
                fmt(v.sharpness),
                fmt(v.cx),
                fmt(v.cy)
            ),
            Op::SoftFocus(v) => format!(
                "softfocus({},{},{},{},{})",
                fmt(v.amount),
                fmt(v.size),
                fmt(v.sharpness),
                fmt(v.cx),
                fmt(v.cy)
            ),
            Op::Glow(v) => format!("glow({},{})", fmt(v.intensity), fmt(v.radius)),
            Op::GraduatedTint(v) => format!(
                "graduatedtint({},{},{},{},{},{},{})",
                v.color[0],
                v.color[1],
                v.color[2],
                fmt(v.amount),
                fmt(v.shade),
                fmt(v.feather),
                fmt(v.split)
            ),
            Op::Tint(v) => format!(
                "tint({},{},{},{})",
                v.color[0],
                v.color[1],
                v.color[2],
                fmt(v.amount)
            ),
            Op::FilmGrain(v) => format!("grain({},{})", fmt(v.amount), v.seed),
            Op::Retouch(v) => v.serialize(),
            Op::Text(v) => v.serialize(),
        }
    }

    /// Parse an operation from its kind and serialised value, validating it.
    ///
    /// An optional trailing `;color_model=<model>` after the last `)` is
    /// accepted on the linear-light kinds when it names [`LINEAR_REC709`];
    /// any other model, or a marker on another kind, is a parse error.
    pub fn parse(kind: OpKind, value: &str) -> Result<Op> {
        let bad = || EditError::Parse(value.to_string());
        let (body, model) = match value.rfind(')') {
            Some(close) => {
                let tail = value[close + 1..].trim();
                if tail.is_empty() {
                    (value, None)
                } else {
                    let model = tail
                        .strip_prefix(';')
                        .and_then(|t| t.trim_start().strip_prefix(COLOR_MODEL_KEY))
                        .and_then(|t| t.trim_start().strip_prefix('='))
                        .ok_or_else(bad)?;
                    (&value[..=close], Some(model.trim()))
                }
            }
            None => (value, None),
        };
        if let Some(model) = model {
            if kind.color_model() != Some(model) {
                return Err(bad());
            }
        }
        Self::parse_body(kind, body)
    }

    fn parse_body(kind: OpKind, value: &str) -> Result<Op> {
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
            OpKind::Flip => {
                let n = parse_wrapped(value, "flipped")
                    .ok_or_else(|| EditError::Parse(value.to_string()))?;
                let n: i64 = n
                    .trim()
                    .parse()
                    .map_err(|_| EditError::Parse(value.to_string()))?;
                Op::Flip(Flip::from_bits(n))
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
            OpKind::Levels => {
                let values = parse_float_list(value, "levels", 2)?;
                Op::Levels(Levels {
                    black: values[0],
                    white: values[1],
                })
            }
            OpKind::RedEye => {
                let bad = || EditError::Parse(value.to_string());
                let inner = parse_wrapped(value, "redeye").ok_or_else(bad)?;
                let mut groups = inner.split(';');
                let strength = groups
                    .next()
                    .ok_or_else(bad)?
                    .trim()
                    .parse::<f32>()
                    .map_err(|_| bad())?;
                let mut red = RedEye {
                    strength,
                    ..RedEye::EMPTY
                };
                for group in groups {
                    let parts = group
                        .split(',')
                        .map(|p| p.trim().parse::<f32>())
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .map_err(|_| bad())?;
                    if parts.len() != 4 || red.count as usize >= MAX_RED_EYE_REGIONS {
                        return Err(bad());
                    }
                    red.regions[red.count as usize] = [parts[0], parts[1], parts[2], parts[3]];
                    red.count += 1;
                }
                Op::RedEye(red)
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
            OpKind::FilteredBw => {
                let inner = parse_wrapped(value, "filteredbw")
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
                Op::FilteredBw(FilteredBw { color, amount })
            }
            OpKind::FocalBw => {
                let values = parse_float_list(value, "focalbw", 5)?;
                Op::FocalBw(FocalBw {
                    amount: values[0],
                    size: values[1],
                    sharpness: values[2],
                    cx: values[3],
                    cy: values[4],
                })
            }
            OpKind::SoftFocus => {
                let values = parse_float_list(value, "softfocus", 5)?;
                Op::SoftFocus(SoftFocus {
                    amount: values[0],
                    size: values[1],
                    sharpness: values[2],
                    cx: values[3],
                    cy: values[4],
                })
            }
            OpKind::Glow => {
                let values = parse_float_list(value, "glow", 2)?;
                Op::Glow(Glow {
                    intensity: values[0],
                    radius: values[1],
                })
            }
            OpKind::GraduatedTint => {
                let inner = parse_wrapped(value, "graduatedtint")
                    .ok_or_else(|| EditError::Parse(value.to_string()))?;
                let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
                if parts.len() != 7 {
                    return Err(EditError::Parse(value.to_string()));
                }
                let color = [
                    parse_u8(parts[0], value)?,
                    parse_u8(parts[1], value)?,
                    parse_u8(parts[2], value)?,
                ];
                let mut floats = [0.0f32; 4];
                for (slot, part) in floats.iter_mut().zip(&parts[3..]) {
                    *slot = part
                        .parse::<f32>()
                        .map_err(|_| EditError::Parse(value.to_string()))?;
                }
                Op::GraduatedTint(GraduatedTint {
                    color,
                    amount: floats[0],
                    shade: floats[1],
                    feather: floats[2],
                    split: floats[3],
                })
            }
            OpKind::Posterize => Op::Posterize(
                value
                    .trim()
                    .parse::<u8>()
                    .map_err(|_| EditError::Parse(value.to_string()))?,
            ),
            OpKind::Vignette => {
                let inner = parse_wrapped(value, "vignette")
                    .ok_or_else(|| EditError::Parse(value.to_string()))?;
                let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
                if parts.len() != 5 {
                    return Err(EditError::Parse(value.to_string()));
                }
                let float = |part: &str| {
                    part.parse::<f32>()
                        .map_err(|_| EditError::Parse(value.to_string()))
                };
                Op::Vignette(Vignette {
                    amount: float(parts[0])?,
                    size: float(parts[1])?,
                    color: [
                        parse_u8(parts[2], value)?,
                        parse_u8(parts[3], value)?,
                        parse_u8(parts[4], value)?,
                    ],
                })
            }
            OpKind::Border => Op::Border(Frame::parse(value, "border")?),
            OpKind::Polaroid => Op::Polaroid(Frame::parse(value, "polaroid")?),
            OpKind::DropShadow => Op::DropShadow(Frame::parse(value, "dropshadow")?),
            OpKind::MuseumMatte => Op::MuseumMatte(Frame::parse(value, "museummatte")?),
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
            OpKind::Retouch => Op::Retouch(RetouchStack::parse(value)?),
            OpKind::Text => Op::Text(TextBox::parse(value)?),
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
                    OpKind::Warmify => Op::Warmify(v),
                    OpKind::Pixelate => Op::Pixelate(v),
                    OpKind::Invert => Op::Invert(v),
                    OpKind::Cinemascope => Op::Cinemascope(v),
                    OpKind::Infrared => Op::Infrared(v),
                    OpKind::HeatMap => Op::HeatMap(v),
                    OpKind::DuoTone => Op::DuoTone(v),
                    OpKind::PencilSketch => Op::PencilSketch(v),
                    OpKind::Neon => Op::Neon(v),
                    OpKind::ComicBook => Op::ComicBook(v),
                    OpKind::Lomo => Op::Lomo(v),
                    OpKind::Holga => Op::Holga(v),
                    OpKind::Hdr => Op::Hdr(v),
                    OpKind::Orton => Op::Orton(v),
                    OpKind::Sixties => Op::Sixties(v),
                    OpKind::CrossProcess => Op::CrossProcess(v),
                    OpKind::Boost => Op::Boost(v),
                    OpKind::Soften => Op::Soften(v),
                    OpKind::FocalZoom => Op::FocalZoom(v),
                    OpKind::Rotate
                    | OpKind::Flip
                    | OpKind::Crop
                    | OpKind::RedEye
                    | OpKind::Retouch
                    | OpKind::Levels
                    | OpKind::NeutralBalance
                    | OpKind::Tint
                    | OpKind::Posterize
                    | OpKind::Vignette
                    | OpKind::Border
                    | OpKind::Polaroid
                    | OpKind::DropShadow
                    | OpKind::MuseumMatte
                    | OpKind::FilteredBw
                    | OpKind::FocalBw
                    | OpKind::GraduatedTint
                    | OpKind::SoftFocus
                    | OpKind::Glow
                    | OpKind::FilmGrain
                    | OpKind::Text => unreachable!("handled above"),
                }
            }
        };
        op.validate()
    }
}

impl Frame {
    fn serialize(&self, name: &str) -> String {
        format!(
            "{name}({},{},{},{},{},{},{},{},{})",
            fmt(self.width),
            fmt(self.inner),
            fmt(self.angle),
            self.color[0],
            self.color[1],
            self.color[2],
            self.color2[0],
            self.color2[1],
            self.color2[2]
        )
    }

    fn parse(value: &str, name: &str) -> Result<Self> {
        let inner =
            parse_wrapped(value, name).ok_or_else(|| EditError::Parse(value.to_string()))?;
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 9 {
            return Err(EditError::Parse(value.to_string()));
        }
        let float = |part: &str| {
            part.parse::<f32>()
                .map_err(|_| EditError::Parse(value.to_string()))
        };
        Ok(Frame {
            width: float(parts[0])?,
            inner: float(parts[1])?,
            angle: float(parts[2])?,
            color: [
                parse_u8(parts[3], value)?,
                parse_u8(parts[4], value)?,
                parse_u8(parts[5], value)?,
            ],
            color2: [
                parse_u8(parts[6], value)?,
                parse_u8(parts[7], value)?,
                parse_u8(parts[8], value)?,
            ],
        })
    }
}

impl Op {
    /// The frame layout of a frame effect on a `width` by `height` canvas, or
    /// `None` for any other op. The one description the byte, float and tiled
    /// renderers draw from.
    pub fn frame_layout(&self, width: u32, height: u32) -> Option<fotella_image::FrameLayout> {
        use fotella_image::{FrameKind, FrameLayout, FrameParams};
        let (kind, params) = match self {
            Op::Border(f) => (FrameKind::Border, *f),
            Op::Polaroid(f) => (FrameKind::Polaroid, *f),
            Op::DropShadow(f) => (FrameKind::DropShadow, *f),
            Op::MuseumMatte(f) => (FrameKind::MuseumMatte, *f),
            Op::Cinemascope(amount) => (
                FrameKind::Cinemascope,
                Frame {
                    width: *amount,
                    inner: 0.0,
                    angle: 0.0,
                    color: [0; 3],
                    color2: [0; 3],
                },
            ),
            _ => return None,
        };
        Some(FrameLayout::new(
            kind,
            FrameParams {
                width: params.width,
                inner: params.inner,
                angle: params.angle,
                color: params.color,
                color2: params.color2,
            },
            width as usize,
            height as usize,
        ))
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
