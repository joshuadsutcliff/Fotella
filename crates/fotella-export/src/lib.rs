//! Encode edited RGBA8 pixels as a new JPEG or PNG file, with an explicit
//! per-photo metadata policy.

use std::error::Error;
use std::fmt;
use std::fs::OpenOptions;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageDecoder, ImageEncoder, ImageReader};

const JPEG_XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const JPEG_EXTENDED_XMP_HEADER: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const JPEG_ICC_HEADER: &[u8] = b"ICC_PROFILE\0";
const JPEG_IPTC_HEADER: &[u8] = b"Photoshop 3.0\0";
const PNG_XMP_KEYWORD: &[u8] = b"XML:com.adobe.xmp";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const DEFAULT_ICC_PROFILE_NAME: &[u8] = b"ICC Profile";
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MetadataPolicy<'a> {
    /// Keep the source ICC profile while omitting descriptive metadata.
    Strip(&'a Path),
    /// Copy the source ICC profile and descriptive metadata.
    CarryFrom(&'a Path),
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

#[derive(Default)]
struct Metadata {
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    icc: Option<IccProfile>,
    iptc: Vec<Vec<u8>>,
}

struct IccProfile {
    name: Vec<u8>,
    data: Vec<u8>,
}

/// Write an RGBA8 image to a new file.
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
) -> Result<(), ExportError> {
    validate_buffer(width, height, rgba)?;
    write_encoded(width, height, rgba, format, path, &Metadata::default())
}

/// Write an RGBA8 image to a new file under a per-photo metadata policy.
///
/// Both policies preserve the source ICC color profile. `CarryFrom` also reads
/// EXIF, standard XMP, and JPEG Photoshop APP13 IPTC. `Strip` omits those
/// descriptive payloads. A present payload is either written or reported as an
/// error; it is never silently dropped.
///
/// The destination uses the operating system's exclusive-create operation in
/// both modes. If anything already occupies `path`, this function returns
/// [`ExportError::DestinationExists`] without changing its contents.
pub fn export_rgba_with_metadata(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: ExportFormat,
    path: &Path,
    metadata: MetadataPolicy<'_>,
) -> Result<(), ExportError> {
    validate_buffer(width, height, rgba)?;
    let metadata = match metadata {
        MetadataPolicy::Strip(source) => read_metadata(source, false)?,
        MetadataPolicy::CarryFrom(source) => read_metadata(source, true)?,
    };
    write_encoded(width, height, rgba, format, path, &metadata)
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

fn read_metadata(path: &Path, carry_descriptive: bool) -> Result<Metadata, ExportError> {
    let bytes = std::fs::read(path).map_err(|source| ExportError::MetadataRead {
        path: path.to_owned(),
        source: image::ImageError::IoError(source),
    })?;
    let icc = read_icc_profile(&bytes).map_err(|reason| ExportError::IccRead {
        path: path.to_owned(),
        reason,
    })?;
    if !carry_descriptive {
        return Ok(Metadata {
            icc,
            ..Metadata::default()
        });
    }
    let reader = ImageReader::new(Cursor::new(&bytes))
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
    let xmp = read_xmp_packet(&bytes).map_err(|reason| ExportError::XmpRead {
        path: path.to_owned(),
        reason,
    })?;
    let iptc = read_jpeg_iptc(&bytes).map_err(|reason| ExportError::IptcRead {
        path: path.to_owned(),
        reason,
    })?;
    Ok(Metadata {
        exif,
        xmp,
        icc,
        iptc,
    })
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
        name: DEFAULT_ICC_PROFILE_NAME.to_vec(),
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
    if let Some(icc) = &metadata.icc {
        match format {
            ExportFormat::Jpeg => insert_jpeg_icc(&mut encoded, &icc.data)?,
            ExportFormat::Png => insert_png_icc(&mut encoded, icc)?,
        }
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

    fn icc_profile() -> Vec<u8> {
        (0..1024).map(|index| (index % 251) as u8).collect()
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
        append_jpeg_icc_segment(&mut segments, 0, 1, &icc_profile()).unwrap();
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
                data: icc_profile(),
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
    fn strip_keeps_icc_and_omits_exif_xmp_and_iptc() {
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

        assert_eq!(read_icc(&stripped), Some(icc_profile()));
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
    fn jpeg_icc_is_byte_identical_under_strip() {
        let dir = TempDir::new();
        let source = jpeg_source_with_all_metadata(&dir);
        let output = dir.join("icc-strip.jpg");
        let (width, height, rgba) = fixture();

        export_rgba_with_metadata(
            width,
            height,
            &rgba,
            ExportFormat::Jpeg,
            &output,
            MetadataPolicy::Strip(&source),
        )
        .unwrap();

        assert_eq!(read_icc(&output), read_icc(&source));
        assert_eq!(read_icc(&output), Some(icc_profile()));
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
        assert_eq!(read_icc(&carried), Some(icc_profile()));
        assert!(read_iptc(&stripped).is_empty());
        assert_eq!(read_icc(&stripped), Some(icc_profile()));
    }

    #[test]
    fn png_iccp_is_byte_identical_under_both_policies() {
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
            assert_eq!(read_icc(&output), Some(icc_profile()));
        }
    }

    #[test]
    fn jpeg_icc_profiles_are_split_and_reassembled_without_loss() {
        let dir = TempDir::new();
        let source = source_with_metadata(&dir);
        let large_profile: Vec<u8> = (0..(MAX_JPEG_ICC_CHUNK * 2 + 17))
            .map(|index| (index % 251) as u8)
            .collect();
        let mut source_bytes = std::fs::read(&source).unwrap();
        insert_jpeg_icc(&mut source_bytes, &large_profile).unwrap();
        std::fs::write(&source, source_bytes).unwrap();
        let output = dir.join("large-icc.jpg");
        let (width, height, rgba) = fixture();

        export_rgba_with_metadata(
            width,
            height,
            &rgba,
            ExportFormat::Jpeg,
            &output,
            MetadataPolicy::Strip(&source),
        )
        .unwrap();

        assert_eq!(read_icc(&output).as_deref(), Some(large_profile.as_slice()));
        let output_bytes = std::fs::read(&output).unwrap();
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
}
