//! The video frame: planes or a texture, its colour description and timing,
//! and the lease that covers its memory.

use std::num::NonZeroU32;

use fotella_core::{MemoryError, MemoryGovernor, MemoryKind, MemoryLease};

/// Why a frame, a queue operation or a capture was refused.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum VideoError {
    /// The governor refused the frame's memory before it was allocated.
    #[error("video frame memory: {0:?}")]
    Memory(MemoryError),
    /// The frame's dimensions or bit depth do not describe a valid layout.
    #[error("invalid frame layout: {0}")]
    Layout(String),
    /// The queue holds its frame or byte ceiling already.
    #[error("frame queue full: {queued_frames} frames and {queued_bytes} bytes queued, ceiling {max_frames} frames and {max_bytes} bytes")]
    QueueFull {
        /// Frames queued.
        queued_frames: usize,
        /// Bytes those frames lease.
        queued_bytes: u64,
        /// The queue's frame ceiling.
        max_frames: usize,
        /// The queue's byte ceiling.
        max_bytes: u64,
    },
    /// Capture cannot convert this frame into the working format.
    #[error("frame capture refused: {0}")]
    Capture(String),
}

impl From<MemoryError> for VideoError {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}

/// Colour primaries, as ITU-T H.273 names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColourPrimaries {
    /// BT.709 (and sRGB).
    Bt709,
    /// BT.601 625-line (EBU Tech 3213).
    Bt601_625,
    /// BT.601 525-line (SMPTE 170M).
    Bt601_525,
    /// BT.2020 and BT.2100.
    Bt2020,
    /// SMPTE EG 432-1, Display P3 with a D65 white.
    DisplayP3,
    /// The stream did not say.
    Unspecified,
}

/// Transfer characteristics, as ITU-T H.273 names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferCharacteristic {
    /// BT.709 (also BT.601 and BT.2020 at 10 and 12 bits).
    Bt709,
    /// IEC 61966-2-1 sRGB.
    Srgb,
    /// Linear light.
    Linear,
    /// SMPTE ST 2084 perceptual quantiser (HDR).
    Pq,
    /// ARIB STD-B67 hybrid log-gamma (HDR).
    Hlg,
    /// The stream did not say.
    Unspecified,
}

/// Matrix coefficients from R'G'B' to Y'CbCr, as ITU-T H.273 names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatrixCoefficients {
    /// BT.709.
    Bt709,
    /// BT.601 (BT.470 System B/G and SMPTE 170M share these coefficients).
    Bt601,
    /// BT.2020 non-constant luminance.
    Bt2020Ncl,
    /// The planes hold G, B and R directly (H.273 value 0).
    Identity,
    /// The stream did not say.
    Unspecified,
}

/// The code range of the samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColourRange {
    /// Studio range: Y' from 16 to 235, chroma from 16 to 240 at 8 bits.
    Limited,
    /// Full range: every code.
    Full,
}

/// A frame's colour description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoColour {
    /// Primaries.
    pub primaries: ColourPrimaries,
    /// Transfer.
    pub transfer: TransferCharacteristic,
    /// Matrix coefficients.
    pub matrix: MatrixCoefficients,
    /// Code range.
    pub range: ColourRange,
}

impl VideoColour {
    /// The common HD description: BT.709 throughout, limited range.
    pub const BT709_LIMITED: Self = Self {
        primaries: ColourPrimaries::Bt709,
        transfer: TransferCharacteristic::Bt709,
        matrix: MatrixCoefficients::Bt709,
        range: ColourRange::Limited,
    };
}

/// A time in units of `1 / timescale` seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaTime {
    /// The count of units.
    pub value: i64,
    /// Units per second.
    pub timescale: NonZeroU32,
}

impl MediaTime {
    /// `value` units of `1 / timescale` seconds.
    pub fn new(value: i64, timescale: NonZeroU32) -> Self {
        Self { value, timescale }
    }

    /// The time in seconds.
    pub fn seconds(self) -> f64 {
        self.value as f64 / f64::from(self.timescale.get())
    }
}

/// How the chroma planes are subsampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChromaSubsampling {
    /// Half width and half height.
    Yuv420,
    /// Half width.
    Yuv422,
    /// Full resolution.
    Yuv444,
}

