//! The still decoder contract: one result shape for every still decoder.
//!
//! From the float RAW pipeline plan, section 4:
//!
//! ```text
//! DecodedSource = EncodedRaster | LinearRaw
//! metadata: dimensions, orientation, bit depth, alpha, input colour descriptor
//! preview: optional embedded preview
//! diagnostics: assumptions and fallbacks
//! ```
//!
//! [`DecodedSource`] is that shape. An encoded raster keeps its samples at the
//! depth the file stored them ([`NativeSamples`]), so a 16-bit source reaches
//! the float conversion as 16-bit samples and is never narrowed to bytes on
//! the way. The conversion into the working space is a separate step,
//! [`EncodedRaster::to_working`] for a whole frame or
//! [`EncodedRaster::tile_source`] for the tiled executor, and both read the
//! native samples directly. A RAW source wraps the worker's
//! [`LeasedRawFrame`] unchanged; it enters the working space through
//! [`crate::raw::plan`] and [`crate::raw::develop`], not through this module.
//!
//! Families are enabled one at a time. This build decodes JPEG, PNG, TIFF and WebP
//! through the contract. `image`'s other codecs can be compiled into a
//! workspace build by feature unification (`rawler` enables `image`'s default
//! formats for the worker), so the contract checks the detected format itself
//! and refuses every family it has not enabled, instead of decoding whatever
//! the linked `image` happens to support. PSD is recognised and refused until
//! a tested decoder is chosen.
//!
//! Colour: an embedded profile converts through [`Transform::to_working`], the
//! direction into linear Rec.709. Increment 8 found that the engine clamps
//! negative channels at the working profile's linear curve when that profile
//! is the *source* (`Transform::from_working`). Here the working profile is
//! the destination, and wide-gamut input keeps its negative and above-one
//! Rec.709 values: Display P3 red arrives as (1.2249, -0.0421, -0.0196), which
//! `colour::tests::embedded_profile_is_converted_and_recorded` and the
//! acceptance test both check.
//!
//! TIFF's profile: `image` 0.25.10's TIFF decoder returns no ICC profile
//! (`tests/tiff_probe.rs` records that), so this module reads tag 34675 from
//! the first image file directory itself. A tag that is present but cannot be
//! read is refused, never dropped.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use fotella_core::{MemoryError, MemoryGovernor, MemoryKind, MemoryLease};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use crate::colour::{ColourError, Profile, ProfileInfo, SourceColour, Transform};
use crate::error::{ImageError, Result};
use crate::linear::{decode_table, srgb_decode, LinearImage};
use crate::raw::LeasedRawFrame;
use crate::tiled::{TileSource, TiledImageError};

/// The decoder family that produced a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceFamily {
    /// JPEG through `image`'s `jpeg` feature.
    Jpeg,
    /// PNG through `image`'s `png` feature.
    Png,
    /// Baseline TIFF through `image`'s `tiff` feature.
    Tiff,
    /// WebP through `image`'s `webp` feature.
    WebP,
    /// HEIC / HEIF ISO-BMFF still images.
    Heif,
    /// Camera RAW through the isolated `fotella-raw-worker`.
    Raw,
}

impl SourceFamily {
    /// The decode node's name in the backend report.
    pub fn decode_node_name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG decode",
            Self::Png => "PNG decode",
            Self::Tiff => "TIFF decode",
            Self::WebP => "WebP decode",
            Self::Heif => "HEIF decode",
            Self::Raw => "RAW decode",
        }
    }
}

/// What described the source's colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputColour {
    /// An encoded raster: an embedded profile, or sRGB assumed and recorded.
    Raster(SourceColour),
    /// Camera RGB, described by the RAW file's colour matrices.
    Camera {
        /// Camera make as encoded in the file.
        make: String,
        /// Camera model as encoded in the file.
        model: String,
        /// How many illuminant matrices the file carried.
        matrices: usize,
    },
}

impl InputColour {
    /// The raster descriptor export records, when this is a raster.
    pub fn source_colour(&self) -> Option<&SourceColour> {
        match self {
            Self::Raster(c) => Some(c),
            Self::Camera { .. } => None,
        }
    }
}

/// The metadata every decoder reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceMetadata {
    /// The family that decoded the file.
    pub family: SourceFamily,
    /// Width in pixels. In display order when `orientation_applied`.
    pub width: u32,
    /// Height in pixels. In display order when `orientation_applied`.
    pub height: u32,
    /// The EXIF orientation, `1..=8`.
    pub orientation: u8,
    /// Whether the samples are already in display order. Rasters apply the
    /// orientation at decode; a RAW frame is in sensor order and the develop
    /// applies it.
    pub orientation_applied: bool,
    /// Significant bits per sample as stored: 8 or 16 for a raster.
    pub bits_per_sample: u8,
    /// Channels per pixel, alpha included.
    pub channels: u8,
    /// Whether one channel is straight alpha.
    pub alpha: bool,
    /// The input colour descriptor.
    pub colour: InputColour,
}

/// An embedded preview the file carried, as sRGB RGBA8. No family in this
/// build returns one; the field exists so a family that does has a place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedPreview {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major RGBA8.
    pub rgba: Vec<u8>,
}

/// What kind of decision a diagnostic records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// The file did not say, and the decoder chose a reading.
    Assumption,
    /// The preferred path could not run, and a named alternative did.
    Fallback,
}

/// One assumption or fallback, in words a report can print.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Assumption or fallback.
    pub kind: DiagnosticKind,
    /// What was assumed or what fell back, and why.
    pub text: String,
}

impl Diagnostic {
    fn assumption(text: impl Into<String>) -> Self {
        Self {
            kind: DiagnosticKind::Assumption,
            text: text.into(),
        }
    }
}

/// Raster samples at the depth the file stored them, interleaved, in display
/// order.
#[derive(Clone, PartialEq, Eq)]
pub enum NativeSamples {
    /// 8 bits per sample.
    U8(Vec<u8>),
    /// 16 bits per sample.
    U16(Vec<u16>),
}

impl std::fmt::Debug for NativeSamples {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::U8(v) => write!(f, "U8({} samples)", v.len()),
            Self::U16(v) => write!(f, "U16({} samples)", v.len()),
        }
    }
}

impl NativeSamples {
    fn capacity_bytes(&self) -> u64 {
        match self {
            Self::U8(v) => v.capacity() as u64,
            Self::U16(v) => v.capacity() as u64 * 2,
        }
    }
}

