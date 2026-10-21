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

use flate2::read::ZlibDecoder;
use fotella_image::{
    BuiltinProfile, ColourError, LinearImage, Profile, ProfileInfo, SourceColour, Transform,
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

/// Marker name written by this product before it was renamed from Grainfold.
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
            Self::InvalidBufferLength { .. }
            | Self::DestinationExists { .. }
            | Self::XmpRead { .. }
            | Self::XmpEncode { .. }
            | Self::IccRead { .. }
            | Self::IccEncode { .. }
            | Self::IptcRead { .. }
            | Self::IptcEncode { .. } => None,
        }
    }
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

/// The export profile. Year one has exactly one.
fn output_profile() -> &'static Profile {
    Profile::builtin(BuiltinProfile::Srgb)
}

/// Write sRGB-encoded RGBA8 pixels with no source photo to a new file.
///
/// With no source there is no profile to read, so the pixels are taken as
/// sRGB, written unchanged, and described by the embedded sRGB profile.
///
/// The destination is opened with the operating system's exclusive-create
/// operation. If anything already occupies `path`, this function returns
/// [`ExportError::DestinationExists`] without changing its contents.
pub fn export_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
) -> Result<ColourRecord, ExportError> {
    validate_buffer(width, height, rgba)?;
    write_encoded(width, height, rgba, format, path, &Metadata::default())?;
    Ok(ColourRecord {
        input_profile: None,
        source_space: SourceSpace::AssumedSrgb,
        export_space: output_profile().info().clone(),
        converted: false,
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
/// The destination uses the operating system's exclusive-create operation in
/// both modes. If anything already occupies `path`, this function returns
/// [`ExportError::DestinationExists`] without changing its contents.
pub fn export_rgba_with_report(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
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
        write_encoded(width, height, rgba, format, path, &descriptive)?;
        return Ok(ColourRecord {
            input_profile: None,
            source_space: SourceSpace::AssumedSrgb,
            export_space: output.info().clone(),
            converted: false,
        });
    };
    let record = |converted| ColourRecord {
        input_profile: Some(source_profile.info().clone()),
        source_space: SourceSpace::Measured,
        export_space: output.info().clone(),
        converted,
    };
    // A source that already embeds Fotella's exact output profile is already
    // in the output encoding; converting would only add rounding.
    if source_profile.icc_bytes() == output.icc_bytes() {
        write_encoded(width, height, rgba, format, path, &descriptive)?;
        return Ok(record(false));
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
    write_encoded(width, height, &out, format, path, &descriptive)?;
    Ok(record(true))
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
/// The destination uses the operating system's exclusive-create operation. If
/// anything already occupies `path`, this function returns
/// [`ExportError::DestinationExists`] without changing its contents.
pub fn export_linear(
    image: &LinearImage,
    source: &SourceColour,
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
) -> Result<ColourRecord, ExportError> {
    let descriptive = match metadata {
        MetadataPolicy::Strip(_) => Metadata::default(),
        MetadataPolicy::CarryFrom(source_path) => {
            let bytes = read_source(source_path)?;
            read_descriptive(source_path, &bytes, metadata)?
        }
    };
    let output = output_profile();
    let transform =
        Transform::from_working(output).map_err(|source| ExportError::ColourConvert { source })?;
    let rgb: Vec<[f32; 3]> = image.pixels().iter().map(|p| [p[0], p[1], p[2]]).collect();
    let converted = transform
        .convert_rgb(&rgb)
        .map_err(|source| ExportError::ColourConvert { source })?;
    let out = quantise(&converted, image.pixels().iter().map(|p| p[3]));
    write_encoded(
        image.width(),
        image.height(),
        &out,
        format,
        path,
        &descriptive,
    )?;
    let (input_profile, source_space) = match source {
        SourceColour::Embedded(info) => (Some(info.clone()), SourceSpace::Measured),
        SourceColour::AssumedSrgb => (None, SourceSpace::AssumedSrgb),
    };
    Ok(ColourRecord {
        input_profile,
        source_space,
        export_space: output.info().clone(),
        converted: true,
    })
}

/// Clip encoded output samples to `0.0..=1.0` and round to RGBA8. This is the
/// export's gamut boundary: out-of-gamut colour is clipped per channel here
/// and nowhere earlier.
fn quantise(rgb: &[[f32; 3]], alpha: impl Iterator<Item = f32>) -> Vec<u8> {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgb.iter()
        .zip(alpha)
        .flat_map(|(c, a)| [byte(c[0]), byte(c[1]), byte(c[2]), byte(a)])
        .collect()
}

fn write_encoded(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
    metadata: &Metadata,
) -> Result<(), ExportError> {
    let encoded = encode_rgba(width, height, rgba, format, metadata)?;

    let mut file = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(ExportError::DestinationExists {
                path: path.to_owned(),
            });
        }
        Err(source) => {
            return Err(ExportError::Io {
                path: path.to_owned(),
                source,
            });
        }
    };

    file.write_all(&encoded).map_err(|source| ExportError::Io {
        path: path.to_owned(),
        source,
    })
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
    let mut decoder = reader
        .into_decoder()
        .map_err(|source| ExportError::MetadataRead {
            path: path.to_owned(),
            source,
        })?;
    let mut exif = decoder
        .exif_metadata()
        .map_err(|source| ExportError::MetadataRead {
            path: path.to_owned(),
            source,
        })?;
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
    let segments = read_jpeg_segments(jpeg)?;
    let mut chunks: Vec<Option<Vec<u8>>> = Vec::new();

    for (marker, payload) in segments {
        if marker != 0xe2 || !payload.starts_with(JPEG_ICC_HEADER) {
            continue;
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
    }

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

fn read_jpeg_iptc(jpeg: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return Ok(Vec::new());
    }
    Ok(read_jpeg_segments(jpeg)?
        .into_iter()
        .filter(|(marker, payload)| *marker == 0xed && payload.starts_with(JPEG_IPTC_HEADER))
        .map(|(_, payload)| payload.to_vec())
        .collect())
}

fn read_jpeg_segments(jpeg: &[u8]) -> Result<Vec<(u8, &[u8])>, &'static str> {
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return Ok(Vec::new());
    }
    let mut segments = Vec::new();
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
        segments.push((marker, &jpeg[payload_start..payload_end]));
        offset = payload_end;
    }
    Ok(segments)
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
        1 => {
            let mut packet = Vec::new();
            ZlibDecoder::new(text)
                .read_to_end(&mut packet)
                .map_err(|_| "invalid compressed PNG XMP packet")?;
            packet
        }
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
            let mut encoder = JpegEncoder::new_with_quality(&mut encoded, 90);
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
    let chunk_count = profile.len().div_ceil(MAX_JPEG_ICC_CHUNK).max(1);
    let chunk_count_u8 = u8::try_from(chunk_count).map_err(|_| ExportError::IccEncode {
        format: ExportFormat::Jpeg,
        reason: "profile exceeds the JPEG ICC limit of 255 APP2 segments",
    })?;
    let mut segments = Vec::new();
    for (index, chunk) in profile.chunks(MAX_JPEG_ICC_CHUNK).enumerate() {
        append_jpeg_icc_segment(&mut segments, index, chunk_count_u8, chunk)?;
    }
    if profile.is_empty() {
        append_jpeg_icc_segment(&mut segments, 0, 1, &[])?;
    }
    jpeg.splice(2..2, segments);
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
    let mut segments = Vec::new();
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
    jpeg.splice(2..2, segments);
    Ok(())
}

