//! Encode edited pixels as a new JPEG or PNG file, with an explicit per-photo
//! metadata policy and an honest colour profile.
//!
//! Colour rule, from the float RAW pipeline plan, section 3: export converts
//! pixels into the output profile and embeds that profile, so the embedded
//! profile always describes the written pixels. Year one has one output
//! profile, Fotella's built-in sRGB. A source photo's ICC profile is read to
//! convert from, never pasted onto the output. Every export returns a
//! [`ColourRecord`] saying what came in, what went out, and whether pixels
//! were converted.

use std::error::Error;
use std::fmt;
use std::fs::OpenOptions;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::read::ZlibDecoder;
use fotella_core::durable::{
    publish_new_verified, Durability, PublishError, PUBLISH_SCRATCH_BYTES,
};
use fotella_core::{CancelToken, MemoryError, MemoryGovernor, MemoryKind};
use fotella_image::{
    BuiltinProfile, ColourError, LinearImage, Profile, ProfileInfo, SourceColour, TiledImage,
    TiledImageError, Transform,
};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageDecoder, ImageEncoder, ImageReader};

const JPEG_XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const JPEG_EXTENDED_XMP_HEADER: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const JPEG_ICC_HEADER: &[u8] = b"ICC_PROFILE\0";
const JPEG_IPTC_HEADER: &[u8] = b"Photoshop 3.0\0";
const PNG_XMP_KEYWORD: &[u8] = b"XML:com.adobe.xmp";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const OUTPUT_ICC_PROFILE_NAME: &[u8] = b"sRGB IEC61966-2.1";
const MAX_JPEG_ICC_CHUNK: usize = u16::MAX as usize - 2 - 14;
const EXPORT_MARKER_CONTENT: &[u8] = b"fotella-exports v1\n";

/// Directory under an album root where Fotella writes exported photos.
pub const EXPORT_DIR_NAME: &str = "fotella-exports";

/// Marker that distinguishes Fotella's export directory from a user folder
/// with the same name.
pub const EXPORT_MARKER_NAME: &str = ".fotella-exports";

/// Marker name written by this product before it was renamed to Fotella.
///
/// Kept so export directories created by an older build are still recognised
/// and stay excluded from scanning. The scanner reads both names; only the
/// current writer creates [`EXPORT_MARKER_NAME`]. A reader that accepted only
/// the new name would treat every earlier export as a user folder and hide its
/// contents behind a rescan.
pub const LEGACY_EXPORT_MARKER_NAME: &str = ".grainfold-exports";

/// First line of the legacy marker's contents, kept for the same reason.
pub const LEGACY_EXPORT_MARKER_FIRST_LINE: &str = "grainfold-exports v1";

/// The file format to encode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExportFormat {
    /// Lossy JPEG with a fixed quality of 90. Alpha is discarded because JPEG
    /// has no alpha channel.
    Jpeg,
    /// Lossless RGBA PNG.
    Png,
}

/// Select which source metadata is attached to one exported photo.
///
/// The policy governs descriptive metadata only. Under both policies the
/// output embeds the sRGB profile its pixels were converted into; the source
/// photo's own profile is used to convert from and is never copied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MetadataPolicy<'a> {
    /// Omit EXIF, XMP and IPTC. The output still embeds its sRGB profile.
    Strip(&'a Path),
    /// Carry EXIF, XMP and IPTC from the source. The output embeds its sRGB
    /// profile, not the source profile.
    CarryFrom(&'a Path),
}

impl<'a> MetadataPolicy<'a> {
    fn source(self) -> &'a Path {
        match self {
            Self::Strip(source) | Self::CarryFrom(source) => source,
        }
    }
}

/// How the colour space of an export's source was established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceSpace {
    /// Read from the profile the source embedded.
    Measured,
    /// The source embedded no profile, so sRGB was assumed.
    AssumedSrgb,
    /// A camera RAW, taken from camera RGB by its develop recipe's matrix.
    CameraMatrix,
}

/// The per-export colour diagnostic: what the UI reports for one export.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColourRecord {
    /// The profile the source embedded, if it had one.
    pub input_profile: Option<ProfileInfo>,
    /// Whether the source space came from that profile or was assumed.
    pub source_space: SourceSpace,
    /// The profile embedded in the output, which describes its pixels.
    pub export_space: ProfileInfo,
    /// Whether pixel values went through a colour conversion on the way out.
    pub converted: bool,
    /// Whether the folder entry for the published file was confirmed on disk.
    /// A published file whose directory sync failed still exists, so that
    /// case is reported here as `Unconfirmed` and is not an export error.
    pub durability: Durability,
}

/// A recoverable export failure.
#[derive(Debug)]
pub enum ExportError {
    /// The RGBA slice does not contain exactly four bytes per pixel.
    InvalidBufferLength {
        /// Image width supplied by the caller.
        width: u32,
        /// Image height supplied by the caller.
        height: u32,
        /// Required RGBA byte count, if it can be represented as `u64`.
        expected: Option<u64>,
        /// Actual byte count.
        actual: usize,
    },
    /// An export option cannot be honoured by this writer, or is out of
    /// range. Nothing was written.
    OptionUnsupported {
        /// The option's field name.
        option: &'static str,
        /// Why.
        reason: &'static str,
    },
    /// The destination already exists and was left untouched.
    DestinationExists {
        /// Path that export refused to replace.
        path: PathBuf,
    },
    /// The codec rejected the image.
    Encode {
        /// Requested output format.
        format: ExportFormat,
        /// Underlying codec error.
        source: image::ImageError,
    },
    /// Metadata could not be read from the selected source photo.
    MetadataRead {
        /// Source photo whose metadata was requested.
        path: PathBuf,
        /// Underlying image or container error.
        source: image::ImageError,
    },
    /// XMP was present in the source but could not be carried safely.
    XmpRead {
        /// Source photo containing the packet.
        path: PathBuf,
        /// Why the packet could not be read completely.
        reason: &'static str,
    },
    /// An XMP packet cannot be represented by the selected output container.
    XmpEncode {
        /// Requested output format.
        format: ExportFormat,
        /// Why the packet could not be represented.
        reason: &'static str,
    },
    /// An ICC profile was present but could not be read safely.
    IccRead {
        /// Source photo containing the profile.
        path: PathBuf,
        /// Why the profile could not be reconstructed.
        reason: &'static str,
    },
    /// The source embedded an ICC profile Fotella refuses: malformed, or a
    /// colour space or device class it does not convert. Nothing is written.
    IccProfile {
        /// Source photo containing the profile.
        path: PathBuf,
        /// Why the profile was refused.
        source: ColourError,
    },
    /// Converting the pixels into the output profile failed.
    ColourConvert {
        /// The engine's reason.
        source: ColourError,
    },
    /// An ICC profile cannot be represented by the selected output container.
    IccEncode {
        /// Requested output format.
        format: ExportFormat,
        /// Why the profile could not be represented.
        reason: &'static str,
    },
    /// IPTC data was present but could not be read safely.
    IptcRead {
        /// Source photo containing the data.
        path: PathBuf,
        /// Why the data could not be read completely.
        reason: &'static str,
    },
    /// IPTC data cannot be represented by the selected output container.
    IptcEncode {
        /// Requested output format.
        format: ExportFormat,
        /// Why the data could not be represented.
        reason: &'static str,
    },
    /// The destination could not be created or written.
    Io {
        /// Destination path.
        path: PathBuf,
        /// Underlying filesystem error.
        source: std::io::Error,
    },
    /// A tiled frame could not be read during streaming export.
    Tiled {
        /// Underlying tiled store error.
        source: TiledImageError,
    },
    /// The shared memory governor refused a lease during streaming export.
    Memory {
        /// Underlying governor error.
        source: MemoryError,
    },
    /// The file as the device holds it differed from the bytes written, or
    /// could not be read back. Nothing was published.
    Verify {
        /// Destination the export was publishing.
        path: PathBuf,
        /// What differed or failed.
        reason: String,
    },
    /// The staged file did not parse as a complete image of the expected
    /// size. Nothing was published.
    Validate {
        /// Destination the export was publishing.
        path: PathBuf,
        /// What the validator found.
        reason: String,
    },
    /// The volume cannot rename a file into place without replacing what is
    /// there, so nothing was written.
    NoExclusiveRename {
        /// Destination the export was publishing.
        path: PathBuf,
        /// Underlying filesystem error.
        source: std::io::Error,
    },
    /// The export was cancelled before it published.
    Cancelled,
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBufferLength {
                width,
                height,
                expected,
                actual,
            } => match expected {
                Some(expected) => write!(
                    f,
                    "invalid RGBA buffer length for {width}x{height}: expected {expected} bytes, got {actual}"
                ),
                None => write!(
                    f,
                    "RGBA buffer length for {width}x{height} exceeds the supported size; got {actual} bytes"
                ),
            },
            Self::OptionUnsupported { option, reason } => {
                write!(f, "export option {option}: {reason}")
            }
            Self::DestinationExists { path } => {
                write!(f, "export destination already exists: {}", path.display())
            }
            Self::Encode { format, source } => {
                write!(f, "encoding {format:?} export: {source}")
            }
            Self::MetadataRead { path, source } => {
                write!(f, "reading metadata from {}: {source}", path.display())
            }
            Self::XmpRead { path, reason } => {
                write!(f, "reading XMP from {}: {reason}", path.display())
            }
            Self::XmpEncode { format, reason } => {
                write!(f, "encoding XMP in {format:?} export: {reason}")
            }
            Self::IccRead { path, reason } => {
                write!(f, "reading ICC profile from {}: {reason}", path.display())
            }
            Self::IccProfile { path, source } => {
                write!(f, "colour profile of {}: {source}", path.display())
            }
            Self::ColourConvert { source } => {
                write!(f, "converting pixels to the export profile: {source}")
            }
            Self::IccEncode { format, reason } => {
                write!(f, "encoding ICC profile in {format:?} export: {reason}")
            }
            Self::IptcRead { path, reason } => {
                write!(f, "reading IPTC from {}: {reason}", path.display())
            }
            Self::IptcEncode { format, reason } => {
                write!(f, "encoding IPTC in {format:?} export: {reason}")
            }
            Self::Io { path, source } => write!(f, "writing {}: {source}", path.display()),
            Self::Tiled { source } => write!(f, "reading tiled export source: {source}"),
            Self::Memory { source } => write!(f, "memory governor refused export: {source}"),
            Self::Verify { path, reason } => {
                write!(f, "verifying {}: {reason}", path.display())
            }
            Self::Validate { path, reason } => {
                write!(f, "{} failed validation: {reason}", path.display())
            }
            Self::NoExclusiveRename { path, source } => write!(
                f,
                "the volume holding {} cannot publish a file without overwriting an existing one, so nothing was written: {source}",
                path.display()
            ),
            Self::Cancelled => write!(f, "the export was cancelled"),
        }
    }
}

impl Error for ExportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Encode { source, .. } => Some(source),
            Self::MetadataRead { source, .. } => Some(source),
            Self::Io { source, .. } => Some(source),
            Self::IccProfile { source, .. } | Self::ColourConvert { source } => Some(source),
            Self::Tiled { source } => Some(source),
            Self::Memory { source } => Some(source),
            Self::NoExclusiveRename { source, .. } => Some(source),
            Self::InvalidBufferLength { .. }
            | Self::DestinationExists { .. }
            | Self::OptionUnsupported { .. }
            | Self::XmpRead { .. }
            | Self::XmpEncode { .. }
            | Self::IccRead { .. }
            | Self::IccEncode { .. }
            | Self::IptcRead { .. }
            | Self::IptcEncode { .. }
            | Self::Verify { .. }
            | Self::Validate { .. }
            | Self::Cancelled => None,
        }
    }
}

impl From<TiledImageError> for ExportError {
    fn from(source: TiledImageError) -> Self {
        Self::Tiled { source }
    }
}

impl From<MemoryError> for ExportError {
    fn from(source: MemoryError) -> Self {
        Self::Memory { source }
    }
}

/// Map the publisher's failure onto the export's own error kinds. A failure
/// of the writer closure already is an `ExportError` and passes through.
fn publish_error(path: &Path, error: PublishError<ExportError>) -> ExportError {
    let io = |source| ExportError::Io {
        path: path.to_owned(),
        source,
    };
    match error {
        PublishError::DestinationExists(_) => ExportError::DestinationExists {
            path: path.to_owned(),
        },
        PublishError::Write(e) => e,
        PublishError::Flush(e) | PublishError::Publish(e) | PublishError::Stage(e) => io(e),
        PublishError::Verify(e) => ExportError::Verify {
            path: path.to_owned(),
            reason: format!("reading the file back failed: {e}"),
        },
        PublishError::BytesMismatch => ExportError::Verify {
            path: path.to_owned(),
            reason: "the bytes on the device differ from the bytes written".to_owned(),
        },
        PublishError::Validate(reason) => ExportError::Validate {
            path: path.to_owned(),
            reason,
        },
        PublishError::Memory(source) => ExportError::Memory { source },
        PublishError::NoExclusiveRename { path, source } => {
            ExportError::NoExclusiveRename { path, source }
        }
        PublishError::Cancelled => ExportError::Cancelled,
    }
}

/// A job id for the stage name: the process id in the high half and a
/// per-process counter in the low half, so two jobs never share a stage.
fn next_job() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    (u64::from(std::process::id()) << 32) | (COUNTER.fetch_add(1, Ordering::Relaxed) & 0xFFFF_FFFF)
}

/// Return the marked export directory for an album, creating it when needed.
///
/// The marker is created exclusively, so an existing marker is never replaced
/// or changed. The returned path is always
/// `<album_root>/fotella-exports`.
pub fn ensure_export_directory(album_root: &Path) -> Result<PathBuf, ExportError> {
    let export_directory = album_root.join(EXPORT_DIR_NAME);
    std::fs::create_dir_all(&export_directory).map_err(|source| ExportError::Io {
        path: export_directory.clone(),
        source,
    })?;

    let marker = export_directory.join(EXPORT_MARKER_NAME);
    let mut marker_file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
    {
        Ok(file) => file,
        Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
            return Ok(export_directory);
        }
        Err(source) => {
            return Err(ExportError::Io {
                path: marker,
                source,
            });
        }
    };
    marker_file
        .write_all(EXPORT_MARKER_CONTENT)
        .map_err(|source| ExportError::Io {
            path: marker,
            source,
        })?;

    Ok(export_directory)
}

/// Descriptive metadata to write. The colour profile is not part of it: the
/// output profile is chosen by the colour conversion, not by the policy.
#[derive(Default)]
struct Metadata {
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    iptc: Vec<Vec<u8>>,
}

#[derive(Debug)]
struct IccProfile {
    name: Vec<u8>,
    data: Vec<u8>,
}

/// The JPEG quality "Automatic" stands for. Picasa's own Automatic value is
/// unknown (its quality type is a registry value, `FileExportQualityType`, and
/// the number it maps to was never measured), so this is Fotella's long-standing
/// fixed quality of 90, which is also what every export before the Export
/// dialog used.
pub const JPEG_QUALITY_AUTOMATIC: u8 = 90;

/// A caller-supplied text painter: draw the string over an RGBA8 buffer of the
/// given width and height, in place.
pub type WatermarkPainter<'a> = dyn Fn(&mut [u8], u32, u32, &str) + 'a;

/// What the Export dialog asks of one export. [`ExportOptions::default`] is
/// the export of every release before the dialog: no resize, quality 90, no
/// watermark.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportOptions {
    /// Scale so the longer edge is this many pixels, keeping the aspect
    /// ratio. A photo whose long edge is already at or under it is never
    /// scaled up and is written at its own size. `None` keeps the size.
    pub resize_long_edge: Option<u32>,
    /// JPEG quality, `1..=100`. PNG ignores it.
    pub jpeg_quality: u8,
    /// Text drawn bottom right, semi-transparent white over a dark shadow.
    pub watermark: Option<String>,
    /// Name the files `<folder>-001`, `<folder>-002` and so on, in the order
    /// given, instead of keeping their names. See [`numbered_name`].
    pub numbering: bool,
    /// The folder under the export location that receives the files.
    pub folder_name: String,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            resize_long_edge: None,
            jpeg_quality: JPEG_QUALITY_AUTOMATIC,
            watermark: None,
            numbering: false,
            folder_name: String::new(),
        }
    }
}

impl ExportOptions {
    /// Whether these options leave the pixels and the encoding exactly as the
    /// export without options writes them. Naming does not count.
    pub fn is_pixel_default(&self) -> bool {
        self.resize_long_edge.is_none()
            && self.jpeg_quality == JPEG_QUALITY_AUTOMATIC
            && self.watermark.is_none()
    }

    /// Refuse a quality outside `1..=100` and a zero long edge.
    pub fn validate(&self) -> Result<(), ExportError> {
        if !(1..=100).contains(&self.jpeg_quality) {
            return Err(ExportError::OptionUnsupported {
                option: "jpeg_quality",
                reason: "must be 1 to 100",
            });
        }
        if self.resize_long_edge == Some(0) {
            return Err(ExportError::OptionUnsupported {
                option: "resize_long_edge",
                reason: "must be at least 1",
            });
        }
        Ok(())
    }