impl ChromaSubsampling {
    /// Chroma plane dimensions for a `width` by `height` frame.
    pub fn chroma_dimensions(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Yuv420 => (width.div_ceil(2), height.div_ceil(2)),
            Self::Yuv422 => (width.div_ceil(2), height),
            Self::Yuv444 => (width, height),
        }
    }
}

/// A planar Y'CbCr layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct YuvFormat {
    /// Chroma subsampling.
    pub subsampling: ChromaSubsampling,
    /// Bits per sample: 8 is stored in bytes, 9 to 16 in `u16`.
    pub bits: u8,
}

/// One plane's samples.
#[derive(Clone, PartialEq, Eq)]
pub enum PlaneData {
    /// 8-bit samples.
    U8(Vec<u8>),
    /// 9- to 16-bit samples, in the low bits of each `u16`.
    U16(Vec<u16>),
}

impl std::fmt::Debug for PlaneData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::U8(v) => write!(f, "U8({} samples)", v.len()),
            Self::U16(v) => write!(f, "U16({} samples)", v.len()),
        }
    }
}

impl PlaneData {
    fn zeroed(bits: u8, len: usize) -> Self {
        if bits == 8 {
            Self::U8(vec![0; len])
        } else {
            Self::U16(vec![0; len])
        }
    }

    fn capacity_bytes(&self) -> u64 {
        match self {
            Self::U8(v) => v.capacity() as u64,
            Self::U16(v) => v.capacity() as u64 * 2,
        }
    }

    /// The sample at `i`.
    pub fn get(&self, i: usize) -> u16 {
        match self {
            Self::U8(v) => u16::from(v[i]),
            Self::U16(v) => v[i],
        }
    }

    /// Number of samples.
    pub fn len(&self) -> usize {
        match self {
            Self::U8(v) => v.len(),
            Self::U16(v) => v.len(),
        }
    }

    /// Whether the plane holds no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Planar Y'CbCr samples.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YuvPlanes {
    /// Layout.
    pub format: YuvFormat,
    /// Luma width.
    pub width: u32,
    /// Luma height.
    pub height: u32,
    /// Y', `width * height` samples.
    pub y: PlaneData,
    /// Cb at the chroma dimensions.
    pub cb: PlaneData,
    /// Cr at the chroma dimensions.
    pub cr: PlaneData,
}

/// A GPU texture a decoder or the platform owns. Fotella does not allocate
/// it; the frame leases the bytes the texture was created with, so the
/// governor counts it like any other GPU buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalTexture {
    /// The platform's handle, opaque to Fotella.
    pub handle: u64,
    /// The texture's pixel format, as the platform names it.
    pub format: String,
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// The bytes requested when the texture was created, measured.
    pub requested_bytes: u64,
}

/// What a frame's pixels are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FramePayload {
    /// CPU planes.
    Yuv(YuvPlanes),
    /// A GPU texture.
    Texture(ExternalTexture),
}

/// One decoded video frame, leased.
#[derive(Debug)]
pub struct VideoFrame {
    payload: FramePayload,
    colour: VideoColour,
    timestamp: MediaTime,
    duration: MediaTime,
    lease: MemoryLease,
}

fn layout_error(msg: impl Into<String>) -> VideoError {
    VideoError::Layout(msg.into())
}

impl VideoFrame {
    /// Bytes the planes of `format` at `width` by `height` occupy.
    pub fn plane_bytes(format: YuvFormat, width: u32, height: u32) -> Result<u64, VideoError> {
        if width == 0 || height == 0 {
            return Err(layout_error(format!(
                "{width} x {height} has a zero dimension"
            )));
        }
        if !(8..=16).contains(&format.bits) {
            return Err(layout_error(format!("{} bits per sample", format.bits)));
        }
        let (cw, ch) = format.subsampling.chroma_dimensions(width, height);
        let per_sample = if format.bits == 8 { 1u64 } else { 2 };
        let luma = u64::from(width) * u64::from(height);
        let chroma = u64::from(cw) * u64::from(ch);
        chroma
            .checked_mul(2)
            .and_then(|c| c.checked_add(luma))
            .and_then(|n| n.checked_mul(per_sample))
            .ok_or(VideoError::Memory(MemoryError::ArithmeticOverflow {
                context: "video plane bytes",
            }))
    }