/// An encoded raster: native samples and the profile that describes them.
pub struct EncodedRaster {
    path: PathBuf,
    width: u32,
    height: u32,
    channels: u8,
    samples: NativeSamples,
    // Boxed: a parsed profile is about 2.7 KB inline.
    profile: Option<Box<Profile>>,
    lease: Option<MemoryLease>,
}

impl std::fmt::Debug for EncodedRaster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncodedRaster")
            .field("path", &self.path)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("channels", &self.channels)
            .field("samples", &self.samples)
            .field("profile", &self.profile.as_deref().map(Profile::info))
            .field("leased_bytes", &self.leased_bytes())
            .finish()
    }
}

/// The decoded pixels: an encoded raster or a linear RAW frame.
#[derive(Debug)]
pub enum SourcePixels {
    /// JPEG, PNG or TIFF samples at native depth.
    EncodedRaster(EncodedRaster),
    /// The RAW worker's frame, leased, in sensor order.
    LinearRaw(LeasedRawFrame),
}

/// The one result every still decoder returns.
#[derive(Debug)]
pub struct DecodedSource {
    /// Dimensions, orientation, depth, alpha and input colour.
    pub metadata: SourceMetadata,
    /// The pixels.
    pub pixels: SourcePixels,
    /// An embedded preview, when the family returns one.
    pub preview: Option<EmbeddedPreview>,
    /// The assumptions and fallbacks the decode made.
    pub diagnostics: Vec<Diagnostic>,
}

impl DecodedSource {
    /// The encoded raster, when this is one.
    pub fn raster(&self) -> Option<&EncodedRaster> {
        match &self.pixels {
            SourcePixels::EncodedRaster(r) => Some(r),
            SourcePixels::LinearRaw(_) => None,
        }
    }

    /// The RAW worker's leased frame, when this is a RAW source. It enters
    /// the working space through [`crate::raw::plan`] and
    /// [`crate::raw::develop`].
    pub fn raw_frame(&self) -> Option<&LeasedRawFrame> {
        match &self.pixels {
            SourcePixels::LinearRaw(f) => Some(f),
            SourcePixels::EncodedRaster(_) => None,
        }
    }

    /// Bytes this source holds under the governor.
    pub fn leased_bytes(&self) -> u64 {
        match &self.pixels {
            SourcePixels::EncodedRaster(r) => r.leased_bytes(),
            SourcePixels::LinearRaw(f) => f.leased_bytes(),
        }
    }

    /// Put the RAW worker's frame behind the contract. The frame and its
    /// lease are kept as the worker returned them; nothing is converted.
    pub fn from_raw(frame: LeasedRawFrame) -> Self {
        let mut diagnostics = Vec::new();
        let orientation = if (1..=8).contains(&frame.orientation) {
            frame.orientation
        } else {
            diagnostics.push(Diagnostic::assumption(
                "the RAW file recorded no orientation; the stored order is displayed",
            ));
            1
        };
        if frame.wb_coeffs[..3].iter().all(|c| c.is_nan()) {
            diagnostics.push(Diagnostic::assumption(
                "the RAW file recorded no as-shot white balance",
            ));
        }
        if frame.color_matrices.is_empty() {
            diagnostics.push(Diagnostic::assumption(
                "the RAW file carries no camera colour matrix",
            ));
        }
        let metadata = SourceMetadata {
            family: SourceFamily::Raw,
            width: frame.width,
            height: frame.height,
            orientation,
            orientation_applied: false,
            bits_per_sample: frame.bits_per_sample.min(u32::from(u8::MAX)) as u8,
            channels: frame.channels.min(u32::from(u8::MAX)) as u8,
            alpha: false,
            colour: InputColour::Camera {
                make: frame.make.clone(),
                model: frame.model.clone(),
                matrices: frame.color_matrices.len(),
            },
        };
        Self {
            metadata,
            pixels: SourcePixels::LinearRaw(frame),
            preview: None,
            diagnostics,
        }
    }
}

/// Pixels per conversion run. The engine converts a run at a time through
/// two fixed scratch buffers, so a conversion never allocates per pixel.
const RUN: usize = 256;

/// Scratch one conversion holds: an RGB `f32` source run and its converted
/// destination.
pub const CONVERSION_SCRATCH_BYTES: u64 = (RUN * 3 * 4 * 2) as u64;

/// Bytes per working pixel: RGBA `f32`.
const WORKING_PIXEL_BYTES: u64 = 16;

enum Conversion {
    AssumedSrgb,
    Icc(Transform),
}

struct RunScratch {
    src: Vec<f32>,
    dst: Vec<f32>,
}

impl RunScratch {
    fn new() -> Self {
        Self {
            src: vec![0.0; RUN * 3],
            dst: vec![0.0; RUN * 3],
        }
    }
}

impl EncodedRaster {
    /// Width in display order.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in display order.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Channels per pixel, alpha included.
    pub fn channels(&self) -> u8 {
        self.channels
    }

    /// The samples at native depth.
    pub fn samples(&self) -> &NativeSamples {
        &self.samples
    }

    /// The embedded profile, when the file had one.
    pub fn profile(&self) -> Option<&Profile> {
        self.profile.as_deref()
    }

    /// Bytes held under the governor: the native samples once decode ends.
    pub fn leased_bytes(&self) -> u64 {
        self.lease.as_ref().map_or(0, MemoryLease::bytes)
    }

    fn conversion(&self) -> std::result::Result<Conversion, ColourError> {
        Ok(match &self.profile {
            None => Conversion::AssumedSrgb,
            Some(p) => Conversion::Icc(Transform::to_working(p)?),
        })
    }

    fn colour_error(&self, source: ColourError) -> ImageError {
        ImageError::Colour {
            path: self.path.clone(),
            source,
        }
    }

    /// Convert into linear Rec.709 under the governor. The working frame and
    /// the run scratch are leased before either exists; the scratch lease
    /// returns when the call does, and the frame's lease is returned with it.
    pub fn to_working(&self, governor: &MemoryGovernor) -> Result<(LinearImage, MemoryLease)> {
        let pixels = u64::from(self.width) * u64::from(self.height);
        let refuse = |source| ImageError::Memory {
            path: self.path.clone(),
            source,
        };
        let frame_bytes = pixels.checked_mul(WORKING_PIXEL_BYTES).ok_or(refuse(
            MemoryError::ArithmeticOverflow {
                context: "working frame lease",
            },
        ))?;
        let frame = governor
            .try_acquire(MemoryKind::CpuPixels, frame_bytes)
            .map_err(refuse)?;
        let _scratch = governor
            .try_acquire(MemoryKind::CpuScratch, CONVERSION_SCRATCH_BYTES)
            .map_err(refuse)?;
        let image = self.to_working_unleased()?;
        debug_assert_eq!(
            image.pixels().len() as u64 * WORKING_PIXEL_BYTES,
            frame_bytes
        );
        Ok((image, frame))
    }