    /// The streaming writers take quality only.
    fn check_streamable(&self) -> Result<(), ExportError> {
        self.validate()?;
        if self.resize_long_edge.is_some() {
            return Err(ExportError::OptionUnsupported {
                option: "resize_long_edge",
                reason: "the streaming writer cannot resize",
            });
        }
        if self.watermark.is_some() {
            return Err(ExportError::OptionUnsupported {
                option: "watermark",
                reason: "the streaming writer cannot draw text",
            });
        }
        Ok(())
    }
}

/// The name of the `index`th file (1-based) of a numbered export:
/// `<folder>-001.<ext>`. Three digits at least; a thousandth file prints
/// `-1000`.
pub fn numbered_name(folder: &str, index: usize, ext: &str) -> String {
    format!("{}.{ext}", numbered_stem(folder, index))
}

/// [`numbered_name`] without the extension: `<folder>-001`.
pub fn numbered_stem(folder: &str, index: usize) -> String {
    format!("{folder}-{index:03}")
}

/// The size a `width` x `height` photo is written at under a long-edge
/// target: scaled down to it with the aspect ratio kept, or unchanged when the
/// long edge is already at or under it. Never larger than the source.
pub fn resized_dimensions(width: u32, height: u32, long_edge: Option<u32>) -> (u32, u32) {
    let Some(target) = long_edge else {
        return (width, height);
    };
    let long = width.max(height);
    if long <= target || long == 0 {
        return (width, height);
    }
    let scale = |edge: u32| {
        ((u64::from(edge) * u64::from(target) + u64::from(long) / 2) / u64::from(long)).max(1)
            as u32
    };
    (scale(width), scale(height))
}

/// Everything the buffered writer does to the final sRGB pixels before the
/// encoder sees them.
struct Prep<'a> {
    quality: u8,
    resize_long_edge: Option<u32>,
    watermark: Option<(&'a str, &'a WatermarkPainter<'a>)>,
}

impl Prep<'_> {
    /// Pixels untouched, quality 90: the export before options.
    const NONE: Prep<'static> = Prep {
        quality: JPEG_QUALITY_AUTOMATIC,
        resize_long_edge: None,
        watermark: None,
    };

    fn write(
        &self,
        width: u32,
        height: u32,
        rgba: &[u8],
        format: ExportFormat,
        path: &Path,
        metadata: &Metadata,
    ) -> Result<Durability, ExportError> {
        let (w, h) = resized_dimensions(width, height, self.resize_long_edge);
        let resized;
        let (w, h, pixels) = if (w, h) == (width, height) {
            (width, height, rgba)
        } else {
            // Lanczos3, the filter the thumbnail path uses.
            let source = image::RgbaImage::from_raw(width, height, rgba.to_vec())
                .expect("the buffer length was validated");
            resized = image::imageops::resize(&source, w, h, image::imageops::FilterType::Lanczos3)
                .into_raw();
            (w, h, resized.as_slice())
        };
        match self.watermark.filter(|(text, _)| !text.is_empty()) {
            None => write_encoded(w, h, pixels, format, path, metadata, self.quality),
            Some((text, painter)) => {
                let mut marked = pixels.to_vec();
                painter(&mut marked, w, h, text);
                write_encoded(w, h, &marked, format, path, metadata, self.quality)
            }
        }
    }
}

/// The export profile. Year one has exactly one.
fn output_profile() -> &'static Profile {
    Profile::builtin(BuiltinProfile::Srgb)
}

/// Write sRGB-encoded RGBA8 pixels with no source photo to a new file.
///
/// With no source there is no profile to read, so the pixels are taken as
/// sRGB, written unchanged, and described by the embedded sRGB profile.
///
/// The file is staged beside `path`, verified and validated, and then renamed
/// into place without replacing anything. If anything already occupies `path`,
/// this function returns [`ExportError::DestinationExists`] without changing
/// its contents. A volume with no exclusive rename is refused with
/// [`ExportError::NoExclusiveRename`] and nothing is written.
pub fn export_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
) -> Result<ColourRecord, ExportError> {
    validate_buffer(width, height, rgba)?;
    let durability = write_encoded(
        width,
        height,
        rgba,
        format,
        path,
        &Metadata::default(),
        JPEG_QUALITY_AUTOMATIC,
    )?;
    Ok(ColourRecord {
        input_profile: None,
        source_space: SourceSpace::AssumedSrgb,
        export_space: output_profile().info().clone(),
        converted: false,
        durability,
    })
}

/// Write RGBA8 pixels in the source photo's encoding to a new file under a
/// per-photo metadata policy. See [`export_rgba_with_report`], which this
/// calls and whose colour record it discards.
pub fn export_rgba_with_metadata(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
) -> Result<(), ExportError> {
    export_rgba_with_report(width, height, rgba, format, path, metadata).map(|_| ())
}

/// Write RGBA8 pixels in the source photo's encoding (the render-v1 byte
/// path) to a new file, and report what happened to their colour.
///
/// The source photo's embedded profile describes `rgba`: the byte renderer
/// edits encoded values without changing their colour space. If the source
/// has a profile it is validated, the pixels are converted from it into sRGB,
/// and the sRGB profile is embedded. If it has none the pixels are taken as
/// sRGB, written unchanged, and the sRGB profile is embedded. A profile that
/// is malformed or of an unsupported kind is refused with
/// [`ExportError::IccProfile`] and nothing is written. The source profile is
/// never copied onto the output, under either policy.
///
/// `CarryFrom` also carries EXIF, standard XMP, and JPEG Photoshop APP13 IPTC;
/// `Strip` omits them. A present payload is either written or reported as an
/// error; it is never silently dropped.
///
/// In both modes the file is staged beside `path`, verified and validated, and
/// then renamed into place without replacing anything. If anything already
/// occupies `path`, this function returns [`ExportError::DestinationExists`]
/// without changing its contents. A volume with no exclusive rename is refused
/// with [`ExportError::NoExclusiveRename`] and nothing is written.
pub fn export_rgba_with_report(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
) -> Result<ColourRecord, ExportError> {
    export_rgba_prepared(width, height, rgba, format, path, metadata, &Prep::NONE)
}

/// [`export_rgba_with_report`] with the resize, JPEG quality and watermark of
/// `options`. Colour handling is identical: the pixels are converted into
/// sRGB first, and only then resized and watermarked, so the watermark's
/// white is white in the output and the resize runs on the output encoding.
///
/// `painter` draws the watermark text over an RGBA8 buffer. This crate cannot
/// rasterise text (the font stack lives in `fotella-edit`, which depends on
/// this crate), so the caller supplies it. `options.watermark` set with no
/// painter is [`ExportError::OptionUnsupported`]; it is never dropped.
/// `numbering` and `folder_name` are about naming, which the caller does with
/// [`numbered_name`]; they do not change the bytes.
///
/// `options.jpeg_quality` applies to JPEG only; PNG is lossless and ignores it.
#[allow(clippy::too_many_arguments)]
pub fn export_rgba_with_options(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    options: &ExportOptions,
    painter: Option<&WatermarkPainter<'_>>,
) -> Result<ColourRecord, ExportError> {
    options.validate()?;
    let watermark = match (options.watermark.as_deref(), painter) {
        (None, _) => None,
        (Some(text), Some(painter)) => Some((text, painter)),
        (Some(_), None) => {
            return Err(ExportError::OptionUnsupported {
                option: "watermark",
                reason: "no text painter was supplied",
            })
        }
    };
    let prep = Prep {
        quality: options.jpeg_quality,
        resize_long_edge: options.resize_long_edge,
        watermark,
    };
    export_rgba_prepared(width, height, rgba, format, path, metadata, &prep)
}

fn export_rgba_prepared(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    prep: &Prep<'_>,
) -> Result<ColourRecord, ExportError> {
    validate_buffer(width, height, rgba)?;
    let source_path = metadata.source();
    let source_bytes = read_source(source_path)?;
    let source_profile = read_icc_profile(&source_bytes)
        .map_err(|reason| ExportError::IccRead {
            path: source_path.to_owned(),
            reason,
        })?
        .map(|icc| Profile::parse(&icc.data))
        .transpose()
        .map_err(|source| ExportError::IccProfile {
            path: source_path.to_owned(),
            source,
        })?;
    let descriptive = read_descriptive(source_path, &source_bytes, metadata)?;
    let output = output_profile();

    let Some(source_profile) = source_profile else {
        let durability = prep.write(width, height, rgba, format, path, &descriptive)?;
        return Ok(ColourRecord {
            input_profile: None,
            source_space: SourceSpace::AssumedSrgb,
            export_space: output.info().clone(),
            converted: false,
            durability,
        });
    };
    let record = |converted, durability| ColourRecord {
        input_profile: Some(source_profile.info().clone()),
        source_space: SourceSpace::Measured,
        export_space: output.info().clone(),
        converted,
        durability,
    };
    // A source that already embeds Fotella's exact output profile is already
    // in the output encoding; converting would only add rounding.
    if source_profile.icc_bytes() == output.icc_bytes() {
        let durability = prep.write(width, height, rgba, format, path, &descriptive)?;
        return Ok(record(false, durability));
    }
    let transform = Transform::new(&source_profile, output)
        .map_err(|source| ExportError::ColourConvert { source })?;
    let (pixels, _) = rgba.as_chunks::<4>();
    let rgb: Vec<[f32; 3]> = pixels
        .iter()
        .map(|p| [p[0], p[1], p[2]].map(|c| f32::from(c) / 255.0))
        .collect();
    let converted = transform
        .convert_rgb(&rgb)
        .map_err(|source| ExportError::ColourConvert { source })?;
    let out = quantise(&converted, pixels.iter().map(|p| f32::from(p[3]) / 255.0));
    let durability = prep.write(width, height, &out, format, path, &descriptive)?;
    Ok(record(true, durability))
}

/// Write a working-space image (linear Rec.709) to a new file, and report
/// what happened to its colour.
///
/// The pixels are converted from linear Rec.709 into sRGB through the colour
/// engine, clipped to the sRGB gamut at this boundary, rounded to eight bits,
/// and written with the sRGB profile embedded. `source` is what
/// [`fotella_image::decode_working_bytes`] recorded about the input; it goes
/// into the record and nothing else. The source photo named by `metadata` is
/// read only for descriptive metadata under `CarryFrom`; its profile is never
/// read or copied, because these pixels already left that space at decode.
///
/// The file is staged beside `path`, verified and validated, and then renamed
/// into place without replacing anything. If anything already occupies `path`,
/// this function returns [`ExportError::DestinationExists`] without changing
/// its contents. A volume with no exclusive rename is refused with
/// [`ExportError::NoExclusiveRename`] and nothing is written.
pub fn export_linear(
    image: &LinearImage,
    source: &SourceColour,
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    governor: &MemoryGovernor,
) -> Result<ColourRecord, ExportError> {
    export_linear_at_quality(
        image,
        source,
        format,
        path,
        metadata,
        governor,
        JPEG_QUALITY_AUTOMATIC,
    )
}

/// [`export_linear`] with the JPEG quality of `options`. The streaming writer
/// cannot resize or draw a watermark, so an `options` that asks for either is
/// refused with [`ExportError::OptionUnsupported`] before anything is
/// written; it is never ignored. `numbering` and `folder_name` are about
/// naming, which this function does not do, and are ignored here.
pub fn export_linear_with_options(
    image: &LinearImage,
    source: &SourceColour,
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    governor: &MemoryGovernor,
    options: &ExportOptions,
) -> Result<ColourRecord, ExportError> {
    options.check_streamable()?;
    export_linear_at_quality(
        image,
        source,
        format,
        path,
        metadata,
        governor,
        options.jpeg_quality,
    )
}

fn export_linear_at_quality(
    image: &LinearImage,
    source: &SourceColour,
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    governor: &MemoryGovernor,
    quality: u8,
) -> Result<ColourRecord, ExportError> {
    let (w, pixels) = (image.width() as usize, image.pixels());
    export_rows(
        image.width(),
        image.height(),
        &mut |y, row| {
            let start = y as usize * w;
            row[..w].copy_from_slice(&pixels[start..start + w]);
            Ok(())
        },
        source,
        format,
        path,
        metadata,
        governor,
        quality,
    )
}

/// Stream a working-space [`TiledImage`] to a new JPEG or PNG file. Rows are
/// read one at a time from the tile store, converted and encoded, so neither
/// a contiguous frame, a full RGBA8 buffer nor the encoded file is held in
/// memory. The bytes are the same as [`export_linear`] writes for the same
/// pixels, because both run the one streaming writer.
pub fn export_tiled(
    image: &TiledImage,
    source: &SourceColour,
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    governor: &MemoryGovernor,
) -> Result<ColourRecord, ExportError> {
    export_tiled_at_quality(
        image,
        source,
        format,
        path,
        metadata,
        governor,
        JPEG_QUALITY_AUTOMATIC,
    )
}

/// [`export_tiled`] with the JPEG quality of `options`; see
/// [`export_linear_with_options`] for what else it refuses.
pub fn export_tiled_with_options(
    image: &TiledImage,
    source: &SourceColour,
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    governor: &MemoryGovernor,
    options: &ExportOptions,
) -> Result<ColourRecord, ExportError> {
    options.check_streamable()?;
    export_tiled_at_quality(
        image,
        source,
        format,
        path,
        metadata,
        governor,
        options.jpeg_quality,
    )
}

fn export_tiled_at_quality(
    image: &TiledImage,
    source: &SourceColour,
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    governor: &MemoryGovernor,
    quality: u8,
) -> Result<ColourRecord, ExportError> {
    export_rows(
        image.width(),
        image.height(),
        &mut |y, row| Ok(image.read_row(y, row)?),
        source,
        format,
        path,
        metadata,
        governor,
        quality,
    )
}

/// Bytes a streaming export leases for its own buffers on a `width`-pixel
/// image: a float row, the colour engine's input and output rows, the
/// quantised row, and the encoder's buffers. For PNG those are the previous
/// and current raw rows, two filtered rows and the IDAT chunk buffer; for
/// JPEG, a 16-row RGB band the encoder reads its MCUs from. The deflate and
/// JPEG encoder state is bounded by [`ENCODER_STATE_BOUND_BYTES`], an
/// estimate rather than a measured figure. It also adds
/// [`PUBLISH_SCRATCH_BYTES`], the scratch the publisher leases to read the
/// staged file back and validate it.
pub fn stream_scratch_bytes(format: ExportFormat, width: u32) -> u64 {
    encoder_scratch_bytes(format, width) + PUBLISH_SCRATCH_BYTES
}

/// The encoder's part of [`stream_scratch_bytes`]. `export_rows` leases only
/// this much itself, because the publisher leases its own scratch.
fn encoder_scratch_bytes(format: ExportFormat, width: u32) -> u64 {
    let w = u64::from(width);
    let rows = w * (16 + 12 + 12 + 4);
    rows + ENCODER_STATE_BOUND_BYTES
        + match format {
            ExportFormat::Png => w * 4 + 2 * (w * 4 + 1) + PNG_IDAT_CHUNK_BYTES as u64,
            ExportFormat::Jpeg => u64::from(JPEG_BAND_ROWS) * w * 3,
        }
}

/// Largest XMP packet a carried export inflates from a compressed PNG iTXt
/// chunk: 16 MiB. The limit applies during decompression: the inflater stops
/// one byte past it and the export fails with [`ExportError::XmpRead`], so a
/// small file cannot expand into memory no lease describes. Ordinary packets
/// are kilobytes, and this writer's JPEG export holds at most one APP1
/// segment of XMP (65,504 bytes after its 29-byte header) in any case, so the
/// limit refuses no packet Fotella could otherwise write to JPEG. At 16 MiB a refused packet costs at most 1.6 percent of a
/// 1 GiB budget, and it is inside the metadata lease.
pub const MAX_INFLATED_XMP_BYTES: u64 = 16 << 20;

/// Fixed state the metadata read holds outside its buffers: the image
/// decoder's parser state and the inflater's window and tables. An
/// allowance, like [`ENCODER_STATE_BOUND_BYTES`], not a measurement.
const METADATA_PARSER_STATE_BYTES: u64 = 1 << 20;

/// The largest standard JPEG XMP segment the writer can emit.
const JPEG_XMP_SEGMENT_MAX: u64 = u16::MAX as u64 + 2;