    /// Allocate zeroed planes for a frame under the governor. The planes'
    /// exact bytes are leased as [`MemoryKind::Queue`] before any plane
    /// exists; a refusal allocates nothing.
    pub fn alloc_yuv(
        governor: &MemoryGovernor,
        format: YuvFormat,
        width: u32,
        height: u32,
        colour: VideoColour,
        timestamp: MediaTime,
        duration: MediaTime,
    ) -> Result<Self, VideoError> {
        let bytes = Self::plane_bytes(format, width, height)?;
        let lease = governor.try_acquire(MemoryKind::Queue, bytes)?;
        let (cw, ch) = format.subsampling.chroma_dimensions(width, height);
        let luma = width as usize * height as usize;
        let chroma = cw as usize * ch as usize;
        let planes = YuvPlanes {
            format,
            width,
            height,
            y: PlaneData::zeroed(format.bits, luma),
            cb: PlaneData::zeroed(format.bits, chroma),
            cr: PlaneData::zeroed(format.bits, chroma),
        };
        debug_assert_eq!(
            planes.y.capacity_bytes() + planes.cb.capacity_bytes() + planes.cr.capacity_bytes(),
            bytes
        );
        Ok(Self {
            payload: FramePayload::Yuv(planes),
            colour,
            timestamp,
            duration,
            lease,
        })
    }

    /// Wrap a texture the platform created, leasing its requested bytes as
    /// [`MemoryKind::Gpu`] first. A refusal leaves the texture unwrapped;
    /// the caller still owns it.
    pub fn wrap_texture(
        governor: &MemoryGovernor,
        texture: ExternalTexture,
        colour: VideoColour,
        timestamp: MediaTime,
        duration: MediaTime,
    ) -> Result<Self, VideoError> {
        if texture.width == 0 || texture.height == 0 {
            return Err(layout_error("a texture has a zero dimension"));
        }
        let lease = governor.try_acquire(MemoryKind::Gpu, texture.requested_bytes)?;
        Ok(Self {
            payload: FramePayload::Texture(texture),
            colour,
            timestamp,
            duration,
            lease,
        })
    }

    /// The pixels.
    pub fn payload(&self) -> &FramePayload {
        &self.payload
    }

    /// Mutable planes of a 9- to 16-bit format, for the decoder that fills
    /// them. `None` for a texture or an 8-bit format. The plane lengths
    /// cannot change through slices, so the lease stays exact.
    pub fn planes16_mut(&mut self) -> Option<(&mut [u16], &mut [u16], &mut [u16])> {
        match &mut self.payload {
            FramePayload::Yuv(YuvPlanes {
                y: PlaneData::U16(y),
                cb: PlaneData::U16(cb),
                cr: PlaneData::U16(cr),
                ..
            }) => Some((y.as_mut_slice(), cb.as_mut_slice(), cr.as_mut_slice())),
            _ => None,
        }
    }

    /// Mutable 8-bit planes, for the decoder that fills them. `None` for a
    /// texture or a deeper format.
    pub fn planes8_mut(&mut self) -> Option<(&mut [u8], &mut [u8], &mut [u8])> {
        match &mut self.payload {
            FramePayload::Yuv(YuvPlanes {
                y: PlaneData::U8(y),
                cb: PlaneData::U8(cb),
                cr: PlaneData::U8(cr),
                ..
            }) => Some((y.as_mut_slice(), cb.as_mut_slice(), cr.as_mut_slice())),
            _ => None,
        }
    }

    /// The colour description.
    pub fn colour(&self) -> VideoColour {
        self.colour
    }

    /// Presentation timestamp.
    pub fn timestamp(&self) -> MediaTime {
        self.timestamp
    }

    /// How long the frame is shown.
    pub fn duration(&self) -> MediaTime {
        self.duration
    }

    /// Bytes the frame leases.
    pub fn leased_bytes(&self) -> u64 {
        self.lease.bytes()
    }
}