    /// [`Self::to_working`] without the governor, for the ungoverned
    /// [`crate::decode_working_bytes`] entry point.
    pub(crate) fn to_working_unleased(&self) -> Result<LinearImage> {
        let conversion = self.conversion().map_err(|e| self.colour_error(e))?;
        let count = self.width as usize * self.height as usize;
        let mut out = vec![[0.0f32; 4]; count];
        let mut scratch = RunScratch::new();
        convert_run(self, &conversion, 0, &mut out, &mut scratch)
            .map_err(|e| self.colour_error(e))?;
        LinearImage::from_linear_rgba(self.width, self.height, out).map_err(|e| {
            self.colour_error(ColourError::Transform {
                reason: e.to_string(),
            })
        })
    }

    /// A tile source over the native samples for the tiled and contiguous
    /// executor paths. Each tile's rows convert straight from the native
    /// samples, so no 8-bit or whole-frame copy sits between the file and the
    /// executor.
    pub fn tile_source(&self) -> Result<RasterTileSource<'_>> {
        Ok(RasterTileSource {
            raster: self,
            conversion: self.conversion().map_err(|e| self.colour_error(e))?,
        })
    }
}

/// Channel indices for RGB and alpha in an interleaved pixel of `channels`.
fn layout(channels: usize) -> ([usize; 3], Option<usize>) {
    match channels {
        1 => ([0, 0, 0], None),
        2 => ([0, 0, 0], Some(1)),
        3 => ([0, 1, 2], None),
        _ => ([0, 1, 2], Some(3)),
    }
}

/// Convert `out.len()` pixels starting at pixel `start` into linear RGBA.
///
/// Without a profile the samples take the sRGB transfer exactly as
/// [`LinearImage::from_srgb8`] and [`LinearImage::from_srgb16`] compute it.
/// With one, each sample is normalised by its own maximum (255 or 65535),
/// converted through the profile in runs, and alpha is the sample over its
/// maximum.
fn convert_run(
    raster: &EncodedRaster,
    conversion: &Conversion,
    start: usize,
    out: &mut [[f32; 4]],
    scratch: &mut RunScratch,
) -> std::result::Result<(), ColourError> {
    let ch = raster.channels as usize;
    let (rgb, alpha) = layout(ch);
    match (conversion, &raster.samples) {
        (Conversion::AssumedSrgb, NativeSamples::U8(v)) => {
            let table = decode_table();
            for (k, o) in out.iter_mut().enumerate() {
                let p = &v[(start + k) * ch..(start + k + 1) * ch];
                *o = [
                    table[p[rgb[0]] as usize],
                    table[p[rgb[1]] as usize],
                    table[p[rgb[2]] as usize],
                    alpha.map_or(1.0, |a| p[a] as f32 / 255.0),
                ];
            }
        }
        (Conversion::AssumedSrgb, NativeSamples::U16(v)) => {
            let dec = |s: u16| srgb_decode(s as f64 / 65535.0) as f32;
            for (k, o) in out.iter_mut().enumerate() {
                let p = &v[(start + k) * ch..(start + k + 1) * ch];
                *o = [
                    dec(p[rgb[0]]),
                    dec(p[rgb[1]]),
                    dec(p[rgb[2]]),
                    alpha.map_or(1.0, |a| p[a] as f32 / 65535.0),
                ];
            }
        }
        (Conversion::Icc(transform), samples) => {
            let norm = |i: usize| -> f32 {
                match samples {
                    NativeSamples::U8(v) => f32::from(v[i]) / 255.0,
                    NativeSamples::U16(v) => f32::from(v[i]) / 65535.0,
                }
            };
            let grey = transform.grey_source();
            for (run, chunk) in out.chunks_mut(RUN).enumerate() {
                let first = start + run * RUN;
                let n = chunk.len();
                for k in 0..n {
                    let base = (first + k) * ch;
                    let px = [
                        norm(base + rgb[0]),
                        norm(base + rgb[1]),
                        norm(base + rgb[2]),
                    ];
                    if grey {
                        if px[0] != px[1] || px[1] != px[2] {
                            return Err(ColourError::GreyProfileOnColourPixels);
                        }
                        scratch.src[k] = px[0];
                    } else {
                        scratch.src[k * 3..k * 3 + 3].copy_from_slice(&px);
                    }
                }
                if grey {
                    transform.convert_grey_flat(&scratch.src[..n], &mut scratch.dst[..n * 3])?;
                } else {
                    transform.convert_flat(&scratch.src[..n * 3], &mut scratch.dst[..n * 3])?;
                }
                for (k, o) in chunk.iter_mut().enumerate() {
                    let a = alpha.map_or(1.0, |a| norm((first + k) * ch + a).clamp(0.0, 1.0));
                    *o = [
                        scratch.dst[k * 3],
                        scratch.dst[k * 3 + 1],
                        scratch.dst[k * 3 + 2],
                        a,
                    ];
                }
            }
        }
    }
    Ok(())
}

/// A [`TileSource`] over an [`EncodedRaster`]'s native samples.
pub struct RasterTileSource<'a> {
    raster: &'a EncodedRaster,
    conversion: Conversion,
}

impl TileSource for RasterTileSource<'_> {
    fn dimensions(&self) -> (u32, u32) {
        (self.raster.width, self.raster.height)
    }

    /// The conversion run scratch, allocated per tile.
    fn scratch_bytes(&self, _edge: u32) -> std::result::Result<u64, TiledImageError> {
        Ok(CONVERSION_SCRATCH_BYTES)
    }

    fn fill_tile(
        &mut self,
        edge: u32,
        tx: u32,
        ty: u32,
        interior_w: usize,
        interior_h: usize,
        tile: &mut [[f32; 4]],
    ) -> std::result::Result<(), TiledImageError> {
        let (w, e) = (self.raster.width as usize, edge as usize);
        let (x0, y0) = (tx as usize * e, ty as usize * e);
        let mut scratch = RunScratch::new();
        for row in 0..interior_h {
            let start = (y0 + row) * w + x0;
            convert_run(
                self.raster,
                &self.conversion,
                start,
                &mut tile[row * e..row * e + interior_w],
                &mut scratch,
            )?;
        }
        Ok(())
    }
}

/// The bytes at `offset..offset + len` of a file or buffer, or `None` when
/// they lie outside it.
trait ReadAt {
    fn bytes_at(&mut self, offset: u64, len: usize) -> Option<Vec<u8>>;
}