fn insert_png_icc(png: &mut Vec<u8>, profile: &IccProfile) -> Result<(), ExportError> {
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

fn insert_jpeg_xmp(jpeg: &mut Vec<u8>, xmp: &[u8]) -> Result<(), ExportError> {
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

    let mut segment = Vec::with_capacity(payload_len + 4);
    segment.extend_from_slice(&[0xff, 0xe1]);
    segment.extend_from_slice(&segment_len.to_be_bytes());
    segment.extend_from_slice(JPEG_XMP_HEADER);
    segment.extend_from_slice(xmp);
    jpeg.splice(2..2, segment);
    Ok(())
}

fn insert_png_xmp(png: &mut Vec<u8>, xmp: &[u8]) -> Result<(), ExportError> {
    std::str::from_utf8(xmp).map_err(|_| ExportError::XmpEncode {
        format: ExportFormat::Png,
        reason: "packet is not valid UTF-8 for a PNG iTXt chunk",
    })?;

    let mut data = Vec::with_capacity(PNG_XMP_KEYWORD.len() + 5 + xmp.len());
    data.extend_from_slice(PNG_XMP_KEYWORD);
    data.extend_from_slice(&[0, 0, 0, 0, 0]);
    data.extend_from_slice(xmp);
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

#[cfg(test)]
mod tests {
    use super::*;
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
        )
        .unwrap();
        assert_eq!(
            record,
            ColourRecord {
                input_profile: Some(p3_info),
                source_space: SourceSpace::Measured,
                export_space: output_profile().info().clone(),
                converted: true,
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
}