/// Bytes the export's metadata lease takes before the source is read. The
/// lease covers everything the export holds for metadata, so the planner
/// schedules all of it:
///
/// - under [`MetadataPolicy::Strip`], the output profile the writer embeds
///   ([`output_profile_write_bytes`]);
/// - under [`MetadataPolicy::CarryFrom`], with `F` the source file's length
///   and `A` the inflate allowance ([`MAX_INFLATED_XMP_BYTES`] plus one when
///   the source is a PNG, zero otherwise), `6F + 2A`, one standard JPEG XMP
///   segment, the output profile and [`METADATA_PARSER_STATE_BYTES`]. `6F`
///   is the source bytes (`F`); what the image decoder holds while it reads
///   the EXIF (`2F`, assumed: a full copy of its input plus the segments it
///   keeps, which bounds it without measuring its internals); the parsed
///   EXIF, XMP and IPTC copies with their vector headers (`2F`, since the
///   copies are disjoint regions of the file and every APP13 segment is at
///   least 18 bytes); and the writer's EXIF clone and segment framing (`F`).
///   `2A` is the inflated packet and its PNG iTXt copy.
///
/// Once the metadata is parsed the source bytes are gone, and the lease
/// settles to what stays live: the parsed metadata and the writer's copies
/// of it, measured from the parsed vectors.
pub fn metadata_lease_bytes(
    metadata: MetadataPolicy<'_>,
    format: ExportFormat,
) -> Result<u64, ExportError> {
    let profile = output_profile_write_bytes(format);
    let MetadataPolicy::CarryFrom(path) = metadata else {
        return Ok(profile);
    };
    let read_error = |source| ExportError::MetadataRead {
        path: path.to_owned(),
        source: image::ImageError::IoError(source),
    };
    let file = std::fs::metadata(path).map_err(read_error)?.len();
    let mut signature = [0u8; 8];
    let is_png = std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut signature))
        .is_ok()
        && signature == PNG_SIGNATURE;
    let inflate = if is_png {
        MAX_INFLATED_XMP_BYTES + 1
    } else {
        0
    };
    file.checked_mul(6)
        .and_then(|b| b.checked_add(2 * inflate))
        .and_then(|b| b.checked_add(JPEG_XMP_SEGMENT_MAX + profile + METADATA_PARSER_STATE_BYTES))
        .ok_or(ExportError::Memory {
            source: MemoryError::ArithmeticOverflow {
                context: "metadata lease",
            },
        })
}

/// Bytes the writer allocates to embed the output profile. For JPEG, its
/// APP2 segments, written into the insertion buffer. For PNG, the profile
/// copy, the compressor's output vector (which may double while growing)
/// and the iCCP chunk data, each bounded by twice the profile plus 64 bytes
/// of zlib framing.
pub fn output_profile_write_bytes(format: ExportFormat) -> u64 {
    let n = output_profile().icc_bytes().len() as u64;
    match format {
        ExportFormat::Jpeg => jpeg_icc_segments_len(n as usize) as u64,
        ExportFormat::Png => {
            let compressed = 2 * n + 64;
            OUTPUT_ICC_PROFILE_NAME.len() as u64 + n + 2 * compressed + (2 + compressed)
        }
    }
}

/// Bytes the JPEG writer's insertion buffer holds: the XMP segment, the IPTC
/// segments and the output profile's APP2 segments.
fn jpeg_insert_len(metadata: &Metadata) -> usize {
    let xmp = metadata
        .xmp
        .as_ref()
        .map_or(0, |x| 4 + JPEG_XMP_HEADER.len() + x.len());
    let iptc: usize = metadata.iptc.iter().map(|p| 4 + p.len()).sum();
    xmp + iptc + jpeg_icc_segments_len(output_profile().icc_bytes().len())
}

/// Upper bound on encoder-owned state outside the leased rows: the deflate
/// compressor's window, hash chains and output buffer for PNG, and the JPEG
/// encoder's tables and block buffers. An estimate, not a measurement.
pub const ENCODER_STATE_BOUND_BYTES: u64 = 1 << 20;

/// IDAT chunk payload size the PNG writer buffers before emitting a chunk.
const PNG_IDAT_CHUNK_BYTES: usize = 1 << 16;

/// Rows of RGB the JPEG writer keeps for the encoder: one MCU row at the
/// largest sampling factor. Every planned tile edge is a multiple of this.
const JPEG_BAND_ROWS: u32 = 16;

/// Reads working-space row `y` into the given buffer.
type RowReader<'a> = dyn FnMut(u32, &mut [[f32; 4]]) -> Result<(), ExportError> + 'a;

/// The one streaming writer behind [`export_linear`] and [`export_tiled`].
#[allow(clippy::too_many_arguments)]
fn export_rows(
    width: u32,
    height: u32,
    read_row: &mut RowReader<'_>,
    source: &SourceColour,
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
    governor: &MemoryGovernor,
    quality: u8,
) -> Result<ColourRecord, ExportError> {
    let mut metadata_lease = governor.try_acquire(
        MemoryKind::CpuScratch,
        metadata_lease_bytes(metadata, format)?,
    )?;
    let descriptive = match metadata {
        MetadataPolicy::Strip(_) => Metadata::default(),
        MetadataPolicy::CarryFrom(source_path) => {
            let bytes = read_source(source_path)?;
            read_descriptive(source_path, &bytes, metadata)?
        }
    };
    // The source bytes and the parser are gone. What stays until the file is
    // written is the parsed metadata and the writer's copies of it; the
    // lease settles to that, growing first in the case the bound missed.
    let live = descriptive.heap_bytes() + descriptive.write_bytes(format);
    metadata_lease.upgrade_to(live)?;
    metadata_lease.shrink_to(live);
    if format == ExportFormat::Png && !descriptive.iptc.is_empty() {
        return Err(ExportError::IptcEncode {
            format,
            reason: "JPEG Photoshop APP13 IPTC has no lossless PNG mapping",
        });
    }
    let output = output_profile();
    let transform =
        Transform::from_working(output).map_err(|source| ExportError::ColourConvert { source })?;
    // The publisher leases its own read-back scratch, so this lease holds the
    // encoder's part only; `stream_scratch_bytes` states the sum.
    let _stream_lease =
        governor.try_acquire(MemoryKind::CpuScratch, encoder_scratch_bytes(format, width))?;
    let mut rows = RowConverter::new(width, &transform, read_row);

    // The publisher stages the file beside `path`, so a failure at any step
    // leaves nothing at `path`.
    let published = publish_new_verified(
        path,
        next_job(),
        governor,
        &CancelToken::new(),
        |w| match format {
            ExportFormat::Png => write_png_stream(w, width, height, &mut rows, &descriptive, path),
            ExportFormat::Jpeg => {
                write_jpeg_stream(w, width, height, &mut rows, &descriptive, path, quality)
            }
        },
        |r| match format {
            ExportFormat::Png => validate_png(r, width, height),
            ExportFormat::Jpeg => validate_jpeg(r, width, height),
        },
    )
    .map_err(|e| publish_error(path, e))?;
    let (input_profile, source_space) = match source {
        SourceColour::Embedded(info) => (Some(info.clone()), SourceSpace::Measured),
        SourceColour::AssumedSrgb => (None, SourceSpace::AssumedSrgb),
        SourceColour::CameraMatrix => (None, SourceSpace::CameraMatrix),
    };
    Ok(ColourRecord {
        input_profile,
        source_space,
        export_space: output.info().clone(),
        converted: true,
        durability: published.durability,
    })
}

impl Metadata {
    /// Heap bytes the parsed metadata holds, from the vectors' capacities.
    fn heap_bytes(&self) -> u64 {
        let exif = self.exif.as_ref().map_or(0, Vec::capacity);
        let xmp = self.xmp.as_ref().map_or(0, Vec::capacity);
        let iptc: usize = self.iptc.iter().map(Vec::capacity).sum::<usize>()
            + self.iptc.capacity() * std::mem::size_of::<Vec<u8>>();
        (exif + xmp + iptc) as u64
    }

    /// Bytes the streaming writer copies out of this metadata. JPEG: the
    /// encoder's EXIF clone and the insertion buffer. PNG: the iTXt chunk
    /// data and the output profile's iCCP buffers. EXIF is written to PNG
    /// straight from the parsed vector.
    fn write_bytes(&self, format: ExportFormat) -> u64 {
        match format {
            ExportFormat::Jpeg => {
                let exif = self.exif.as_ref().map_or(0, Vec::len);
                (exif + jpeg_insert_len(self)) as u64
            }
            ExportFormat::Png => {
                let xmp = self
                    .xmp
                    .as_ref()
                    .map_or(0, |x| (PNG_XMP_KEYWORD.len() + 5 + x.len()) as u64);
                xmp + output_profile_write_bytes(format)
            }
        }
    }
}

/// Reads working-space rows and turns each into sRGB-encoded RGBA8 through
/// the colour engine, the same conversion and gamut clip for every caller.
struct RowConverter<'a> {
    transform: &'a Transform,
    read_row: &'a mut RowReader<'a>,
    float_row: Vec<[f32; 4]>,
    rgb_row: Vec<[f32; 3]>,
    rgba_row: Vec<u8>,
}

impl<'a> RowConverter<'a> {
    fn new(width: u32, transform: &'a Transform, read_row: &'a mut RowReader<'a>) -> Self {
        let w = width as usize;
        Self {
            transform,
            read_row,
            float_row: vec![[0.0; 4]; w],
            rgb_row: Vec::with_capacity(w),
            rgba_row: vec![0; w * 4],
        }
    }

    /// Convert row `y` and return it as RGBA8.
    fn rgba(&mut self, y: u32) -> Result<&[u8], ExportError> {
        (self.read_row)(y, &mut self.float_row)?;
        self.rgb_row.clear();
        self.rgb_row
            .extend(self.float_row.iter().map(|p| [p[0], p[1], p[2]]));
        let converted = self
            .transform
            .convert_rgb(&self.rgb_row)
            .map_err(|source| ExportError::ColourConvert { source })?;
        quantise_into(
            &converted,
            self.float_row.iter().map(|p| p[3]),
            &mut self.rgba_row,
        );
        Ok(&self.rgba_row)
    }
}

fn write_png_chunk(out: &mut impl Write, kind: &[u8; 4], data: &[u8]) -> std::io::Result<()> {
    let len = u32::try_from(data.len())
        .map_err(|_| std::io::Error::other("PNG chunk exceeds the size limit"))?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(kind)?;
    out.write_all(data)?;
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    out.write_all(&crc.finalize().to_be_bytes())
}

/// Collects the zlib stream and writes it out as IDAT chunks.
struct IdatWriter<W: Write> {
    out: W,
    buf: Vec<u8>,
}

impl<W: Write> IdatWriter<W> {
    fn flush_chunk(&mut self) -> std::io::Result<()> {
        if !self.buf.is_empty() {
            write_png_chunk(&mut self.out, b"IDAT", &self.buf)?;
            self.buf.clear();
        }
        Ok(())
    }
}