impl ReadAt for &[u8] {
    fn bytes_at(&mut self, offset: u64, len: usize) -> Option<Vec<u8>> {
        let start = usize::try_from(offset).ok()?;
        self.get(start..start.checked_add(len)?).map(<[u8]>::to_vec)
    }
}

impl ReadAt for std::fs::File {
    fn bytes_at(&mut self, offset: u64, len: usize) -> Option<Vec<u8>> {
        let size = self.metadata().ok()?.len();
        if offset.checked_add(len as u64)? > size {
            return None;
        }
        self.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = vec![0; len];
        self.read_exact(&mut buf).ok()?;
        Some(buf)
    }
}

/// TIFF tag 34675, InterColorProfile.
const TIFF_ICC_TAG: u16 = 34675;
/// The largest ICC profile the TIFF reader accepts: 64 MiB, far above any
/// matrix-shaper or LUT photo profile, so a corrupt count cannot ask for an
/// unbounded read.
const MAX_ICC_BYTES: u64 = 64 << 20;

/// Read the ICC profile from the first image file directory of a classic or
/// BigTIFF file. `Ok(None)` means the directory has no tag 34675. A tag that
/// is present but unreadable is an error, so a declared profile is never
/// silently dropped.
fn tiff_icc(src: &mut impl ReadAt) -> std::result::Result<Option<Vec<u8>>, String> {
    let head = src
        .bytes_at(0, 16)
        .or_else(|| src.bytes_at(0, 8))
        .ok_or("TIFF header truncated")?;
    let le = match &head[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Err("not a TIFF byte-order mark".into()),
    };
    let u16_of = |b: &[u8]| {
        let a = [b[0], b[1]];
        if le {
            u16::from_le_bytes(a)
        } else {
            u16::from_be_bytes(a)
        }
    };
    let u32_of = |b: &[u8]| {
        let a = [b[0], b[1], b[2], b[3]];
        if le {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        }
    };
    let u64_of = |b: &[u8]| {
        let mut a = [0u8; 8];
        a.copy_from_slice(&b[..8]);
        if le {
            u64::from_le_bytes(a)
        } else {
            u64::from_be_bytes(a)
        }
    };
    let big = match u16_of(&head[2..4]) {
        42 => false,
        43 if head.len() >= 16 => true,
        other => return Err(format!("TIFF magic {other} is neither classic nor BigTIFF")),
    };
    let (ifd, count_len, entry_len) = if big {
        (u64_of(&head[8..16]), 8usize, 20usize)
    } else {
        (u64::from(u32_of(&head[4..8])), 2, 12)
    };
    let count_bytes = src
        .bytes_at(ifd, count_len)
        .ok_or("IFD 0 lies outside the file")?;
    let entries = if big {
        u64_of(&count_bytes)
    } else {
        u64::from(u16_of(&count_bytes))
    };
    let table_len = entries
        .checked_mul(entry_len as u64)
        .filter(|n| *n <= 1 << 24)
        .ok_or("IFD 0 entry count is implausible")?;
    let table = src
        .bytes_at(ifd + count_len as u64, table_len as usize)
        .ok_or("IFD 0 entries lie outside the file")?;
    for e in table.chunks_exact(entry_len) {
        if u16_of(&e[0..2]) != TIFF_ICC_TAG {
            continue;
        }
        let kind = u16_of(&e[2..4]);
        // BYTE (1) or UNDEFINED (7): one byte per count.
        if kind != 1 && kind != 7 {
            return Err(format!(
                "ICC tag 34675 has field type {kind}, not BYTE or UNDEFINED"
            ));
        }
        let (len, inline, value) = if big {
            (u64_of(&e[4..12]), 8u64, &e[12..20])
        } else {
            (u64::from(u32_of(&e[4..8])), 4u64, &e[8..12])
        };
        if len > MAX_ICC_BYTES {
            return Err(format!("ICC tag 34675 declares {len} bytes"));
        }
        if len <= inline {
            return Ok(Some(value[..len as usize].to_vec()));
        }
        let offset = if big {
            u64_of(value)
        } else {
            u64::from(u32_of(value))
        };
        return src
            .bytes_at(offset, len as usize)
            .map(Some)
            .ok_or_else(|| "ICC tag 34675 points outside the file".into());
    }
    Ok(None)
}

/// The PSD signature.
fn is_psd(head: &[u8]) -> bool {
    head.starts_with(b"8BPS")
}

fn psd_refusal(path: &Path) -> ImageError {
    ImageError::UnsupportedFormat {
        path: path.to_path_buf(),
        format: "PSD".into(),
        reason: "PSD stays recognised but unsupported until a tested decoder is chosen".into(),
    }
}

/// The contract family for a detected format, or the refusal.
fn family_of(format: Option<ImageFormat>, path: &Path) -> Result<SourceFamily> {
    match format {
        Some(ImageFormat::Jpeg) => Ok(SourceFamily::Jpeg),
        Some(ImageFormat::Png) => Ok(SourceFamily::Png),
        Some(ImageFormat::Tiff) => Ok(SourceFamily::Tiff),
        Some(ImageFormat::WebP) => Ok(SourceFamily::WebP),
        Some(other) => Err(ImageError::UnsupportedFormat {
            path: path.to_path_buf(),
            format: format!("{other:?}"),
            reason: "the decoder contract enables JPEG, PNG, TIFF and WebP only".into(),
        }),
        None => Err(ImageError::UnsupportedFormat {
            path: path.to_path_buf(),
            format: "unknown".into(),
            reason: "the bytes match no format the decoder contract enables".into(),
        }),
    }
}

fn profile_of(icc: Option<Vec<u8>>, path: &Path) -> Result<Option<Profile>> {
    icc.as_deref()
        .map(Profile::parse)
        .transpose()
        .map_err(|source| ImageError::Colour {
            path: path.to_path_buf(),
            source,
        })
}

/// Decode a JPEG, PNG or TIFF file from bytes in memory, without the
/// governor. [`decode_source_file_governed`] is the governed entry point.
pub fn decode_source_bytes(bytes: &[u8], path: impl Into<PathBuf>) -> Result<DecodedSource> {
    decode_inner(bytes, path.into(), None)
}

/// Decode a JPEG, PNG, TIFF or WebP file under the shared memory governor.
///
/// The header is read first for the dimensions and native layout, and the
/// decode's buffers are leased before any of them is allocated: the file's
/// bytes, the native decoded frame, and an orientation copy of it, so
/// `file + 2 x native bytes per pixel x pixels`. Once decode returns only the
/// native samples are alive, and the lease shrinks to their capacity and
/// stays with the returned raster. The decode holds the governor's job lock
/// shared.
pub fn decode_source_file_governed(
    path: impl AsRef<Path>,
    governor: &MemoryGovernor,
) -> Result<DecodedSource> {
    let _job = governor.shared_job();
    decode_source_file_leased(path.as_ref(), &|bound| {
        governor.try_acquire(MemoryKind::Decode, bound)
    })
}

/// [`decode_source_file_governed`] under an admission permit. The decode's
/// lease is drawn from the permit's reservation, so it is not counted a
/// second time, and a bound past the reservation is a memory refusal. No job
/// guard is taken: the caller's permit already covers the job, and a decode
/// beneath it cannot queue behind a waiting exclusive job. The returned
/// raster keeps its lease, which keeps the reservation accounted on the
/// permit's governor until the raster drops.
pub fn decode_source_file_admitted(
    path: impl AsRef<Path>,
    permit: &fotella_core::cancel::AdmissionPermit,
) -> Result<DecodedSource> {
    decode_source_file_leased(path.as_ref(), &|bound| {
        permit.lease(MemoryKind::Decode, bound)
    })
}

/// The decode shared by the governed and admitted entry points; `lease` takes
/// the decode bound.
fn decode_source_file_leased(
    path: &Path,
    lease: &dyn Fn(u64) -> std::result::Result<MemoryLease, MemoryError>,
) -> Result<DecodedSource> {
    let mut file = std::fs::File::open(path).map_err(|e| ImageError::io(path, e))?;
    let file_bytes = file.metadata().map_err(|e| ImageError::io(path, e))?.len();
    if file.bytes_at(0, 4).is_some_and(|h| is_psd(&h)) {
        return Err(psd_refusal(path));
    }
    let (family, width, height, native) =
        if file.bytes_at(0, 64).is_some_and(|h| {
            crate::ext::detect_kind(&h) == Some(crate::ext::DetectedKind::Heif)
        }) {
            let bytes = std::fs::read(path).map_err(|e| ImageError::io(path, e))?;
            let header = crate::heif::parse_heif_header(&bytes, path)?;
            (SourceFamily::Heif, header.width, header.height, 4u64)
        } else {
            let reader = ImageReader::open(path)
                .map_err(|e| ImageError::io(path, e))?
                .with_guessed_format()
                .map_err(|e| ImageError::io(path, e))?;
            let family = family_of(reader.format(), path)?;
            let decoder = reader
                .into_decoder()
                .map_err(|e| ImageError::decode(path, e))?;
            let (w, h) = decoder.dimensions();
            (
                family,
                w,
                h,
                u64::from(decoder.color_type().bytes_per_pixel()),
            )
        };
    let refuse = |source| ImageError::Memory {
        path: path.to_path_buf(),
        source,
    };
    let bound =
        source_decode_memory_bound(family, width, height, native, file_bytes).map_err(refuse)?;
    let lease = lease(bound).map_err(refuse)?;
    let bytes = std::fs::read(path).map_err(|e| ImageError::io(path, e))?;
    let mut source = decode_inner(&bytes, path.to_path_buf(), Some(lease))?;
    drop(bytes);
    if let SourcePixels::EncodedRaster(r) = &mut source.pixels {
        let held = r.samples.capacity_bytes().min(bound);
        if let Some(lease) = r.lease.as_mut() {
            lease.shrink_to(held);
        }
    }
    Ok(source)
}

/// Bound the allocations held during native source decode, including the
/// returned raster. Other families retain the existing output-plus-orientation
/// estimate. WebP additionally reserves 4 bytes per pixel for decoder frame
/// scratch and 4 for its possible animation canvas. These terms conservatively
/// cover opaque lossless decode (3-byte output + 4-byte RGBA scratch), as well
/// as animation (output + up to 4-byte frame + 4-byte canvas). The base two
/// native buffers cover decoder output/retained samples and a simultaneous
/// orientation copy.
fn source_decode_memory_bound(
    family: SourceFamily,
    width: u32,
    height: u32,
    native_bytes_per_pixel: u64,
    file_bytes: u64,
) -> std::result::Result<u64, MemoryError> {
    let pixels = u64::from(width) * u64::from(height);
    let context = "source decode lease";
    let base_per_pixel = native_bytes_per_pixel
        .checked_mul(2)
        .ok_or(MemoryError::ArithmeticOverflow { context })?;
    let per_pixel = if family == SourceFamily::WebP {
        base_per_pixel
            .checked_add(8)
            .ok_or(MemoryError::ArithmeticOverflow { context })?
    } else {
        base_per_pixel
    };
    pixels
        .checked_mul(per_pixel)
        .and_then(|bytes| bytes.checked_add(file_bytes))
        .ok_or(MemoryError::ArithmeticOverflow { context })
}