impl<W: Write> Write for IdatWriter<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let room = PNG_IDAT_CHUNK_BYTES - self.buf.len();
        let n = data.len().min(room);
        self.buf.extend_from_slice(&data[..n]);
        if self.buf.len() == PNG_IDAT_CHUNK_BYTES {
            self.flush_chunk()?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// PNG filter heuristic: try the five filters on a row and keep the one with
/// the least sum of absolute signed bytes.
fn filter_row(raw: &[u8], prev: &[u8], best: &mut Vec<u8>, trial: &mut Vec<u8>) {
    const BPP: usize = 4;
    let mut best_score = u64::MAX;
    for kind in 0u8..=4 {
        trial.clear();
        trial.push(kind);
        for i in 0..raw.len() {
            let a = if i >= BPP { raw[i - BPP] } else { 0 };
            let b = prev[i];
            let c = if i >= BPP { prev[i - BPP] } else { 0 };
            let predicted = match kind {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => {
                    let p = i16::from(a) + i16::from(b) - i16::from(c);
                    let (pa, pb, pc) = (
                        (p - i16::from(a)).abs(),
                        (p - i16::from(b)).abs(),
                        (p - i16::from(c)).abs(),
                    );
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            trial.push(raw[i].wrapping_sub(predicted));
        }
        let score: u64 = trial[1..]
            .iter()
            .map(|&v| u64::from((v as i8).unsigned_abs()))
            .sum();
        if score < best_score {
            best_score = score;
            std::mem::swap(best, trial);
        }
    }
}

fn write_png_stream<W: Write>(
    file: W,
    width: u32,
    height: u32,
    rows: &mut RowConverter<'_>,
    metadata: &Metadata,
    path: &Path,
) -> Result<(), ExportError> {
    let io = |source| ExportError::Io {
        path: path.to_owned(),
        source,
    };
    let mut out = file;
    out.write_all(PNG_SIGNATURE).map_err(io)?;
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    write_png_chunk(&mut out, b"IHDR", &ihdr).map_err(io)?;
    if let Some(exif) = &metadata.exif {
        write_png_chunk(&mut out, b"eXIf", exif).map_err(io)?;
    }
    let icc = png_iccp_data(&IccProfile {
        name: OUTPUT_ICC_PROFILE_NAME.to_vec(),
        data: output_profile().icc_bytes().to_vec(),
    })?;
    write_png_chunk(&mut out, b"iCCP", &icc).map_err(io)?;
    if let Some(xmp) = &metadata.xmp {
        write_png_chunk(&mut out, b"iTXt", &png_xmp_itxt_data(xmp)?).map_err(io)?;
    }

    let w = width as usize;
    let mut prev = vec![0u8; w * 4];
    let mut best = Vec::with_capacity(w * 4 + 1);
    let mut trial = Vec::with_capacity(w * 4 + 1);
    let idat = IdatWriter {
        out,
        buf: Vec::with_capacity(PNG_IDAT_CHUNK_BYTES),
    };
    let mut zlib = flate2::write::ZlibEncoder::new(idat, flate2::Compression::default());
    for y in 0..height {
        let raw = rows.rgba(y)?;
        filter_row(raw, &prev, &mut best, &mut trial);
        prev.copy_from_slice(raw);
        zlib.write_all(&best).map_err(io)?;
    }
    let mut idat = zlib.finish().map_err(io)?;
    idat.flush_chunk().map_err(io)?;
    write_png_chunk(&mut idat.out, b"IEND", &[]).map_err(io)?;
    idat.out.flush().map_err(io)
}

/// Passes the encoder's bytes through and writes `insert` straight after the
/// two-byte SOI marker, which is where the buffered path spliced the same
/// segments.
struct AfterSoi<W: Write> {
    out: W,
    insert: Vec<u8>,
    seen: usize,
}

impl<W: Write> Write for AfterSoi<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.seen >= 2 {
            return self.out.write(data);
        }
        let n = data.len().min(2 - self.seen);
        self.out.write_all(&data[..n])?;
        self.seen += n;
        if self.seen == 2 {
            self.out.write_all(&self.insert)?;
            self.insert = Vec::new();
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// An RGB8 view the JPEG encoder reads by pixel, loading 16-row bands on
/// demand. The encoder walks MCU rows top to bottom, so each band loads once.
struct BandView<'r, 'a> {
    width: u32,
    height: u32,
    band: std::cell::RefCell<Band<'r, 'a>>,
}

struct Band<'r, 'a> {
    rows: &'r mut RowConverter<'a>,
    start: u32,
    loaded: u32,
    rgb: Vec<u8>,
    error: Option<ExportError>,
}

impl Band<'_, '_> {
    fn load(&mut self, y: u32, width: u32, height: u32) {
        let start = y / JPEG_BAND_ROWS * JPEG_BAND_ROWS;
        let end = (start + JPEG_BAND_ROWS).min(height);
        let w = width as usize;
        for row in start..end {
            match self.rows.rgba(row) {
                Ok(rgba) => {
                    let dst = (row - start) as usize * w * 3;
                    for (out, px) in self.rgb[dst..dst + w * 3]
                        .as_chunks_mut::<3>()
                        .0
                        .iter_mut()
                        .zip(rgba.as_chunks::<4>().0)
                    {
                        out.copy_from_slice(&px[..3]);
                    }
                }
                Err(e) => {
                    self.error.get_or_insert(e);
                    return;
                }
            }
        }
        self.start = start;
        self.loaded = end - start;
    }
}

impl image::GenericImageView for BandView<'_, '_> {
    type Pixel = image::Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn get_pixel(&self, x: u32, y: u32) -> image::Rgb<u8> {
        let mut band = self.band.borrow_mut();
        if band.error.is_some() {
            return image::Rgb([0, 0, 0]);
        }
        if y < band.start || y >= band.start + band.loaded {
            band.load(y, self.width, self.height);
            if band.error.is_some() {
                return image::Rgb([0, 0, 0]);
            }
        }
        let i = ((y - band.start) as usize * self.width as usize + x as usize) * 3;
        image::Rgb([band.rgb[i], band.rgb[i + 1], band.rgb[i + 2]])
    }
}

fn write_jpeg_stream<W: Write>(
    file: W,
    width: u32,
    height: u32,
    rows: &mut RowConverter<'_>,
    metadata: &Metadata,
    path: &Path,
    quality: u8,
) -> Result<(), ExportError> {
    let format = ExportFormat::Jpeg;
    // The buffered path spliced ICC, then IPTC, then XMP at offset 2, so the
    // file reads SOI, XMP, IPTC, ICC, then the encoder's own segments. The
    // segments are written straight into one buffer of the size the metadata
    // lease admitted for them, so no other copy exists.
    let mut insert = Vec::with_capacity(jpeg_insert_len(metadata));
    if let Some(xmp) = &metadata.xmp {
        append_jpeg_xmp_segment(&mut insert, xmp)?;
    }
    append_jpeg_iptc_segments(&mut insert, &metadata.iptc)?;
    append_jpeg_icc_segments(&mut insert, output_profile().icc_bytes())?;
    debug_assert_eq!(
        insert.len(),
        insert.capacity(),
        "the leased insert size is exact"
    );
    let mut writer = AfterSoi {
        out: std::io::BufWriter::new(file),
        insert,
        seen: 0,
    };
    let view = BandView {
        width,
        height,
        band: std::cell::RefCell::new(Band {
            rows,
            start: 0,
            loaded: 0,
            rgb: vec![0; JPEG_BAND_ROWS as usize * width as usize * 3],
            error: None,
        }),
    };
    {
        let mut encoder = JpegEncoder::new_with_quality(&mut writer, quality);
        if let Some(exif) = &metadata.exif {
            encoder
                .set_exif_metadata(exif.clone())
                .map_err(image::ImageError::Unsupported)
                .map_err(|source| ExportError::Encode { format, source })?;
        }
        encoder
            .encode_image(&view)
            .map_err(|source| ExportError::Encode { format, source })?;
    }
    if let Some(e) = view.band.into_inner().error {
        return Err(e);
    }
    writer.flush().map_err(|source| ExportError::Io {
        path: path.to_owned(),
        source,
    })
}

/// Clip encoded output samples to `0.0..=1.0` and round to RGBA8. This is the
/// export's gamut boundary: out-of-gamut colour is clipped per channel here
/// and nowhere earlier.
fn quantise(rgb: &[[f32; 3]], alpha: impl Iterator<Item = f32>) -> Vec<u8> {
    let mut out = vec![0u8; rgb.len() * 4];
    quantise_into(rgb, alpha, &mut out);
    out
}

fn quantise_into(rgb: &[[f32; 3]], alpha: impl Iterator<Item = f32>, dst: &mut [u8]) {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    for ((c, a), slot) in rgb.iter().zip(alpha).zip(dst.as_chunks_mut::<4>().0) {
        slot[0] = byte(c[0]);
        slot[1] = byte(c[1]);
        slot[2] = byte(c[2]);
        slot[3] = byte(a);
    }
}

/// Bytes the validators' reader holds on the stack. The validators allocate
/// nothing on the heap, so the publisher's leased scratch covers the reads.
const VALIDATE_BUF_BYTES: usize = 4096;

/// A small buffered reader on the stack. `fill` shows what is buffered and
/// `consume` takes bytes off it, so a chunk body is walked without a copy.
struct ValBuf<'r, R: Read> {
    reader: &'r mut R,
    buf: [u8; VALIDATE_BUF_BYTES],
    pos: usize,
    len: usize,
}

impl<'r, R: Read> ValBuf<'r, R> {
    fn new(reader: &'r mut R) -> Self {
        Self {
            reader,
            buf: [0; VALIDATE_BUF_BYTES],
            pos: 0,
            len: 0,
        }
    }

    /// The buffered bytes, refilled first when none are left. An empty slice
    /// means the end of the file.
    fn fill(&mut self) -> std::io::Result<&[u8]> {
        if self.pos == self.len {
            self.pos = 0;
            self.len = 0;
            loop {
                match self.reader.read(&mut self.buf) {
                    Ok(n) => {
                        self.len = n;
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(&self.buf[self.pos..self.len])
    }

    fn consume(&mut self, n: usize) {
        self.pos = (self.pos + n).min(self.len);
    }

    /// Read up to `out.len()` bytes; fewer only at the end of the file.
    fn read_full(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let mut done = 0;
        while done < out.len() {
            let avail = self.fill()?;
            if avail.is_empty() {
                break;
            }
            let n = avail.len().min(out.len() - done);
            out[done..done + n].copy_from_slice(&avail[..n]);
            self.consume(n);
            done += n;
        }
        Ok(done)
    }

    fn byte(&mut self) -> std::io::Result<Option<u8>> {
        let mut one = [0u8; 1];
        Ok((self.read_full(&mut one)? == 1).then_some(one[0]))
    }
}

fn read_err(what: &str, e: std::io::Error) -> String {
    format!("reading {what} failed: {e}")
}

fn png_chunk_name(kind: &[u8; 4]) -> String {
    kind.iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect()
}

/// Check that a PNG is complete: signature, an IHDR first that states the
/// expected size, chunks whose CRCs hold, at least one IDAT, an IEND last, and
/// nothing after it.
fn validate_png(r: &mut impl Read, width: u32, height: u32) -> Result<(), String> {
    let mut b = ValBuf::new(r);
    let mut signature = [0u8; 8];
    let got = b
        .read_full(&mut signature)
        .map_err(|e| read_err("the PNG signature", e))?;
    if got < signature.len() {
        return Err("the file ended inside the PNG signature".to_owned());
    }
    if signature != *PNG_SIGNATURE {
        return Err("the file does not start with the PNG signature".to_owned());
    }
    let mut first = true;
    let mut idat_seen = false;
    loop {
        let mut head = [0u8; 8];
        let got = b
            .read_full(&mut head)
            .map_err(|e| read_err("a chunk header", e))?;
        if got == 0 {
            return Err("the file ended before the IEND chunk".to_owned());
        }
        if got < head.len() {
            return Err("the file ended inside a chunk header".to_owned());
        }
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let kind = [head[4], head[5], head[6], head[7]];
        let name = png_chunk_name(&kind);
        if len > i32::MAX as u32 {
            return Err(format!("the {name} chunk length {len} is above 2^31 - 1"));
        }
        if first {
            if &kind != b"IHDR" {
                return Err(format!("the first chunk is {name}, not IHDR"));
            }
            if len != 13 {
                return Err(format!("the IHDR chunk is {len} bytes, not 13"));
            }
        }
        let mut crc = crc32fast::Hasher::new();
        crc.update(&kind);
        if first {
            let mut ihdr = [0u8; 13];
            let got = b
                .read_full(&mut ihdr)
                .map_err(|e| read_err("the IHDR chunk", e))?;
            if got < ihdr.len() {
                return Err("the file ended inside the IHDR chunk".to_owned());
            }
            let w = u32::from_be_bytes([ihdr[0], ihdr[1], ihdr[2], ihdr[3]]);
            let h = u32::from_be_bytes([ihdr[4], ihdr[5], ihdr[6], ihdr[7]]);
            if (w, h) != (width, height) {
                return Err(format!(
                    "the IHDR states {w}x{h}, expected {width}x{height}"
                ));
            }
            crc.update(&ihdr);
        } else {
            let mut left = u64::from(len);
            while left > 0 {
                let avail = b
                    .fill()
                    .map_err(|e| read_err(&format!("the {name} chunk"), e))?;
                if avail.is_empty() {
                    return Err(format!("the file ended inside the {name} chunk"));
                }
                let n = avail.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                crc.update(&avail[..n]);
                b.consume(n);
                left -= n as u64;
            }
        }
        let mut stored = [0u8; 4];
        let got = b
            .read_full(&mut stored)
            .map_err(|e| read_err(&format!("the {name} chunk CRC"), e))?;
        if got < stored.len() {
            return Err(format!("the file ended inside the {name} chunk"));
        }
        if u32::from_be_bytes(stored) != crc.finalize() {
            return Err(format!("the {name} chunk CRC does not match its bytes"));
        }
        first = false;
        match &kind {
            b"IDAT" => idat_seen = true,
            b"IEND" => {
                if len != 0 {
                    return Err(format!("the IEND chunk is {len} bytes, not 0"));
                }
                if !idat_seen {
                    return Err("the file has no IDAT chunk".to_owned());
                }
                return match b.byte().map_err(|e| read_err("the end of the file", e))? {
                    None => Ok(()),
                    Some(_) => Err("the file has bytes after the IEND chunk".to_owned()),
                };
            }
            _ => {}
        }
    }
}

/// Check that a JPEG is complete: SOI, segments with whole bodies, a SOF0,
/// SOF1 or SOF2 that states the expected size and comes before the first SOS,
/// entropy data that ends in a marker, at least one scan, an EOI, and nothing
/// after it.
fn validate_jpeg(r: &mut impl Read, width: u32, height: u32) -> Result<(), String> {
    const EOF_BEFORE_EOI: &str = "the file ended before the EOI marker";
    let mut b = ValBuf::new(r);
    let mut soi = [0u8; 2];
    let got = b
        .read_full(&mut soi)
        .map_err(|e| read_err("the SOI marker", e))?;
    if got < soi.len() {
        return Err("the file ended inside the SOI marker".to_owned());
    }
    if soi != [0xFF, 0xD8] {
        return Err("the file does not start with the SOI marker".to_owned());
    }
    let mut frame_seen = false;
    let mut scans = 0u32;
    // A marker the entropy scan stopped on, to handle as a segment next.
    let mut pending: Option<u8> = None;
    loop {
        let marker = match pending.take() {
            Some(m) => m,
            None => {
                match b.byte().map_err(|e| read_err("a marker", e))? {
                    None => return Err(EOF_BEFORE_EOI.to_owned()),
                    Some(0xFF) => {}
                    Some(other) => {
                        return Err(format!("expected a marker, found byte {other:#04x}"));
                    }
                }
                loop {
                    match b.byte().map_err(|e| read_err("a marker", e))? {
                        None => return Err(EOF_BEFORE_EOI.to_owned()),
                        Some(0xFF) => {}
                        Some(0x00) => return Err("a marker code of 0x00".to_owned()),
                        Some(m) => break m,
                    }
                }
            }
        };
        match marker {
            0xD9 => {
                if !frame_seen {
                    return Err("the file has no SOF0, SOF1 or SOF2 frame header".to_owned());
                }
                if scans == 0 {
                    return Err("the file has no SOS scan".to_owned());
                }
                return match b.byte().map_err(|e| read_err("the end of the file", e))? {
                    None => Ok(()),
                    Some(_) => Err("the file has bytes after the EOI marker".to_owned()),
                };
            }
            0xD8 => return Err("a second SOI marker inside the file".to_owned()),
            // TEM and the restart markers carry no length.
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let mut len = [0u8; 2];
        let got = b
            .read_full(&mut len)
            .map_err(|e| read_err("a segment length", e))?;
        if got < len.len() {
            return Err(format!(
                "the file ended inside the length of marker {marker:#04x}"
            ));
        }
        let len = usize::from(u16::from_be_bytes(len));
        if len < 2 {
            return Err(format!("marker {marker:#04x} has a length of {len}"));
        }
        let mut left = len - 2;
        let mut head = [0u8; 5];
        let mut head_len = 0;
        while left > 0 {
            let avail = b
                .fill()
                .map_err(|e| read_err(&format!("marker {marker:#04x}"), e))?;
            if avail.is_empty() {
                return Err(format!("the file ended inside marker {marker:#04x}"));
            }
            let n = avail.len().min(left);
            if head_len < head.len() {
                let take = n.min(head.len() - head_len);
                head[head_len..head_len + take].copy_from_slice(&avail[..take]);
                head_len += take;
            }
            b.consume(n);
            left -= n;
        }
        match marker {
            0xC0..=0xC2 => {
                if scans > 0 {
                    return Err("a frame header after the first scan".to_owned());
                }
                if head_len < head.len() {
                    return Err("the frame header is too short".to_owned());
                }
                let h = u32::from(u16::from_be_bytes([head[1], head[2]]));
                let w = u32::from(u16::from_be_bytes([head[3], head[4]]));
                if (w, h) != (width, height) {
                    return Err(format!(
                        "the frame header states {w}x{h}, expected {width}x{height}"
                    ));
                }
                frame_seen = true;
            }
            0xDA => {
                if !frame_seen {
                    return Err("a scan comes before any frame header".to_owned());
                }
                scans += 1;
                pending = Some(skip_entropy(&mut b)?);
            }
            _ => {}
        }
    }
}

/// Walk entropy-coded data after an SOS header and return the marker that ends
/// it. A stuffed `FF 00` is data and a restart is part of the scan; runs of
/// `FF` are fill.
fn skip_entropy<R: Read>(b: &mut ValBuf<'_, R>) -> Result<u8, String> {
    const EOF_IN_SCAN: &str = "the file ended inside the entropy data before the EOI marker";
    loop {
        let avail = b.fill().map_err(|e| read_err("the entropy data", e))?;
        if avail.is_empty() {
            return Err(EOF_IN_SCAN.to_owned());
        }
        match avail.iter().position(|&x| x == 0xFF) {
            None => {
                let n = avail.len();
                b.consume(n);
            }
            Some(at) => {
                b.consume(at + 1);
                loop {
                    match b.byte().map_err(|e| read_err("the entropy data", e))? {
                        None => return Err(EOF_IN_SCAN.to_owned()),
                        Some(0xFF) => {}
                        Some(0x00 | 0xD0..=0xD7) => break,
                        Some(marker) => return Ok(marker),
                    }
                }
            }
        }
    }
}

fn write_encoded(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
    metadata: &Metadata,
    quality: u8,
) -> Result<Durability, ExportError> {
    let encoded = encode_rgba(width, height, rgba, format, metadata, quality)?;
    // No public signature on the buffered path carries a governor, so it makes
    // a private one sized for the publisher's own scratch. That scratch is
    // therefore not counted against the process governor, as the encoded
    // buffer above is not counted today.
    let governor = MemoryGovernor::new(PUBLISH_SCRATCH_BYTES)?;
    let io = |source| ExportError::Io {
        path: path.to_owned(),
        source,
    };
    let published = publish_new_verified(
        path,
        next_job(),
        &governor,
        &CancelToken::new(),
        |w| w.write_all(&encoded).map_err(io),
        |r| match format {
            ExportFormat::Png => validate_png(r, width, height),
            ExportFormat::Jpeg => validate_jpeg(r, width, height),
        },
    )
    .map_err(|e| publish_error(path, e))?;
    Ok(published.durability)
}

fn read_source(path: &Path) -> Result<Vec<u8>, ExportError> {
    std::fs::read(path).map_err(|source| ExportError::MetadataRead {
        path: path.to_owned(),
        source: image::ImageError::IoError(source),
    })
}

fn read_descriptive(
    path: &Path,
    bytes: &[u8],
    policy: MetadataPolicy<'_>,
) -> Result<Metadata, ExportError> {
    if matches!(policy, MetadataPolicy::Strip(_)) {
        return Ok(Metadata::default());
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|source| ExportError::MetadataRead {
            path: path.to_owned(),
            source: image::ImageError::IoError(source),
        })?;
    // The decoder is dropped once it has given up the EXIF, so its state is
    // not live while the other copies are made.
    let mut exif = {
        let mut decoder = reader
            .into_decoder()
            .map_err(|source| ExportError::MetadataRead {
                path: path.to_owned(),
                source,
            })?;
        decoder
            .exif_metadata()
            .map_err(|source| ExportError::MetadataRead {
                path: path.to_owned(),
                source,
            })?
    };
    if let Some(exif) = &mut exif {
        normalize_exif_orientation(exif);
    }
    let xmp = read_xmp_packet(bytes).map_err(|reason| ExportError::XmpRead {
        path: path.to_owned(),
        reason,
    })?;
    let iptc = read_jpeg_iptc(bytes).map_err(|reason| ExportError::IptcRead {
        path: path.to_owned(),
        reason,
    })?;
    Ok(Metadata { exif, xmp, iptc })
}

// Fotella exports display-order pixels, so retaining a camera-storage
// orientation would make conforming viewers rotate those pixels a second time.
fn normalize_exif_orientation(exif: &mut [u8]) {
    let Some(header) = exif.get(..8) else {
        return;
    };
    let little_endian = match &header[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return,
    };
    let read_u16 = |bytes: &[u8]| {
        let bytes: [u8; 2] = bytes.try_into().expect("two-byte slice");
        if little_endian {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    };
    let read_u32 = |bytes: &[u8]| {
        let bytes: [u8; 4] = bytes.try_into().expect("four-byte slice");
        if little_endian {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    };
    if read_u16(&header[2..4]) != 42 {
        return;
    }
    let Ok(ifd_offset) = usize::try_from(read_u32(&header[4..8])) else {
        return;
    };
    let Some(entry_count_bytes) = exif.get(ifd_offset..ifd_offset.saturating_add(2)) else {
        return;
    };
    let entry_count = usize::from(read_u16(entry_count_bytes));

    for index in 0..entry_count {
        let Some(entry_offset) = index
            .checked_mul(12)
            .and_then(|size| ifd_offset.checked_add(2 + size))
        else {
            return;
        };
        let Some(entry) = exif.get(entry_offset..entry_offset.saturating_add(12)) else {
            return;
        };
        if read_u16(&entry[..2]) != 0x0112 || read_u32(&entry[4..8]) != 1 {
            continue;
        }
        let field_type = read_u16(&entry[2..4]);
        let value = match field_type {
            1 => &[1, 0, 0, 0][..],
            3 if little_endian => &[1, 0, 0, 0][..],
            3 => &[0, 1, 0, 0][..],
            4 if little_endian => &[1, 0, 0, 0][..],
            4 => &[0, 0, 0, 1][..],
            _ => return,
        };
        exif[entry_offset + 8..entry_offset + 12].copy_from_slice(value);
        return;
    }
}

fn read_icc_profile(bytes: &[u8]) -> Result<Option<IccProfile>, &'static str> {
    if bytes.starts_with(&[0xff, 0xd8]) {
        read_jpeg_icc(bytes)
    } else if bytes.starts_with(PNG_SIGNATURE) {
        read_png_icc(bytes)
    } else {
        Ok(None)
    }
}

fn read_jpeg_icc(jpeg: &[u8]) -> Result<Option<IccProfile>, &'static str> {
    let mut chunks: Vec<Option<Vec<u8>>> = Vec::new();

    // A malformed segment list is reported before any ICC numbering error,
    // as it was when the segments were collected first.
    for_each_jpeg_segment(jpeg, |_, _| Ok(()))?;
    for_each_jpeg_segment(jpeg, |marker, payload| {
        if marker != 0xe2 || !payload.starts_with(JPEG_ICC_HEADER) {
            return Ok(());
        }
        let sequence = usize::from(*payload.get(12).ok_or("truncated JPEG ICC header")?);
        let count = usize::from(*payload.get(13).ok_or("truncated JPEG ICC header")?);
        if sequence == 0 || count == 0 || sequence > count {
            return Err("invalid JPEG ICC chunk numbering");
        }
        if chunks.is_empty() {
            chunks.resize_with(count, || None);
        } else if chunks.len() != count {
            return Err("inconsistent JPEG ICC chunk count");
        }
        if chunks[sequence - 1]
            .replace(payload[14..].to_vec())
            .is_some()
        {
            return Err("duplicate JPEG ICC chunk sequence number");
        }
        Ok(())
    })?;

    if chunks.is_empty() {
        return Ok(None);
    }
    if chunks.iter().any(Option::is_none) {
        return Err("incomplete JPEG ICC profile");
    }
    let size = chunks
        .iter()
        .map(|chunk| chunk.as_ref().expect("checked above").len())
        .try_fold(0_usize, usize::checked_add)
        .ok_or("JPEG ICC profile length overflow")?;
    let mut data = Vec::with_capacity(size);
    for chunk in chunks {
        data.extend_from_slice(&chunk.expect("checked above"));
    }
    Ok(Some(IccProfile {
        name: b"ICC Profile".to_vec(),
        data,
    }))
}

fn read_png_icc(png: &[u8]) -> Result<Option<IccProfile>, &'static str> {
    let mut offset = PNG_SIGNATURE.len();
    let mut profile = None;
    while offset.checked_add(12).ok_or("PNG chunk offset overflow")? <= png.len() {
        let length =
            u32::from_be_bytes(png[offset..offset + 4].try_into().expect("four-byte slice"))
                as usize;
        let chunk_end = offset
            .checked_add(12)
            .and_then(|end| end.checked_add(length))
            .filter(|end| *end <= png.len())
            .ok_or("truncated PNG chunk")?;
        let chunk_type = &png[offset + 4..offset + 8];
        let data = &png[offset + 8..offset + 8 + length];
        validate_png_crc(png, offset, length, chunk_type, data, chunk_end)?;

        if chunk_type == b"iCCP" {
            if profile.is_some() {
                return Err("multiple PNG iCCP chunks");
            }
            let name_end = data
                .iter()
                .position(|byte| *byte == 0)
                .ok_or("PNG iCCP profile name is not terminated")?;
            if name_end == 0 || name_end > 79 {
                return Err("invalid PNG iCCP profile name length");
            }
            let compression = *data
                .get(name_end + 1)
                .ok_or("missing PNG iCCP compression method")?;
            if compression != 0 {
                return Err("unsupported PNG iCCP compression method");
            }
            let compressed = data
                .get(name_end + 2..)
                .ok_or("truncated PNG iCCP profile")?;
            let mut decoded = Vec::new();
            ZlibDecoder::new(compressed)
                .read_to_end(&mut decoded)
                .map_err(|_| "invalid compressed PNG ICC profile")?;
            profile = Some(IccProfile {
                name: data[..name_end].to_vec(),
                data: decoded,
            });
        }
        offset = chunk_end;
        if chunk_type == b"IEND" {
            break;
        }
    }
    Ok(profile)
}

/// The source's APP13 IPTC payloads, in file order. The segments are counted
/// first so the result is allocated once at its exact size: the parse holds
/// the payload copies and their vector headers and nothing else.
fn read_jpeg_iptc(jpeg: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let is_iptc =
        |marker: u8, payload: &[u8]| marker == 0xed && payload.starts_with(JPEG_IPTC_HEADER);
    let mut count = 0;
    for_each_jpeg_segment(jpeg, |marker, payload| {
        count += usize::from(is_iptc(marker, payload));
        Ok(())
    })?;
    let mut iptc = Vec::with_capacity(count);
    for_each_jpeg_segment(jpeg, |marker, payload| {
        if is_iptc(marker, payload) {
            iptc.push(payload.to_vec());
        }
        Ok(())
    })?;
    Ok(iptc)
}

#[cfg(test)]
fn read_jpeg_segments(jpeg: &[u8]) -> Result<Vec<(u8, &[u8])>, &'static str> {
    let mut segments = Vec::new();
    for_each_jpeg_segment(jpeg, |marker, payload| {
        segments.push((marker, payload));
        Ok(())
    })?;
    Ok(segments)
}

/// Call `visit` with each marker segment before the scan, in file order,
/// without collecting them. A non-JPEG input has none.
fn for_each_jpeg_segment<'a>(
    jpeg: &'a [u8],
    mut visit: impl FnMut(u8, &'a [u8]) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return Ok(());
    }
    let mut offset = 2;
    while offset < jpeg.len() {
        if jpeg[offset] != 0xff {
            return Err("invalid JPEG marker sequence");
        }
        while jpeg.get(offset) == Some(&0xff) {
            offset += 1;
        }
        let marker = *jpeg.get(offset).ok_or("truncated JPEG marker")?;
        offset += 1;
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length_bytes = jpeg
            .get(offset..offset + 2)
            .ok_or("truncated JPEG segment length")?;
        let length = usize::from(u16::from_be_bytes(
            length_bytes.try_into().expect("two-byte slice"),
        ));
        if length < 2 {
            return Err("invalid JPEG segment length");
        }
        let payload_start = offset + 2;
        let payload_end = offset
            .checked_add(length)
            .filter(|end| *end <= jpeg.len())
            .ok_or("truncated JPEG segment")?;
        visit(marker, &jpeg[payload_start..payload_end])?;
        offset = payload_end;
    }
    Ok(())
}

fn validate_png_crc(
    png: &[u8],
    offset: usize,
    length: usize,
    chunk_type: &[u8],
    data: &[u8],
    chunk_end: usize,
) -> Result<(), &'static str> {
    let mut crc = crc32fast::Hasher::new();
    crc.update(chunk_type);
    crc.update(data);
    let stored_crc = u32::from_be_bytes(
        png[offset + 8 + length..chunk_end]
            .try_into()
            .expect("four-byte slice"),
    );
    if crc.finalize() != stored_crc {
        return Err("PNG chunk has an invalid CRC");
    }
    Ok(())
}

fn read_xmp_packet(bytes: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    if bytes.starts_with(&[0xff, 0xd8]) {
        read_jpeg_xmp(bytes)
    } else if bytes.starts_with(PNG_SIGNATURE) {
        read_png_xmp(bytes)
    } else {
        Ok(None)
    }
}

fn read_jpeg_xmp(jpeg: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    let mut offset = 2;
    let mut xmp = None;
    let mut has_extended_xmp = false;

    while offset < jpeg.len() {
        if jpeg[offset] != 0xff {
            return Err("invalid JPEG marker sequence");
        }
        while jpeg.get(offset) == Some(&0xff) {
            offset += 1;
        }
        let marker = *jpeg.get(offset).ok_or("truncated JPEG marker")?;
        offset += 1;
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }

        let length_bytes = jpeg
            .get(offset..offset + 2)
            .ok_or("truncated JPEG segment length")?;
        let length = usize::from(u16::from_be_bytes(
            length_bytes.try_into().expect("two-byte slice"),
        ));
        if length < 2 {
            return Err("invalid JPEG segment length");
        }
        let payload_start = offset + 2;
        let payload_end = offset
            .checked_add(length)
            .filter(|end| *end <= jpeg.len())
            .ok_or("truncated JPEG segment")?;
        let payload = &jpeg[payload_start..payload_end];
        if marker == 0xe1 {
            if let Some(packet) = payload.strip_prefix(JPEG_XMP_HEADER) {
                if xmp.replace(packet.to_vec()).is_some() {
                    return Err("multiple standard JPEG XMP packets");
                }
            } else if payload.starts_with(JPEG_EXTENDED_XMP_HEADER) {
                has_extended_xmp = true;
            }
        }
        offset = payload_end;
    }

    if has_extended_xmp {
        return Err("Extended XMP is present and cannot be carried without loss");
    }
    Ok(xmp)
}

fn read_png_xmp(png: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    let mut offset = PNG_SIGNATURE.len();
    let mut xmp = None;
    while offset.checked_add(12).ok_or("PNG chunk offset overflow")? <= png.len() {
        let length =
            u32::from_be_bytes(png[offset..offset + 4].try_into().expect("four-byte slice"))
                as usize;
        let chunk_end = offset
            .checked_add(12)
            .and_then(|end| end.checked_add(length))
            .filter(|end| *end <= png.len())
            .ok_or("truncated PNG chunk")?;
        let chunk_type = &png[offset + 4..offset + 8];
        let data = &png[offset + 8..offset + 8 + length];

        let mut crc = crc32fast::Hasher::new();
        crc.update(chunk_type);
        crc.update(data);
        let stored_crc = u32::from_be_bytes(
            png[offset + 8 + length..chunk_end]
                .try_into()
                .expect("four-byte slice"),
        );
        if crc.finalize() != stored_crc {
            return Err("PNG chunk has an invalid CRC");
        }

        if chunk_type == b"iTXt" {
            if let Some(packet) = parse_png_itxt_xmp(data)? {
                if xmp.replace(packet).is_some() {
                    return Err("multiple PNG XMP packets");
                }
            }
        }
        offset = chunk_end;
        if chunk_type == b"IEND" {
            break;
        }
    }
    Ok(xmp)
}

/// Inflate a zlib stream, or return `None` once it inflates past `limit`
/// bytes. The decoder reads at most `limit + 1` bytes, and the output grows
/// by doubling but never past that, so a refused stream costs at most
/// `limit + 1` bytes of output.
fn inflate_limited(compressed: &[u8], limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let most = usize::try_from(limit.saturating_add(1)).unwrap_or(usize::MAX);
    let mut decoder = ZlibDecoder::new(compressed).take(most as u64);
    let mut out = Vec::new();
    let mut chunk = [0u8; 16 << 10];
    loop {
        let n = decoder.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let needed = out.len() + n;
        if needed > out.capacity() {
            let grown = (out.capacity() * 2).max(needed).max(chunk.len()).min(most);
            out.reserve_exact(grown - out.len());
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Ok((out.len() as u64 <= limit).then_some(out))
}

fn parse_png_itxt_xmp(data: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    let keyword_end = data
        .iter()
        .position(|byte| *byte == 0)
        .ok_or("PNG iTXt keyword is not terminated")?;
    if &data[..keyword_end] != PNG_XMP_KEYWORD {
        return Ok(None);
    }
    let fields = data
        .get(keyword_end + 1..)
        .ok_or("truncated PNG XMP iTXt fields")?;
    let (&compression_flag, fields) = fields
        .split_first()
        .ok_or("missing PNG XMP compression flag")?;
    let (&compression_method, fields) = fields
        .split_first()
        .ok_or("missing PNG XMP compression method")?;
    if compression_method != 0 {
        return Err("unsupported PNG XMP compression method");
    }
    let language_end = fields
        .iter()
        .position(|byte| *byte == 0)
        .ok_or("PNG XMP language tag is not terminated")?;
    let fields = &fields[language_end + 1..];
    let translated_end = fields
        .iter()
        .position(|byte| *byte == 0)
        .ok_or("PNG XMP translated keyword is not terminated")?;
    let text = &fields[translated_end + 1..];

    let packet = match compression_flag {
        0 => text.to_vec(),
        1 => inflate_limited(text, MAX_INFLATED_XMP_BYTES)
            .map_err(|_| "invalid compressed PNG XMP packet")?
            .ok_or("compressed PNG XMP packet inflates past the 16 MiB carry limit")?,
        _ => return Err("invalid PNG XMP compression flag"),
    };
    std::str::from_utf8(&packet).map_err(|_| "PNG XMP packet is not valid UTF-8")?;
    Ok(Some(packet))
}

fn validate_buffer(width: u32, height: u32, rgba: &[u8]) -> Result<(), ExportError> {
    let expected = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4));

    if expected != Some(rgba.len() as u64) {
        return Err(ExportError::InvalidBufferLength {
            width,
            height,
            expected,
            actual: rgba.len(),
        });
    }

    Ok(())
}

fn encode_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    metadata: &Metadata,
    quality: u8,
) -> Result<Vec<u8>, ExportError> {
    if format == ExportFormat::Png && !metadata.iptc.is_empty() {
        return Err(ExportError::IptcEncode {
            format,
            reason: "JPEG Photoshop APP13 IPTC has no lossless PNG mapping",
        });
    }
    let mut encoded = Vec::new();
    let result = match format {
        ExportFormat::Png => {
            let mut encoder = PngEncoder::new(&mut encoded);
            if let Some(exif) = &metadata.exif {
                encoder
                    .set_exif_metadata(exif.clone())
                    .map_err(image::ImageError::Unsupported)
                    .map_err(|source| ExportError::Encode { format, source })?;
            }
            encoder.write_image(rgba, width, height, ExtendedColorType::Rgba8)
        }
        ExportFormat::Jpeg => {
            let (pixels, remainder) = rgba.as_chunks::<4>();
            debug_assert!(remainder.is_empty());
            let rgb: Vec<u8> = pixels
                .iter()
                .flat_map(|pixel| pixel[..3].iter().copied())
                .collect();
            let mut encoder = JpegEncoder::new_with_quality(&mut encoded, quality);
            if let Some(exif) = &metadata.exif {
                encoder
                    .set_exif_metadata(exif.clone())
                    .map_err(image::ImageError::Unsupported)
                    .map_err(|source| ExportError::Encode { format, source })?;
            }
            encoder.encode(&rgb, width, height, ExtendedColorType::Rgb8)
        }
    };

    result.map_err(|source| ExportError::Encode { format, source })?;
    // The profile that describes the written pixels: every caller has already
    // converted them into it.
    let icc = output_profile().icc_bytes();
    match format {
        ExportFormat::Jpeg => insert_jpeg_icc(&mut encoded, icc)?,
        ExportFormat::Png => insert_png_icc(
            &mut encoded,
            &IccProfile {
                name: OUTPUT_ICC_PROFILE_NAME.to_vec(),
                data: icc.to_vec(),
            },
        )?,
    }
    if !metadata.iptc.is_empty() {
        insert_jpeg_iptc(&mut encoded, &metadata.iptc)?;
    }
    if let Some(xmp) = &metadata.xmp {
        match format {
            ExportFormat::Jpeg => insert_jpeg_xmp(&mut encoded, xmp)?,
            ExportFormat::Png => insert_png_xmp(&mut encoded, xmp)?,
        }
    }
    Ok(encoded)
}

fn insert_jpeg_icc(jpeg: &mut Vec<u8>, profile: &[u8]) -> Result<(), ExportError> {
    let segments = jpeg_icc_segments(profile)?;
    jpeg.splice(2..2, segments);
    Ok(())
}

fn jpeg_icc_segments(profile: &[u8]) -> Result<Vec<u8>, ExportError> {
    let mut segments = Vec::new();
    append_jpeg_icc_segments(&mut segments, profile)?;
    Ok(segments)
}

/// Bytes [`append_jpeg_icc_segments`] writes for a profile of `len` bytes:
/// each APP2 segment adds its marker, length, header and sequence numbers.
fn jpeg_icc_segments_len(len: usize) -> usize {
    len + len.div_ceil(MAX_JPEG_ICC_CHUNK).max(1) * (4 + JPEG_ICC_HEADER.len() + 2)
}

fn append_jpeg_icc_segments(segments: &mut Vec<u8>, profile: &[u8]) -> Result<(), ExportError> {
    let chunk_count = profile.len().div_ceil(MAX_JPEG_ICC_CHUNK).max(1);
    let chunk_count_u8 = u8::try_from(chunk_count).map_err(|_| ExportError::IccEncode {
        format: ExportFormat::Jpeg,
        reason: "profile exceeds the JPEG ICC limit of 255 APP2 segments",
    })?;
    for (index, chunk) in profile.chunks(MAX_JPEG_ICC_CHUNK).enumerate() {
        append_jpeg_icc_segment(segments, index, chunk_count_u8, chunk)?;
    }
    if profile.is_empty() {
        append_jpeg_icc_segment(segments, 0, 1, &[])?;
    }
    Ok(())
}

fn append_jpeg_icc_segment(
    segments: &mut Vec<u8>,
    index: usize,
    chunk_count: u8,
    chunk: &[u8],
) -> Result<(), ExportError> {
    let sequence = u8::try_from(index + 1).map_err(|_| ExportError::IccEncode {
        format: ExportFormat::Jpeg,
        reason: "profile exceeds the JPEG ICC limit of 255 APP2 segments",
    })?;
    let segment_len = u16::try_from(2 + JPEG_ICC_HEADER.len() + 2 + chunk.len()).map_err(|_| {
        ExportError::IccEncode {
            format: ExportFormat::Jpeg,
            reason: "ICC chunk exceeds one JPEG APP2 segment",
        }
    })?;
    segments.extend_from_slice(&[0xff, 0xe2]);
    segments.extend_from_slice(&segment_len.to_be_bytes());
    segments.extend_from_slice(JPEG_ICC_HEADER);
    segments.extend_from_slice(&[sequence, chunk_count]);
    segments.extend_from_slice(chunk);
    Ok(())
}

fn insert_jpeg_iptc(jpeg: &mut Vec<u8>, payloads: &[Vec<u8>]) -> Result<(), ExportError> {
    let segments = jpeg_iptc_segments(payloads)?;
    jpeg.splice(2..2, segments);
    Ok(())
}

fn jpeg_iptc_segments(payloads: &[Vec<u8>]) -> Result<Vec<u8>, ExportError> {
    let mut segments = Vec::new();
    append_jpeg_iptc_segments(&mut segments, payloads)?;
    Ok(segments)
}

fn append_jpeg_iptc_segments(
    segments: &mut Vec<u8>,
    payloads: &[Vec<u8>],
) -> Result<(), ExportError> {
    for payload in payloads {
        let segment_len = payload
            .len()
            .checked_add(2)
            .and_then(|length| u16::try_from(length).ok())
            .ok_or(ExportError::IptcEncode {
                format: ExportFormat::Jpeg,
                reason: "payload exceeds one JPEG APP13 segment",
            })?;
        segments.extend_from_slice(&[0xff, 0xed]);
        segments.extend_from_slice(&segment_len.to_be_bytes());
        segments.extend_from_slice(payload);
    }
    Ok(())
}

fn insert_png_icc(png: &mut Vec<u8>, profile: &IccProfile) -> Result<(), ExportError> {
    let data = png_iccp_data(profile)?;
    let data_len = u32::try_from(data.len()).map_err(|_| ExportError::IccEncode {
        format: ExportFormat::Png,
        reason: "profile exceeds the PNG chunk size limit",
    })?;
    let idat = find_png_chunk(png, b"IDAT").ok_or(ExportError::IccEncode {
        format: ExportFormat::Png,
        reason: "encoder produced a PNG without an IDAT chunk",
    })?;

    let mut chunk = Vec::with_capacity(data.len() + 12);
    chunk.extend_from_slice(&data_len.to_be_bytes());
    chunk.extend_from_slice(b"iCCP");
    chunk.extend_from_slice(&data);
    let mut crc = crc32fast::Hasher::new();
    crc.update(b"iCCP");
    crc.update(&data);
    chunk.extend_from_slice(&crc.finalize().to_be_bytes());
    png.splice(idat..idat, chunk);
    Ok(())
}

fn png_iccp_data(profile: &IccProfile) -> Result<Vec<u8>, ExportError> {
    if profile.name.is_empty()
        || profile.name.len() > 79
        || profile.name.contains(&0)
        || profile.name.first() == Some(&b' ')
        || profile.name.last() == Some(&b' ')
    {
        return Err(ExportError::IccEncode {
            format: ExportFormat::Png,
            reason: "invalid PNG iCCP profile name",
        });
    }
    let mut compressor =
        flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    compressor
        .write_all(&profile.data)
        .map_err(|_| ExportError::IccEncode {
            format: ExportFormat::Png,
            reason: "could not compress the ICC profile",
        })?;
    let compressed = compressor.finish().map_err(|_| ExportError::IccEncode {
        format: ExportFormat::Png,
        reason: "could not finish compressing the ICC profile",
    })?;
    let mut data = Vec::with_capacity(profile.name.len() + 2 + compressed.len());
    data.extend_from_slice(&profile.name);
    data.extend_from_slice(&[0, 0]);
    data.extend_from_slice(&compressed);
    u32::try_from(data.len()).map_err(|_| ExportError::IccEncode {
        format: ExportFormat::Png,
        reason: "profile exceeds the PNG chunk size limit",
    })?;
    Ok(data)
}

fn insert_jpeg_xmp(jpeg: &mut Vec<u8>, xmp: &[u8]) -> Result<(), ExportError> {
    let segment = jpeg_xmp_segment(xmp)?;
    jpeg.splice(2..2, segment);
    Ok(())
}

fn jpeg_xmp_segment(xmp: &[u8]) -> Result<Vec<u8>, ExportError> {
    let mut segment = Vec::new();
    append_jpeg_xmp_segment(&mut segment, xmp)?;
    Ok(segment)
}

fn append_jpeg_xmp_segment(segment: &mut Vec<u8>, xmp: &[u8]) -> Result<(), ExportError> {
    let payload_len =
        JPEG_XMP_HEADER
            .len()
            .checked_add(xmp.len())
            .ok_or(ExportError::XmpEncode {
                format: ExportFormat::Jpeg,
                reason: "packet length overflow",
            })?;
    let segment_len = payload_len
        .checked_add(2)
        .and_then(|len| u16::try_from(len).ok())
        .ok_or(ExportError::XmpEncode {
            format: ExportFormat::Jpeg,
            reason: "packet exceeds one standard JPEG APP1 segment",
        })?;

    segment.reserve_exact(payload_len + 4);
    segment.extend_from_slice(&[0xff, 0xe1]);
    segment.extend_from_slice(&segment_len.to_be_bytes());
    segment.extend_from_slice(JPEG_XMP_HEADER);
    segment.extend_from_slice(xmp);
    Ok(())
}

fn insert_png_xmp(png: &mut Vec<u8>, xmp: &[u8]) -> Result<(), ExportError> {
    let data = png_xmp_itxt_data(xmp)?;
    let data_len = u32::try_from(data.len()).map_err(|_| ExportError::XmpEncode {
        format: ExportFormat::Png,
        reason: "packet exceeds the PNG chunk size limit",
    })?;

    let idat = find_png_chunk(png, b"IDAT").ok_or(ExportError::XmpEncode {
        format: ExportFormat::Png,
        reason: "encoder produced a PNG without an IDAT chunk",
    })?;

    let mut chunk = Vec::with_capacity(data.len() + 12);
    chunk.extend_from_slice(&data_len.to_be_bytes());
    chunk.extend_from_slice(b"iTXt");
    chunk.extend_from_slice(&data);
    let mut crc = crc32fast::Hasher::new();
    crc.update(b"iTXt");
    crc.update(&data);
    chunk.extend_from_slice(&crc.finalize().to_be_bytes());
    png.splice(idat..idat, chunk);
    Ok(())
}

fn png_xmp_itxt_data(xmp: &[u8]) -> Result<Vec<u8>, ExportError> {
    std::str::from_utf8(xmp).map_err(|_| ExportError::XmpEncode {
        format: ExportFormat::Png,
        reason: "packet is not valid UTF-8 for a PNG iTXt chunk",
    })?;
    let mut data = Vec::with_capacity(PNG_XMP_KEYWORD.len() + 5 + xmp.len());
    data.extend_from_slice(PNG_XMP_KEYWORD);
    data.extend_from_slice(&[0, 0, 0, 0, 0]);
    data.extend_from_slice(xmp);
    u32::try_from(data.len()).map_err(|_| ExportError::XmpEncode {
        format: ExportFormat::Png,
        reason: "packet exceeds the PNG chunk size limit",
    })?;
    Ok(data)
}

fn find_png_chunk(png: &[u8], wanted: &[u8; 4]) -> Option<usize> {
    let mut offset: usize = 8;
    while offset.checked_add(12)? <= png.len() {
        let length = u32::from_be_bytes(png.get(offset..offset + 4)?.try_into().ok()?) as usize;
        let chunk_end = offset.checked_add(12)?.checked_add(length)?;
        if chunk_end > png.len() {
            return None;
        }
        if png.get(offset + 4..offset + 8) == Some(wanted) {
            return Some(offset);
        }
        offset = chunk_end;
    }
    None
}

pub mod html;
pub mod poster;

#[cfg(test)]
mod options_tests;

#[cfg(test)]
mod publish_faults;

#[cfg(test)]
mod tests {
    use super::*;

    fn governor() -> MemoryGovernor {
        MemoryGovernor::new(1 << 30).unwrap()
    }
    use exif::{In, Tag, Value};
    use image::ImageReader;
    use std::io::BufReader;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let unique = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("fotella-export-{}-{unique}", std::process::id()));
            std::fs::create_dir(&path).expect("create test directory");
            Self(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> (u32, u32, Vec<u8>) {
        (
            2,
            2,
            vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 17, 34, 51, 0],
        )
    }

    const EXIF_DATE: &[u8] = b"2026:10:17 12:34:56\0";
    const XMP_PACKET: &[u8] = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:description>Known caption bytes</dc:description></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    const IPTC_PAYLOAD: &[u8] =
        b"Photoshop 3.0\08BIM\x04\x04\0\0\0\0\0\x0c\x1c\x02\x78\0\x07caption";

    /// A real wide-gamut source profile: Display P3, generated in-process by
    /// the colour engine from the published P3-D65 primaries and the sRGB
    /// transfer, so no third-party profile file is checked in.
    fn p3_profile() -> Vec<u8> {
        Profile::builtin(BuiltinProfile::DisplayP3)
            .icc_bytes()
            .to_vec()
    }

    fn srgb_profile() -> Vec<u8> {
        output_profile().icc_bytes().to_vec()
    }

    fn exif_date_chunk() -> Vec<u8> {
        let mut exif = Vec::new();
        exif.extend_from_slice(b"II");
        exif.extend_from_slice(&42_u16.to_le_bytes());
        exif.extend_from_slice(&8_u32.to_le_bytes());
        exif.extend_from_slice(&2_u16.to_le_bytes());
        exif.extend_from_slice(&0x0112_u16.to_le_bytes());
        exif.extend_from_slice(&3_u16.to_le_bytes());
        exif.extend_from_slice(&1_u32.to_le_bytes());
        exif.extend_from_slice(&6_u16.to_le_bytes());
        exif.extend_from_slice(&0_u16.to_le_bytes());
        exif.extend_from_slice(&0x0132_u16.to_le_bytes());
        exif.extend_from_slice(&2_u16.to_le_bytes());
        exif.extend_from_slice(&(EXIF_DATE.len() as u32).to_le_bytes());
        exif.extend_from_slice(&38_u32.to_le_bytes());
        exif.extend_from_slice(&0_u32.to_le_bytes());
        exif.extend_from_slice(EXIF_DATE);
        exif
    }

    fn source_with_metadata(dir: &TempDir) -> PathBuf {
        let path = dir.join("source.jpg");
        let (width, height, rgba) = fixture();
        let (pixels, remainder) = rgba.as_chunks::<4>();
        assert!(remainder.is_empty());
        let rgb: Vec<u8> = pixels
            .iter()
            .flat_map(|pixel| pixel[..3].iter().copied())
            .collect();
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 90);
        encoder.set_exif_metadata(exif_date_chunk()).unwrap();
        encoder
            .encode(&rgb, width, height, ExtendedColorType::Rgb8)
            .unwrap();

        let payload_len = JPEG_XMP_HEADER.len() + XMP_PACKET.len();
        let mut segment = Vec::new();
        segment.extend_from_slice(&[0xff, 0xe1]);
        segment.extend_from_slice(&((payload_len + 2) as u16).to_be_bytes());
        segment.extend_from_slice(JPEG_XMP_HEADER);
        segment.extend_from_slice(XMP_PACKET);
        bytes.splice(2..2, segment);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn jpeg_source_with_all_metadata(dir: &TempDir) -> PathBuf {
        let path = source_with_metadata(dir);
        let mut bytes = std::fs::read(&path).unwrap();
        let mut segments = Vec::new();
        append_jpeg_icc_segment(&mut segments, 0, 1, &p3_profile()).unwrap();
        let iptc_len = u16::try_from(IPTC_PAYLOAD.len() + 2).unwrap();
        segments.extend_from_slice(&[0xff, 0xed]);
        segments.extend_from_slice(&iptc_len.to_be_bytes());
        segments.extend_from_slice(IPTC_PAYLOAD);
        bytes.splice(2..2, segments);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn png_source_with_icc(dir: &TempDir) -> PathBuf {
        let path = dir.join("source-icc.png");
        let (width, height, rgba) = fixture();
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(&rgba, width, height, ExtendedColorType::Rgba8)
            .unwrap();
        insert_png_icc(
            &mut bytes,
            &IccProfile {
                name: b"Test profile".to_vec(),
                data: p3_profile(),
            },
        )
        .unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn png_source_with_compressed_xmp_after_pixels(dir: &TempDir) -> PathBuf {
        let path = dir.join("source-after-idat.png");
        let (width, height, rgba) = fixture();
        let mut bytes = Vec::new();
        let mut encoder = PngEncoder::new(&mut bytes);
        encoder.set_exif_metadata(exif_date_chunk()).unwrap();
        encoder
            .write_image(&rgba, width, height, ExtendedColorType::Rgba8)
            .unwrap();

        let mut compressor =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        compressor.write_all(XMP_PACKET).unwrap();
        let compressed = compressor.finish().unwrap();
        let mut data = Vec::new();
        data.extend_from_slice(PNG_XMP_KEYWORD);
        data.extend_from_slice(&[0, 1, 0, 0, 0]);
        data.extend_from_slice(&compressed);
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        chunk.extend_from_slice(b"iTXt");
        chunk.extend_from_slice(&data);
        let mut crc = crc32fast::Hasher::new();
        crc.update(b"iTXt");
        crc.update(&data);
        chunk.extend_from_slice(&crc.finalize().to_be_bytes());
        let iend = find_png_chunk(&bytes, b"IEND").unwrap();
        bytes.splice(iend..iend, chunk);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn assert_exif_date(path: &Path) {
        let file = std::fs::File::open(path).unwrap();
        let exif = exif::Reader::new()
            .read_from_container(&mut BufReader::new(file))
            .unwrap();
        let field = exif.get_field(Tag::DateTime, In::PRIMARY).unwrap();
        match &field.value {
            Value::Ascii(values) => {
                assert_eq!(values.as_slice(), [&EXIF_DATE[..EXIF_DATE.len() - 1]])
            }
            value => panic!("expected ASCII EXIF date bytes, got {value:?}"),
        }
        let orientation = exif.get_field(Tag::Orientation, In::PRIMARY).unwrap();
        assert_eq!(orientation.value.get_uint(0), Some(1));
    }

    fn read_xmp(path: &Path) -> Option<Vec<u8>> {
        let reader = ImageReader::open(path)
            .unwrap()
            .with_guessed_format()
            .unwrap();
        reader.into_decoder().unwrap().xmp_metadata().unwrap()
    }

    fn read_icc(path: &Path) -> Option<Vec<u8>> {
        read_icc_profile(&std::fs::read(path).unwrap())
            .unwrap()
            .map(|profile| profile.data)
    }

    fn read_iptc(path: &Path) -> Vec<Vec<u8>> {
        read_jpeg_iptc(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn refuses_to_overwrite_an_existing_file() {
        let dir = TempDir::new();
        let path = dir.join("existing.png");
        let sentinel = b"source photo must survive";
        std::fs::write(&path, sentinel).unwrap();
        let (width, height, rgba) = fixture();

        let error = export_rgba(width, height, &rgba, ExportFormat::Png, &path).unwrap_err();

        assert!(matches!(error, ExportError::DestinationExists { path: p } if p == path));
        assert_eq!(std::fs::read(&path).unwrap(), sentinel);
    }

    #[test]
    fn export_directory_is_created_with_marker_and_is_idempotent() {
        let album = TempDir::new();

        let first = ensure_export_directory(&album.0).unwrap();
        let marker = first.join(EXPORT_MARKER_NAME);
        assert_eq!(first, album.join(EXPORT_DIR_NAME));
        assert_eq!(std::fs::read(&marker).unwrap(), EXPORT_MARKER_CONTENT);

        let second = ensure_export_directory(&album.0).unwrap();
        assert_eq!(second, first);
        assert_eq!(std::fs::read(marker).unwrap(), EXPORT_MARKER_CONTENT);
    }

    #[test]
    fn pre_existing_marker_is_not_overwritten() {
        let album = TempDir::new();
        let export_directory = album.join(EXPORT_DIR_NAME);
        std::fs::create_dir(&export_directory).unwrap();
        let marker = export_directory.join(EXPORT_MARKER_NAME);
        let sentinel = b"existing marker belongs to the caller\n";
        std::fs::write(&marker, sentinel).unwrap();

        let returned = ensure_export_directory(&album.0).unwrap();

        assert_eq!(returned, export_directory);
        assert_eq!(std::fs::read(marker).unwrap(), sentinel);
    }

    #[test]
    fn successive_numbered_exports_in_export_directory_are_distinct() {
        let album = TempDir::new();
        let export_directory = ensure_export_directory(&album.0).unwrap();
        let first = export_directory.join("photo-fotella.jpg");
        let second = export_directory.join("photo-fotella-2.jpg");
        let (width, height, rgba) = fixture();

        export_rgba(width, height, &rgba, ExportFormat::Jpeg, &first).unwrap();
        let error = export_rgba(width, height, &rgba, ExportFormat::Jpeg, &first).unwrap_err();
        assert!(matches!(error, ExportError::DestinationExists { path } if path == first));
        export_rgba(width, height, &rgba, ExportFormat::Jpeg, &second).unwrap();

        assert!(first.is_file());
        assert!(second.is_file());
        assert_ne!(first, second);
    }

    #[test]
    fn png_decodes_to_the_exact_exported_pixels() {
        let dir = TempDir::new();
        let path = dir.join("round-trip.png");
        let (width, height, rgba) = fixture();

        export_rgba(width, height, &rgba, ExportFormat::Png, &path).unwrap();
        let decoded = ImageReader::open(&path)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgba8();

        assert_eq!(decoded.dimensions(), (width, height));
        assert_eq!(decoded.into_raw(), rgba);
    }

    #[test]
    fn carries_known_exif_and_xmp_bytes_into_both_formats() {
        let dir = TempDir::new();
        let source = source_with_metadata(&dir);
        let (width, height, rgba) = fixture();

        for (name, format) in [
            ("carried.png", ExportFormat::Png),
            ("carried.jpg", ExportFormat::Jpeg),
        ] {
            let path = dir.join(name);
            export_rgba_with_metadata(
                width,
                height,
                &rgba,
                format,
                &path,
                MetadataPolicy::CarryFrom(&source),
            )
            .unwrap();

            assert_exif_date(&path);
            assert_eq!(read_xmp(&path).as_deref(), Some(XMP_PACKET));
        }
    }

    #[test]
    fn carries_compressed_png_xmp_found_after_pixel_data() {
        let dir = TempDir::new();
        let source = png_source_with_compressed_xmp_after_pixels(&dir);
        let path = dir.join("carried.jpg");
        let (width, height, rgba) = fixture();

        export_rgba_with_metadata(
            width,
            height,
            &rgba,
            ExportFormat::Jpeg,
            &path,
            MetadataPolicy::CarryFrom(&source),
        )
        .unwrap();

        assert_exif_date(&path);
        assert_eq!(read_xmp(&path).as_deref(), Some(XMP_PACKET));
    }

    #[test]
    fn extended_jpeg_xmp_returns_an_error_instead_of_losing_bytes() {
        let dir = TempDir::new();
        let source = source_with_metadata(&dir);
        let mut bytes = std::fs::read(&source).unwrap();
        let payload_len = JPEG_EXTENDED_XMP_HEADER.len() + 40;
        let mut segment = Vec::new();
        segment.extend_from_slice(&[0xff, 0xe1]);
        segment.extend_from_slice(&((payload_len + 2) as u16).to_be_bytes());
        segment.extend_from_slice(JPEG_EXTENDED_XMP_HEADER);
        segment.extend_from_slice(&[0; 40]);
        bytes.splice(2..2, segment);
        std::fs::write(&source, bytes).unwrap();
        let path = dir.join("must-not-exist.jpg");
        let (width, height, rgba) = fixture();

        let error = export_rgba_with_metadata(
            width,
            height,
            &rgba,
            ExportFormat::Jpeg,
            &path,
            MetadataPolicy::CarryFrom(&source),
        )
        .unwrap_err();

        assert!(matches!(
            error,
            ExportError::XmpRead {
                reason: "Extended XMP is present and cannot be carried without loss",
                ..
            }
        ));
        assert!(!path.exists());
    }

    #[test]
    fn strip_embeds_the_output_profile_and_omits_exif_xmp_and_iptc() {
        let dir = TempDir::new();
        let source = jpeg_source_with_all_metadata(&dir);
        let (width, height, rgba) = fixture();
        let stripped = dir.join("stripped.jpg");

        export_rgba_with_metadata(
            width,
            height,
            &rgba,
            ExportFormat::Jpeg,
            &stripped,
            MetadataPolicy::Strip(&source),
        )
        .unwrap();

        assert_eq!(read_icc(&stripped), Some(srgb_profile()));
        let file = std::fs::File::open(&stripped).unwrap();
        assert!(
            exif::Reader::new()
                .read_from_container(&mut BufReader::new(file))
                .is_err(),
            "stripped output unexpectedly contains EXIF"
        );
        assert_eq!(read_xmp(&stripped), None);
        assert!(read_iptc(&stripped).is_empty());
    }

    #[test]
    fn source_profile_is_never_copied_onto_the_output() {
        let dir = TempDir::new();
        let jpeg_source = jpeg_source_with_all_metadata(&dir);
        let png_source = png_source_with_icc(&dir);
        let (width, height, rgba) = fixture();

        for (index, (source, format)) in [
            (&jpeg_source, ExportFormat::Jpeg),
            (&png_source, ExportFormat::Png),
        ]
        .into_iter()
        .enumerate()
        {
            for (policy_name, policy) in [
                ("strip", MetadataPolicy::Strip(source.as_path())),
                ("carry", MetadataPolicy::CarryFrom(source.as_path())),
            ] {
                let output = dir.join(&format!("never-copied-{index}-{policy_name}.out"));
                let record =
                    export_rgba_with_report(width, height, &rgba, format, &output, policy).unwrap();
                assert_eq!(read_icc(source), Some(p3_profile()));
                assert_eq!(read_icc(&output), Some(srgb_profile()));
                assert_eq!(record.source_space, SourceSpace::Measured);
                assert_eq!(
                    record.input_profile.as_ref(),
                    Some(Profile::builtin(BuiltinProfile::DisplayP3).info())
                );
                assert_eq!(&record.export_space, output_profile().info());
                assert!(record.converted);
            }
        }
    }

    #[test]
    fn iptc_is_carried_or_stripped_according_to_policy() {
        let dir = TempDir::new();
        let source = jpeg_source_with_all_metadata(&dir);
        let carried = dir.join("iptc-carried.jpg");
        let stripped = dir.join("iptc-stripped.jpg");
        let (width, height, rgba) = fixture();

        export_rgba_with_metadata(
            width,
            height,
            &rgba,
            ExportFormat::Jpeg,
            &carried,
            MetadataPolicy::CarryFrom(&source),
        )
        .unwrap();
        export_rgba_with_metadata(
            width,
            height,
            &rgba,
            ExportFormat::Jpeg,
            &stripped,
            MetadataPolicy::Strip(&source),
        )
        .unwrap();

        assert_eq!(read_iptc(&carried), vec![IPTC_PAYLOAD.to_vec()]);
        assert_eq!(read_icc(&carried), Some(srgb_profile()));
        assert!(read_iptc(&stripped).is_empty());
        assert_eq!(read_icc(&stripped), Some(srgb_profile()));
    }

    #[test]
    fn png_iccp_is_the_srgb_output_profile_under_both_policies() {
        let dir = TempDir::new();
        let source = png_source_with_icc(&dir);
        let (width, height, rgba) = fixture();

        for (name, policy) in [
            ("icc-strip.png", MetadataPolicy::Strip(source.as_path())),
            ("icc-carry.png", MetadataPolicy::CarryFrom(source.as_path())),
        ] {
            let output = dir.join(name);
            export_rgba_with_metadata(width, height, &rgba, ExportFormat::Png, &output, policy)
                .unwrap();
            assert_eq!(read_icc(&output), Some(srgb_profile()));
        }
    }

    #[test]
    fn jpeg_icc_profiles_are_split_and_reassembled_without_loss() {
        // The container mechanics, independent of which profile is written:
        // a payload over two APP2 segments long splits and reassembles.
        let dir = TempDir::new();
        let source = source_with_metadata(&dir);
        let large_profile: Vec<u8> = (0..(MAX_JPEG_ICC_CHUNK * 2 + 17))
            .map(|index| (index % 251) as u8)
            .collect();
        let mut output_bytes = std::fs::read(&source).unwrap();
        insert_jpeg_icc(&mut output_bytes, &large_profile).unwrap();

        assert_eq!(
            read_icc_profile(&output_bytes).unwrap().map(|p| p.data),
            Some(large_profile)
        );
        let segment_count = read_jpeg_segments(&output_bytes)
            .unwrap()
            .into_iter()
            .filter(|(marker, payload)| *marker == 0xe2 && payload.starts_with(JPEG_ICC_HEADER))
            .count();
        assert_eq!(segment_count, 3);
    }

    #[test]
    fn png_pixels_round_trip_exactly_under_both_metadata_policies() {
        let dir = TempDir::new();
        let source = source_with_metadata(&dir);
        let (width, height, rgba) = fixture();

        for (name, policy) in [
            ("strip.png", MetadataPolicy::Strip(source.as_path())),
            ("carry.png", MetadataPolicy::CarryFrom(source.as_path())),
        ] {
            let path = dir.join(name);
            export_rgba_with_metadata(width, height, &rgba, ExportFormat::Png, &path, policy)
                .unwrap();
            let decoded = ImageReader::open(&path)
                .unwrap()
                .decode()
                .unwrap()
                .to_rgba8();
            assert_eq!(decoded.into_raw(), rgba, "pixel mismatch for {name}");
        }
    }

    #[test]
    fn carry_from_refuses_to_overwrite_an_existing_file() {
        let dir = TempDir::new();
        let source = source_with_metadata(&dir);
        let path = dir.join("existing.png");
        let sentinel = b"destination must survive";
        std::fs::write(&path, sentinel).unwrap();
        let (width, height, rgba) = fixture();

        let error = export_rgba_with_metadata(
            width,
            height,
            &rgba,
            ExportFormat::Png,
            &path,
            MetadataPolicy::CarryFrom(&source),
        )
        .unwrap_err();

        assert!(matches!(error, ExportError::DestinationExists { path: p } if p == path));
        assert_eq!(std::fs::read(&path).unwrap(), sentinel);
    }

    #[test]
    fn jpeg_writes_a_decodable_rgb_image() {
        let dir = TempDir::new();
        let path = dir.join("export.jpg");
        let (width, height, rgba) = fixture();

        export_rgba(width, height, &rgba, ExportFormat::Jpeg, &path).unwrap();
        let decoded = ImageReader::open(&path).unwrap().decode().unwrap();

        assert_eq!((decoded.width(), decoded.height()), (width, height));
    }

    #[test]
    fn invalid_buffer_is_a_typed_error_and_creates_no_file() {
        let dir = TempDir::new();
        let path = dir.join("invalid.png");

        let error = export_rgba(2, 2, &[0; 15], ExportFormat::Png, &path).unwrap_err();

        assert!(matches!(
            error,
            ExportError::InvalidBufferLength {
                expected: Some(16),
                actual: 15,
                ..
            }
        ));
        assert!(!path.exists());
    }

    // ---- Colour: convert, then embed the profile that describes the output.

    /// Linear P3-D65 to linear Rec.709 (sRGB primaries). Published constants,
    /// written out here so the acceptance test does not check the colour
    /// engine against itself.
    const P3_TO_REC709: [[f64; 3]; 3] = [
        [1.224_940_1, -0.224_940_4, 0.0],
        [-0.042_056_9, 1.042_057_1, 0.0],
        [-0.019_637_6, -0.078_636_1, 1.098_273_5],
    ];

    fn srgb_eotf(x: f64) -> f64 {
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }

    fn srgb_oetf(v: f64) -> f64 {
        if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    }

    /// Linear Rec.709 for an 8-bit P3-encoded pixel.
    fn p3_code_to_linear_709(code: [u8; 3]) -> [f64; 3] {
        let lin = code.map(|c| srgb_eotf(f64::from(c) / 255.0));
        P3_TO_REC709.map(|row| row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2])
    }

    fn png_with_profile(path: &Path, rgb: &[u8], width: u32, height: u32, icc: Option<&[u8]>) {
        let mut bytes = Vec::new();
        let mut encoder = PngEncoder::new(&mut bytes);
        if let Some(icc) = icc {
            encoder.set_icc_profile(icc.to_vec()).unwrap();
        }
        encoder
            .write_image(rgb, width, height, ExtendedColorType::Rgb8)
            .unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// P3-encoded patches whose colours sit inside the sRGB gamut, so the
    /// export does not need to clip them.
    const P3_PATCHES: [[u8; 3]; 5] = [
        [200, 120, 80],
        [90, 160, 200],
        [128, 128, 128],
        [120, 180, 110],
        [230, 200, 90],
    ];

    /// The acceptance test the plan names for increment 5. A Display P3
    /// photo is decoded into the working space and exported. The output must
    /// embed sRGB, not P3, and decoding its pixels through the embedded
    /// profile must give the source colours: every channel within one 8-bit
    /// code of an independent matrix oracle. Reading the same pixels as P3,
    /// which is what pasting the source profile would claim, must miss by
    /// more, so the test can tell the honest file from the old one.
    #[test]
    fn export_profile_describes_transformed_pixels() {
        let dir = TempDir::new();
        let source = dir.join("p3.png");
        let rgb: Vec<u8> = P3_PATCHES.concat();
        let width = P3_PATCHES.len() as u32;
        png_with_profile(&source, &rgb, width, 1, Some(&p3_profile()));

        let decoded = fotella_image::decode_working_file(&source).unwrap();
        let p3_info = Profile::builtin(BuiltinProfile::DisplayP3).info().clone();
        assert_eq!(decoded.source, SourceColour::Embedded(p3_info.clone()));

        let output = dir.join("p3-fotella.png");
        let record = export_linear(
            &decoded.image,
            &decoded.source,
            ExportFormat::Png,
            &output,
            MetadataPolicy::Strip(&source),
            &governor(),
        )
        .unwrap();
        assert_eq!(
            record,
            ColourRecord {
                input_profile: Some(p3_info),
                source_space: SourceSpace::Measured,
                export_space: output_profile().info().clone(),
                converted: true,
                durability: Durability::Confirmed,
            }
        );

        let embedded = read_icc(&output).expect("output embeds a profile");
        assert_eq!(embedded, srgb_profile(), "output embeds sRGB");
        assert_ne!(embedded, p3_profile(), "the source profile is not pasted");
        let described = Profile::parse(&embedded).unwrap();
        assert_eq!(
            described.info().description.as_deref(),
            Some("sRGB IEC61966-2.1")
        );

        let written = ImageReader::open(&output)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgb8()
            .into_raw();
        let mut worst_honest = 0i32;
        let mut worst_lie = 0i32;
        for (patch, out) in P3_PATCHES.iter().zip(written.as_chunks::<3>().0) {
            let want = p3_code_to_linear_709(*patch);
            for (c, &w) in want.iter().enumerate() {
                assert!((0.0..=1.0).contains(&w), "patch {patch:?} must be in gamut");
                let want_code = (srgb_oetf(w) * 255.0).round() as i32;
                worst_honest = worst_honest.max((i32::from(out[c]) - want_code).abs());
            }
            // Read the written pixels as if the P3 profile described them.
            let as_p3 = p3_code_to_linear_709(*out);
            for c in 0..3 {
                let lie_code = (srgb_oetf(as_p3[c].clamp(0.0, 1.0)) * 255.0).round() as i32;
                let want_code = (srgb_oetf(want[c]) * 255.0).round() as i32;
                worst_lie = worst_lie.max((lie_code - want_code).abs());
            }
        }
        assert!(
            worst_honest <= 1,
            "worst error through the embedded profile {worst_honest}"
        );
        assert!(
            worst_lie > 3,
            "reading as P3 must be detectably wrong, got {worst_lie}"
        );
        println!(
            "acceptance: worst honest error {worst_honest} code(s), as-P3 error {worst_lie} codes"
        );
    }

    #[test]
    fn no_profile_source_falls_back_to_srgb_and_records_the_assumption() {
        let dir = TempDir::new();
        let source = dir.join("untagged.png");
        let rgb = [12u8, 130, 250, 64, 64, 64];
        png_with_profile(&source, &rgb, 2, 1, None);

        // Working-space path: decode records the assumption, export keeps it.
        let decoded = fotella_image::decode_working_file(&source).unwrap();
        assert_eq!(decoded.source, SourceColour::AssumedSrgb);
        let linear_out = dir.join("linear.png");
        let record = export_linear(
            &decoded.image,
            &decoded.source,
            ExportFormat::Png,
            &linear_out,
            MetadataPolicy::CarryFrom(&source),
            &governor(),
        )
        .unwrap();
        assert_eq!(record.input_profile, None);
        assert_eq!(record.source_space, SourceSpace::AssumedSrgb);
        assert!(record.converted);
        assert_eq!(read_icc(&linear_out), Some(srgb_profile()));
        let written = ImageReader::open(&linear_out)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgb8();
        for (got, want) in written.as_raw().iter().zip(rgb) {
            assert!(
                got.abs_diff(want) <= 1,
                "sRGB in, sRGB out: {got} vs {want}"
            );
        }

        // Byte path: the pixels are already sRGB, so they are written as is.
        let byte_out = dir.join("bytes.png");
        let rgba = [12u8, 130, 250, 255, 64, 64, 64, 255];
        let record = export_rgba_with_report(
            2,
            1,
            &rgba,
            ExportFormat::Png,
            &byte_out,
            MetadataPolicy::Strip(&source),
        )
        .unwrap();
        assert_eq!(record.source_space, SourceSpace::AssumedSrgb);
        assert!(!record.converted);
        assert_eq!(read_icc(&byte_out), Some(srgb_profile()));
        let written = ImageReader::open(&byte_out)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgba8();
        assert_eq!(written.into_raw(), rgba);
    }

    #[test]
    fn byte_export_converts_source_profile_pixels_into_srgb() {
        let dir = TempDir::new();
        let source = dir.join("p3.png");
        let rgb: Vec<u8> = P3_PATCHES.concat();
        let width = P3_PATCHES.len() as u32;
        png_with_profile(&source, &rgb, width, 1, Some(&p3_profile()));
        let rgba: Vec<u8> = P3_PATCHES
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();

        let output = dir.join("bytes.png");
        let record = export_rgba_with_report(
            width,
            1,
            &rgba,
            ExportFormat::Png,
            &output,
            MetadataPolicy::Strip(&source),
        )
        .unwrap();

        assert!(record.converted);
        assert_eq!(read_icc(&output), Some(srgb_profile()));
        let written = ImageReader::open(&output)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgb8();
        for (patch, out) in P3_PATCHES.iter().zip(written.as_raw().as_chunks::<3>().0) {
            let want = p3_code_to_linear_709(*patch);
            for c in 0..3 {
                let want_code = (srgb_oetf(want[c]) * 255.0).round() as i32;
                assert!(
                    (i32::from(out[c]) - want_code).abs() <= 1,
                    "patch {patch:?} channel {c}: {} vs {want_code}",
                    out[c]
                );
            }
        }
    }

    #[test]
    fn same_pixels_export_to_the_same_bytes_twice() {
        let dir = TempDir::new();
        let source = dir.join("p3.png");
        let rgb: Vec<u8> = P3_PATCHES.concat();
        png_with_profile(
            &source,
            &rgb,
            P3_PATCHES.len() as u32,
            1,
            Some(&p3_profile()),
        );
        let decoded = fotella_image::decode_working_file(&source).unwrap();

        for format in [ExportFormat::Png, ExportFormat::Jpeg] {
            let first = dir.join(&format!("first-{format:?}"));
            let second = dir.join(&format!("second-{format:?}"));
            for path in [&first, &second] {
                export_linear(
                    &decoded.image,
                    &decoded.source,
                    format,
                    path,
                    MetadataPolicy::Strip(&source),
                    &governor(),
                )
                .unwrap();
            }
            let first = std::fs::read(first).unwrap();
            assert!(!first.is_empty());
            assert_eq!(
                first,
                std::fs::read(second).unwrap(),
                "{format:?} bytes differ"
            );
        }
    }

    #[test]
    fn broken_or_unknown_source_profile_is_refused_and_writes_nothing() {
        let dir = TempDir::new();
        let garbage: Vec<u8> = (0..1024).map(|index| (index % 251) as u8).collect();
        let mut cmyk = srgb_profile();
        cmyk[16..20].copy_from_slice(b"CMYK");
        let (width, height, rgba) = fixture();

        for (name, icc) in [("garbage", garbage), ("cmyk", cmyk)] {
            let source = dir.join(&format!("{name}.png"));
            png_with_profile(
                &source,
                &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
                2,
                2,
                Some(&icc),
            );
            for policy in [
                MetadataPolicy::Strip(source.as_path()),
                MetadataPolicy::CarryFrom(source.as_path()),
            ] {
                let output = dir.join(&format!("{name}-out.png"));
                let error = export_rgba_with_report(
                    width,
                    height,
                    &rgba,
                    ExportFormat::Png,
                    &output,
                    policy,
                )
                .unwrap_err();
                assert!(
                    matches!(&error, ExportError::IccProfile { path, .. } if *path == source),
                    "{name}: {error}"
                );
                assert!(error.to_string().contains("colour profile of"), "{error}");
                assert!(!output.exists(), "{name}: nothing is written");
            }
            // The working-space decode refuses the same file.
            assert!(matches!(
                fotella_image::decode_working_file(&source),
                Err(fotella_image::ImageError::Colour { .. })
            ));
        }
    }

    /// The streaming writer must carry metadata exactly as the buffered writer
    /// does. JPEG goes through the same encoder, so for the same RGBA8 pixels
    /// the streamed file is byte-identical to the buffered one, which pins
    /// the segment order after SOI. PNG uses its own row encoder, so its
    /// IDAT differs, but every other chunk must match in content and order
    /// and the decoded pixels must be equal.
    #[test]
    fn streamed_export_carries_metadata_like_the_buffered_writer() {
        let dir = TempDir::new();
        let (w, h) = (37u32, 23u32);
        let srgb: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                [(x * 7) as u8, (y * 11) as u8, ((x * y) % 251) as u8, 255]
            })
            .collect();
        let image = LinearImage::from_srgb8(w, h, &srgb).unwrap();
        // The RGBA8 the streaming writer quantises to, built by its own
        // converter so the buffered writer gets the same pixels.
        let transform = Transform::from_working(output_profile()).unwrap();
        let px = image.pixels();
        let mut read = |y: u32, row: &mut [[f32; 4]]| {
            let s = (y * w) as usize;
            row.copy_from_slice(&px[s..s + w as usize]);
            Ok(())
        };
        let mut rows = RowConverter::new(w, &transform, &mut read);
        let mut rgba = Vec::new();
        for y in 0..h {
            rgba.extend_from_slice(rows.rgba(y).unwrap());
        }
        let chunks = |png: &[u8]| -> Vec<([u8; 4], Vec<u8>)> {
            let mut out = Vec::new();
            let mut at = 8;
            while at + 12 <= png.len() {
                let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
                let kind: [u8; 4] = png[at + 4..at + 8].try_into().unwrap();
                if &kind != b"IDAT" {
                    out.push((kind, png[at + 8..at + 8 + len].to_vec()));
                }
                at += 12 + len;
            }
            out
        };

        let jpeg_source = jpeg_source_with_all_metadata(&dir);
        let png_source = png_source_with_compressed_xmp_after_pixels(&dir);
        let governor = governor();
        for (format, source, ext) in [
            (ExportFormat::Jpeg, &jpeg_source, "jpg"),
            (ExportFormat::Png, &png_source, "png"),
        ] {
            let policy = MetadataPolicy::CarryFrom(source);
            let streamed = dir.join(&format!("streamed.{ext}"));
            export_linear(
                &image,
                &SourceColour::AssumedSrgb,
                format,
                &streamed,
                policy,
                &governor,
            )
            .unwrap();
            assert!(governor.snapshot().is_settled());
            let bytes = std::fs::read(source).unwrap();
            let descriptive = read_descriptive(source, &bytes, policy).unwrap();
            let buffered = dir.join(&format!("buffered.{ext}"));
            write_encoded(
                w,
                h,
                &rgba,
                format,
                &buffered,
                &descriptive,
                JPEG_QUALITY_AUTOMATIC,
            )
            .unwrap();
            let (got, want) = (
                std::fs::read(&streamed).unwrap(),
                std::fs::read(&buffered).unwrap(),
            );
            assert_exif_date(&streamed);
            assert_eq!(read_xmp(&streamed).as_deref(), Some(XMP_PACKET));
            assert_eq!(read_icc(&streamed), Some(srgb_profile()));
            match format {
                ExportFormat::Jpeg => {
                    assert_eq!(read_iptc(&streamed), vec![IPTC_PAYLOAD.to_vec()]);
                    assert!(
                        got == want,
                        "streamed JPEG differs from the buffered writer"
                    );
                }
                ExportFormat::Png => {
                    assert_eq!(chunks(&got), chunks(&want));
                    let decode =
                        |p: &Path| ImageReader::open(p).unwrap().decode().unwrap().to_rgba8();
                    assert_eq!(decode(&streamed).into_raw(), rgba);
                    assert_eq!(decode(&buffered).into_raw(), rgba);
                }
            }
        }
    }

    /// A failed streaming export removes the file it created.
    #[test]
    fn failed_streamed_export_leaves_no_file() {
        let dir = TempDir::new();
        let (w, h) = (16u32, 16u32);
        let out = dir.join("partial.png");
        let governor = governor();
        let mut read = |y: u32, _row: &mut [[f32; 4]]| -> Result<(), ExportError> {
            if y == 9 {
                return Err(ExportError::Memory {
                    source: MemoryError::ArithmeticOverflow { context: "planted" },
                });
            }
            Ok(())
        };
        let err = export_rows(
            w,
            h,
            &mut read,
            &SourceColour::AssumedSrgb,
            ExportFormat::Png,
            &out,
            MetadataPolicy::Strip(&out),
            &governor,
            JPEG_QUALITY_AUTOMATIC,
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::Memory { .. }));
        assert!(!out.exists());
        assert!(governor.snapshot().is_settled());
    }

    /// The tiled export reads one tile at a time and must write the same file
    /// as the contiguous export. The source is 37 x 23 RGB8, so an 8-pixel
    /// tile grid has partial tiles on the right and bottom edges, and both
    /// memory-backed and spilled storage are exported.
    #[test]
    fn export_tiled_matches_export_linear_and_releases_leases() {
        let dir = TempDir::new();
        let (width, height) = (37u32, 23u32);
        let rgb: Vec<u8> = (0..width * height)
            .flat_map(|i| {
                let (x, y) = (i % width, i / width);
                [
                    (x * 255 / (width - 1)) as u8,
                    (y * 255 / (height - 1)) as u8,
                    ((x * 7 + y * 13) % 256) as u8,
                ]
            })
            .collect();
        let source = dir.join("source.png");
        png_with_profile(&source, &rgb, width, height, Some(&p3_profile()));
        let decoded = fotella_image::decode_working_file(&source).unwrap();
        let governor = MemoryGovernor::new(64 * 1024 * 1024).unwrap();
        let memory = TiledImage::from_linear(&decoded.image, 8, 2, &governor).unwrap();
        let spilled = TiledImage::spill_from_linear(&decoded.image, 8, 2, &governor).unwrap();
        assert_eq!(memory.tile_grid(), (5, 3));
        let frames_bytes = governor.snapshot().active_bytes;

        for (format, ext) in [(ExportFormat::Jpeg, "jpg"), (ExportFormat::Png, "png")] {
            let linear_out = dir.join(&format!("linear.{ext}"));
            let r_lin = export_linear(
                &decoded.image,
                &decoded.source,
                format,
                &linear_out,
                MetadataPolicy::Strip(&source),
                &governor,
            )
            .unwrap();
            let want = std::fs::read(&linear_out).unwrap();
            for (label, tiled) in [("memory", &memory), ("spilled", &spilled)] {
                let tiled_out = dir.join(&format!("tiled-{label}.{ext}"));
                let r_til = export_tiled(
                    tiled,
                    &decoded.source,
                    format,
                    &tiled_out,
                    MetadataPolicy::Strip(&source),
                    &governor,
                )
                .unwrap();
                assert_eq!(r_lin, r_til);
                assert_eq!(want, std::fs::read(&tiled_out).unwrap(), "{label} {ext}");
                // The frames still hold their own leases; the export's
                // leases all came back.
                let snap = governor.snapshot();
                assert_eq!(snap.active_bytes, frames_bytes);
                assert_eq!(snap.active_leases, 2);
            }
        }
        drop((memory, spilled));
        let snap = governor.snapshot();
        assert!(snap.leases_opened > 2);
        assert_eq!(snap.active_bytes, 0);
        assert_eq!(snap.granted_bytes, snap.returned_bytes);
        assert_eq!(snap.active_leases, 0);
    }

    fn folder_names(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn stream_gradient(path: &Path, format: ExportFormat) -> ColourRecord {
        let mut read = |y: u32, row: &mut [[f32; 4]]| -> Result<(), ExportError> {
            for (x, px) in row.iter_mut().enumerate() {
                *px = [x as f32 / 15.0, y as f32 / 15.0, 0.5, 1.0];
            }
            Ok(())
        };
        export_rows(
            16,
            16,
            &mut read,
            &SourceColour::AssumedSrgb,
            format,
            path,
            MetadataPolicy::Strip(path),
            &governor(),
            JPEG_QUALITY_AUTOMATIC,
        )
        .unwrap()
    }

    /// Both export paths publish through the staged writer: the record says
    /// the folder entry is confirmed, the bytes decode, and the folder holds
    /// the one file with no stage left beside it.
    #[test]
    fn both_paths_publish_a_confirmed_decodable_file_and_leave_no_stage() {
        for (format, name) in [(ExportFormat::Png, "o.png"), (ExportFormat::Jpeg, "o.jpg")] {
            let dir = TempDir::new();
            let (w, h, rgba) = fixture();
            let buffered = dir.join(name);
            let record = export_rgba(w, h, &rgba, format, &buffered).unwrap();
            assert_eq!(record.durability, Durability::Confirmed);
            let decoded = ImageReader::open(&buffered).unwrap().decode().unwrap();
            assert_eq!((decoded.width(), decoded.height()), (w, h));

            let streamed = dir.join(&format!("s-{name}"));
            let record = stream_gradient(&streamed, format);
            assert_eq!(record.durability, Durability::Confirmed);
            let decoded = ImageReader::open(&streamed).unwrap().decode().unwrap();
            assert_eq!((decoded.width(), decoded.height()), (16, 16));

            assert_eq!(
                folder_names(&dir),
                vec![name.to_owned(), format!("s-{name}")]
            );
        }
    }

    fn real_output(format: ExportFormat) -> Vec<u8> {
        let dir = TempDir::new();
        let (w, h, rgba) = fixture();
        let path = dir.join("real");
        export_rgba(w, h, &rgba, format, &path).unwrap();
        std::fs::read(path).unwrap()
    }

    fn check(format: ExportFormat, bytes: &[u8], w: u32, h: u32) -> Result<(), String> {
        let mut cursor = Cursor::new(bytes);
        match format {
            ExportFormat::Png => validate_png(&mut cursor, w, h),
            ExportFormat::Jpeg => validate_jpeg(&mut cursor, w, h),
        }
    }

    #[test]
    fn validators_accept_a_real_output() {
        for format in [ExportFormat::Png, ExportFormat::Jpeg] {
            check(format, &real_output(format), 2, 2).unwrap();
        }
    }

    #[test]
    fn validators_reject_every_truncation() {
        for format in [ExportFormat::Png, ExportFormat::Jpeg] {
            let bytes = real_output(format);
            for len in 0..bytes.len() {
                assert!(
                    check(format, &bytes[..len], 2, 2).is_err(),
                    "{format:?} cut to {len} of {} bytes was accepted",
                    bytes.len()
                );
            }
        }
    }

    #[test]
    fn validators_reject_trailing_garbage_and_a_wrong_size() {
        for format in [ExportFormat::Png, ExportFormat::Jpeg] {
            let mut bytes = real_output(format);
            assert!(check(format, &bytes, 3, 2).is_err(), "{format:?} width");
            assert!(check(format, &bytes, 2, 3).is_err(), "{format:?} height");
            bytes.push(0);
            assert!(check(format, &bytes, 2, 2).is_err(), "{format:?} trailing");
        }
    }

    #[test]
    fn png_validator_rejects_a_flipped_crc_byte() {
        let mut bytes = real_output(ExportFormat::Png);
        // Signature (8), IHDR length and name (8), IHDR body (13): the next
        // four bytes are the IHDR CRC.
        bytes[8 + 8 + 13] ^= 1;
        let why = validate_png(&mut Cursor::new(&bytes), 2, 2).unwrap_err();
        assert!(why.contains("IHDR") && why.contains("CRC"), "{why}");
    }
}