fn decode_inner(bytes: &[u8], path: PathBuf, lease: Option<MemoryLease>) -> Result<DecodedSource> {
    if is_psd(bytes) {
        return Err(psd_refusal(&path));
    }
    if crate::ext::detect_kind(bytes) == Some(crate::ext::DetectedKind::Heif) {
        let header = crate::heif::parse_heif_header(bytes, &path)?;
        let decoded = crate::heif::decode_heif_bytes(bytes, &path)?;
        let profile = profile_of(header.icc, &path)?;
        let mut diagnostics = Vec::new();
        let colour = match &profile {
            Some(p) => SourceColour::Embedded(p.info().clone()),
            None => {
                diagnostics.push(Diagnostic::assumption(
                    "no embedded ICC profile; the samples are taken as sRGB",
                ));
                SourceColour::AssumedSrgb
            }
        };
        let metadata = SourceMetadata {
            family: SourceFamily::Heif,
            width: decoded.width,
            height: decoded.height,
            orientation: 1,
            orientation_applied: true,
            bits_per_sample: 8,
            channels: 4,
            alpha: true,
            colour: InputColour::Raster(colour),
        };
        return Ok(DecodedSource {
            metadata,
            pixels: SourcePixels::EncodedRaster(EncodedRaster {
                path,
                width: decoded.width,
                height: decoded.height,
                channels: 4,
                samples: NativeSamples::U8(decoded.rgba),
                profile: profile.map(Box::new),
                lease,
            }),
            preview: None,
            diagnostics,
        });
    }
    let reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| ImageError::io(&path, e))?;
    let family = family_of(reader.format(), &path)?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| ImageError::decode(&path, e))?;
    let icc = match family {
        SourceFamily::Tiff => tiff_icc(&mut &bytes[..]).map_err(|reason| ImageError::Colour {
            path: path.clone(),
            source: ColourError::Malformed { reason },
        })?,
        _ => decoder
            .icc_profile()
            .map_err(|e| ImageError::decode(&path, e))?,
    };
    let profile = profile_of(icc, &path)?;
    let orientation = decoder
        .orientation()
        .map_err(|e| ImageError::decode(&path, e))?;
    let mut dynimg =
        DynamicImage::from_decoder(decoder).map_err(|e| ImageError::decode(&path, e))?;
    dynimg.apply_orientation(orientation);
    let (width, height) = (dynimg.width(), dynimg.height());
    let (samples, channels, bits) = match dynimg {
        DynamicImage::ImageLuma8(b) => (NativeSamples::U8(b.into_raw()), 1, 8),
        DynamicImage::ImageLumaA8(b) => (NativeSamples::U8(b.into_raw()), 2, 8),
        DynamicImage::ImageRgb8(b) => (NativeSamples::U8(b.into_raw()), 3, 8),
        DynamicImage::ImageRgba8(b) => (NativeSamples::U8(b.into_raw()), 4, 8),
        DynamicImage::ImageLuma16(b) => (NativeSamples::U16(b.into_raw()), 1, 16),
        DynamicImage::ImageLumaA16(b) => (NativeSamples::U16(b.into_raw()), 2, 16),
        DynamicImage::ImageRgb16(b) => (NativeSamples::U16(b.into_raw()), 3, 16),
        DynamicImage::ImageRgba16(b) => (NativeSamples::U16(b.into_raw()), 4, 16),
        other => {
            return Err(ImageError::UnsupportedFormat {
                path,
                format: format!("{family:?} {:?}", other.color()),
                reason: "floating-point samples carry no declared transfer; refused until a fixture settles their reading".into(),
            })
        }
    };
    let mut diagnostics = Vec::new();
    let colour = match &profile {
        Some(p) => SourceColour::Embedded(p.info().clone()),
        None => {
            diagnostics.push(Diagnostic::assumption(
                "no embedded ICC profile; the samples are taken as sRGB",
            ));
            SourceColour::AssumedSrgb
        }
    };
    if family == SourceFamily::Tiff {
        diagnostics.push(Diagnostic::assumption(
            "only the first TIFF image (IFD 0) is decoded",
        ));
    }
    let metadata = SourceMetadata {
        family,
        width,
        height,
        orientation: orientation.to_exif(),
        orientation_applied: true,
        bits_per_sample: bits,
        channels,
        alpha: channels == 2 || channels == 4,
        colour: InputColour::Raster(colour),
    };
    Ok(DecodedSource {
        metadata,
        pixels: SourcePixels::EncodedRaster(EncodedRaster {
            path,
            width,
            height,
            channels,
            samples,
            profile: profile.map(Box::new),
            lease,
        }),
        preview: None,
        diagnostics,
    })
}

/// What a header read declares about a file, without decoding pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFacts {
    /// The family the bytes belong to.
    pub family: SourceFamily,
    /// Width as stored.
    pub width: u32,
    /// Height as stored.
    pub height: u32,
    /// Significant bits per sample.
    pub bits_per_sample: u8,
    /// Channels per pixel.
    pub channels: u8,
    /// The declared colour.
    pub colour: DeclaredColour,
}

/// The colour a file declares in its header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeclaredColour {
    /// An embedded profile that parsed.
    Embedded(ProfileInfo),
    /// No profile; decode will assume sRGB.
    None,
    /// A profile is present and Fotella refuses it; decode will fail.
    Refused(String),
}

impl DeclaredColour {
    /// The catalog's text for this fact.
    pub fn label(&self) -> String {
        match self {
            Self::Embedded(info) => format!(
                "embedded ICC: {} (ICC {}.{}, {} bytes, digest {:016x})",
                info.description.as_deref().unwrap_or("no description"),
                info.version.0,
                info.version.1,
                info.len,
                info.digest
            ),
            Self::None => "none declared; decode assumes sRGB".into(),
            Self::Refused(reason) => format!("refused: {reason}"),
        }
    }
}

/// Read a file's header for the catalog: family, stored dimensions, depth,
/// channels and declared colour. Pixels are not decoded. A TIFF's profile is
/// read by seeking to tag 34675, not by reading the whole file.
pub fn probe_source_file(path: impl AsRef<Path>) -> Result<SourceFacts> {
    let path = path.as_ref();
    let mut file = std::fs::File::open(path).map_err(|e| ImageError::io(path, e))?;
    if file.bytes_at(0, 4).is_some_and(|h| is_psd(&h)) {
        return Err(psd_refusal(path));
    }
    if file
        .bytes_at(0, 64)
        .is_some_and(|h| crate::ext::detect_kind(&h) == Some(crate::ext::DetectedKind::Heif))
    {
        let bytes = std::fs::read(path).map_err(|e| ImageError::io(path, e))?;
        let header = crate::heif::parse_heif_header(&bytes, path)?;
        let colour = match header.icc {
            None => DeclaredColour::None,
            Some(icc_bytes) => match Profile::parse(&icc_bytes) {
                Ok(p) => DeclaredColour::Embedded(p.info().clone()),
                Err(e) => DeclaredColour::Refused(e.to_string()),
            },
        };
        return Ok(SourceFacts {
            family: SourceFamily::Heif,
            width: header.width,
            height: header.height,
            bits_per_sample: header.bits_per_sample,
            channels: 4,
            colour,
        });
    }
    let reader = ImageReader::open(path)
        .map_err(|e| ImageError::io(path, e))?
        .with_guessed_format()
        .map_err(|e| ImageError::io(path, e))?;
    let family = family_of(reader.format(), path)?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| ImageError::decode(path, e))?;
    let (width, height) = decoder.dimensions();
    let ct = decoder.color_type();
    let channels = ct.channel_count();
    let bits = (ct.bytes_per_pixel() / channels) * 8;
    let icc = match family {
        SourceFamily::Tiff => tiff_icc(&mut file),
        _ => decoder.icc_profile().map_err(|e| e.to_string()),
    };
    let colour = match icc {
        Err(reason) => DeclaredColour::Refused(reason),
        Ok(None) => DeclaredColour::None,
        Ok(Some(bytes)) => match Profile::parse(&bytes) {
            Ok(p) => DeclaredColour::Embedded(p.info().clone()),
            Err(e) => DeclaredColour::Refused(e.to_string()),
        },
    };
    Ok(SourceFacts {
        family,
        width,
        height,
        bits_per_sample: bits,
        channels,
        colour,
    })
}

/// What kind of media a file is, as the catalog records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    /// An encoded still raster.
    Still,
    /// A camera RAW still.
    Raw,
    /// Timed media, handled by `fotella-video`.
    Video,
}

impl MediaKind {
    /// The catalog's text.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Still => "still",
            Self::Raw => "raw",
            Self::Video => "video",
        }
    }
}

/// What this build can do with a file, as the catalog records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeCapability {
    /// Decodes through the still decoder contract at native depth.
    Contract,
    /// Decodes through the isolated RAW worker.
    RawWorker,
    /// Recognised and kept in the index, but no decoder is enabled.
    RecognisedUnsupported,
    /// Timed media: no decoder in this build.
    VideoUndecoded,
}

impl DecodeCapability {
    /// The catalog's text.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Contract => "contract",
            Self::RawWorker => "raw-worker",
            Self::RecognisedUnsupported => "recognised-unsupported",
            Self::VideoUndecoded => "video-undecoded",
        }
    }
}

/// Extensions the still decoder contract decodes.
pub const CONTRACT_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "tif", "tiff", "webp", "heic", "heif", "hif",
];

/// Video containers recognised for the catalog's media kind. `fotella-video`
/// has no decoder in this build.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "mkv", "avi", "webm", "3gp", "m2ts", "mpeg", "mpg", "mts", "wmv",
];

/// The media kind of an extension (any case, no dot), when it is media.
pub fn media_kind_for_extension(ext: &str) -> Option<MediaKind> {
    let lower = ext.to_ascii_lowercase();
    let e = lower.as_str();
    if crate::RAW_EXTENSIONS.contains(&e) {
        Some(MediaKind::Raw)
    } else if crate::RASTER_EXTENSIONS.contains(&e) {
        Some(MediaKind::Still)
    } else if VIDEO_EXTENSIONS.contains(&e) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// The decode capability of an extension (any case, no dot), when it is
/// media.
pub fn decode_capability_for_extension(ext: &str) -> Option<DecodeCapability> {
    let lower = ext.to_ascii_lowercase();
    Some(match media_kind_for_extension(&lower)? {
        MediaKind::Raw if lower == "mos" => DecodeCapability::RecognisedUnsupported,
        MediaKind::Raw => DecodeCapability::RawWorker,
        MediaKind::Video => DecodeCapability::VideoUndecoded,
        MediaKind::Still if CONTRACT_EXTENSIONS.contains(&lower.as_str()) => {
            DecodeCapability::Contract
        }
        MediaKind::Still => DecodeCapability::RecognisedUnsupported,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::{CfaPattern, ColorMatrix, RawFrame, RawPixels, SampleLayout};
    use image::ImageEncoder;

    fn frame(orientation: u8, wb: [f32; 4], matrices: usize) -> RawFrame {
        RawFrame {
            width: 4,
            height: 2,
            bits_per_sample: 14,
            channels: 1,
            layout: SampleLayout::Cfa(CfaPattern {
                name: "RGGB".into(),
                width: 2,
                height: 2,
                colors: vec![0, 1, 1, 2],
            }),
            black_levels: vec![512.0],
            white_levels: vec![16383],
            wb_coeffs: wb,
            color_matrices: (0..matrices)
                .map(|i| ColorMatrix {
                    illuminant: 17 + 4 * i as u16,
                    xyz_to_cam: vec![1.0; 9],
                })
                .collect(),
            orientation,
            make: "Stub".into(),
            model: "Synthetic".into(),
            pixels: RawPixels::U16((0..8).collect()),
        }
    }

    #[test]
    fn a_raw_frame_enters_the_contract_unchanged_with_its_lease() {
        let governor = MemoryGovernor::new(1 << 20).unwrap();
        let lease = governor.try_acquire(MemoryKind::Decode, 16).unwrap();
        let raw =
            LeasedRawFrame::from_parts_for_test(frame(6, [2.0, 1.0, 1.5, f32::NAN], 2), lease);
        let source = DecodedSource::from_raw(raw);
        assert_eq!(
            source.metadata,
            SourceMetadata {
                family: SourceFamily::Raw,
                width: 4,
                height: 2,
                orientation: 6,
                orientation_applied: false,
                bits_per_sample: 14,
                channels: 1,
                alpha: false,
                colour: InputColour::Camera {
                    make: "Stub".into(),
                    model: "Synthetic".into(),
                    matrices: 2,
                },
            }
        );
        assert!(source.diagnostics.is_empty(), "{:?}", source.diagnostics);
        assert_eq!(source.leased_bytes(), 16);
        let SourcePixels::LinearRaw(f) = &source.pixels else {
            panic!("a RAW frame is LinearRaw")
        };
        assert!(matches!(&f.pixels, RawPixels::U16(v) if *v == (0..8).collect::<Vec<u16>>()));
        drop(source);
        assert!(governor.snapshot().is_settled());
    }

    #[test]
    fn a_raw_frame_missing_facts_says_what_was_assumed() {
        let governor = MemoryGovernor::new(1 << 20).unwrap();
        let lease = governor.try_acquire(MemoryKind::Decode, 16).unwrap();
        let raw = LeasedRawFrame::from_parts_for_test(frame(0, [f32::NAN; 4], 0), lease);
        let source = DecodedSource::from_raw(raw);
        assert_eq!(source.metadata.orientation, 1);
        let texts: Vec<&str> = source.diagnostics.iter().map(|d| d.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "the RAW file recorded no orientation; the stored order is displayed",
                "the RAW file recorded no as-shot white balance",
                "the RAW file carries no camera colour matrix",
            ]
        );
        assert!(source
            .diagnostics
            .iter()
            .all(|d| d.kind == DiagnosticKind::Assumption));
    }

    /// A classic little-endian TIFF header with one IFD at offset 8 holding
    /// the given entries, followed by `tail`.
    fn ifd(entries: &[(u16, u16, u32, u32)], tail: &[u8]) -> Vec<u8> {
        let mut v = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
        v.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            v.extend_from_slice(&tag.to_le_bytes());
            v.extend_from_slice(&kind.to_le_bytes());
            v.extend_from_slice(&count.to_le_bytes());
            v.extend_from_slice(&value.to_le_bytes());
        }
        v.extend_from_slice(&0u32.to_le_bytes());
        v.extend_from_slice(tail);
        v
    }

    #[test]
    fn the_tiff_icc_reader_finds_refuses_and_bounds_the_tag() {
        // One entry: the table ends at 8 + 2 + 12 + 4 = 26; the profile
        // follows it.
        let profile = b"ICC-BYTES-HERE".to_vec();
        let found = ifd(&[(TIFF_ICC_TAG, 7, profile.len() as u32, 26)], &profile);
        assert_eq!(tiff_icc(&mut &found[..]), Ok(Some(profile.clone())));

        let inline = ifd(&[(TIFF_ICC_TAG, 1, 3, u32::from_le_bytes(*b"abc\0"))], &[]);
        assert_eq!(tiff_icc(&mut &inline[..]), Ok(Some(b"abc".to_vec())));

        let absent = ifd(&[(256, 4, 1, 1)], &[]);
        assert_eq!(tiff_icc(&mut &absent[..]), Ok(None));

        let outside = ifd(&[(TIFF_ICC_TAG, 7, 4000, 26)], &profile);
        assert_eq!(
            tiff_icc(&mut &outside[..]),
            Err("ICC tag 34675 points outside the file".into())
        );

        let wrong_type = ifd(&[(TIFF_ICC_TAG, 3, 20, 26)], &profile);
        assert!(tiff_icc(&mut &wrong_type[..])
            .unwrap_err()
            .contains("field type 3"));

        let huge = ifd(&[(TIFF_ICC_TAG, 7, u32::MAX, 26)], &profile);
        assert!(tiff_icc(&mut &huge[..]).unwrap_err().contains("declares"));

        // The same bytes read big-endian put IFD 0 out of range.
        let mut big_endian = found.clone();
        big_endian[0..2].copy_from_slice(b"MM");
        assert!(tiff_icc(&mut &big_endian[..]).is_err());
    }

    #[test]
    fn extensions_project_to_kind_and_capability() {
        let cases = [
            ("JPG", MediaKind::Still, DecodeCapability::Contract),
            ("png", MediaKind::Still, DecodeCapability::Contract),
            ("TIFF", MediaKind::Still, DecodeCapability::Contract),
            ("tif", MediaKind::Still, DecodeCapability::Contract),
            ("jfif", MediaKind::Still, DecodeCapability::Contract),
            (
                "psd",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            ("webp", MediaKind::Still, DecodeCapability::Contract),
            ("heic", MediaKind::Still, DecodeCapability::Contract),
            ("heif", MediaKind::Still, DecodeCapability::Contract),
            (
                "avif",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "jxl",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "psb",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "exr",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "hdr",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "pfm",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "pnm",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "pbm",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "pgm",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "ppm",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "pam",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "qoi",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "pcx",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            (
                "ico",
                MediaKind::Still,
                DecodeCapability::RecognisedUnsupported,
            ),
            ("dng", MediaKind::Raw, DecodeCapability::RawWorker),
            ("CR3", MediaKind::Raw, DecodeCapability::RawWorker),
            ("CRW", MediaKind::Raw, DecodeCapability::RawWorker),
            (
                "mos",
                MediaKind::Raw,
                DecodeCapability::RecognisedUnsupported,
            ),
            ("mov", MediaKind::Video, DecodeCapability::VideoUndecoded),
            ("3GP", MediaKind::Video, DecodeCapability::VideoUndecoded),
            ("m2ts", MediaKind::Video, DecodeCapability::VideoUndecoded),
            ("mpeg", MediaKind::Video, DecodeCapability::VideoUndecoded),
            ("mpg", MediaKind::Video, DecodeCapability::VideoUndecoded),
            ("mts", MediaKind::Video, DecodeCapability::VideoUndecoded),
            ("wmv", MediaKind::Video, DecodeCapability::VideoUndecoded),
        ];
        for (ext, kind, cap) in cases {
            assert_eq!(media_kind_for_extension(ext), Some(kind), "{ext}");
            assert_eq!(decode_capability_for_extension(ext), Some(cap), "{ext}");
        }
        assert_eq!(media_kind_for_extension("txt"), None);
        for e in CONTRACT_EXTENSIONS {
            assert!(crate::DECODABLE_EXTENSIONS.contains(e), "{e}");
        }
    }

    #[test]
    fn every_video_extension_is_catalogued_as_video() {
        for ext in VIDEO_EXTENSIONS {
            assert_eq!(
                media_kind_for_extension(ext),
                Some(MediaKind::Video),
                "{ext}"
            );
            assert_eq!(
                decode_capability_for_extension(ext),
                Some(DecodeCapability::VideoUndecoded),
                "{ext}"
            );
        }
    }

    #[test]
    fn webp_is_a_contract_family() {
        assert_eq!(
            family_of(Some(ImageFormat::WebP), Path::new("x.webp")).unwrap(),
            SourceFamily::WebP
        );
        assert_eq!(SourceFamily::WebP.decode_node_name(), "WebP decode");
    }

    #[test]
    fn governed_webp_source_uses_the_conservative_decoder_peak_bound() {
        let mut bytes = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
            .write_image(
                &[10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120],
                2,
                2,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "fotella-governed-webp-{}-{nonce}.webp",
            std::process::id()
        ));
        std::fs::write(&path, bytes).unwrap();
        let file_bytes = std::fs::metadata(&path).unwrap().len();

        // WebP reserves two native buffers (decode output/retention and an
        // orientation copy) plus a 4-byte frame buffer and 4-byte animation
        // canvas per pixel. Alpha raises native bytes per pixel from 3 to 4.
        let opaque_bound =
            source_decode_memory_bound(SourceFamily::WebP, 2, 2, 3, file_bytes).unwrap();
        assert_eq!(opaque_bound, file_bytes + 2 * 2 * 14);
        assert_eq!(
            source_decode_memory_bound(SourceFamily::WebP, 2, 2, 4, file_bytes).unwrap(),
            file_bytes + 2 * 2 * 16
        );
        assert_eq!(
            source_decode_memory_bound(SourceFamily::Jpeg, 2, 2, 3, file_bytes).unwrap(),
            file_bytes + 2 * 2 * 6,
            "non-WebP reservation formula remains unchanged"
        );

        let too_small = MemoryGovernor::new(opaque_bound - 1).unwrap();
        assert!(matches!(
            decode_source_file_governed(&path, &too_small),
            Err(ImageError::Memory {
                source: MemoryError::BudgetExceeded {
                    requested_bytes,
                    budget_bytes,
                    ..
                },
                ..
            }) if requested_bytes == opaque_bound && budget_bytes == opaque_bound - 1
        ));

        let exact = MemoryGovernor::new(opaque_bound).unwrap();
        let decoded = decode_source_file_governed(&path, &exact).unwrap();
        assert_eq!(decoded.metadata.family, SourceFamily::WebP);
        assert_eq!((decoded.metadata.width, decoded.metadata.height), (2, 2));
        assert_eq!(decoded.metadata.channels, 3);
        assert_eq!(decoded.leased_bytes(), 12);
        drop(decoded);
        assert!(exact.snapshot().is_settled());
        std::fs::remove_file(path).unwrap();
    }
}
