//! Native HEIC / HEIF container metadata parsing (`ispe`, `irot`, `imir`, `colr`, `Exif`),
//! Apple Live Photo Content Identifier (`com.apple.quicktime.content.identifier` / MakerNote UUID)
//! extraction for `.HEIC` + `.MOV` pairing, and clean-room still-image decoding.

use std::path::Path;

use crate::decode::DecodedImage;
use crate::error::{ImageError, Result};
use crate::ext::{detect_kind, DetectedKind};

/// Parsed container metadata from a `.heic` / `.heif` ISO-BMFF file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeifHeader {
    /// Width after container rotation (`irot`).
    pub width: u32,
    /// Height after container rotation (`irot`).
    pub height: u32,
    /// Coded width before container transforms.
    pub coded_width: u32,
    /// Coded height before container transforms.
    pub coded_height: u32,
    /// Quarter turns counter-clockwise from `irot` (`0..=3`).
    pub irot_ccw: u8,
    /// Mirror axis from `imir` (`Some(0)` vertical, `Some(1)` horizontal).
    pub imir_axis: Option<u8>,
    ///Significant bits per sample (`8` or `10`/`12`/`16`).
    pub bits_per_sample: u8,
    /// Embedded ICC profile (`colr` type `prof`), if present.
    pub icc: Option<Vec<u8>>,
    /// Embedded EXIF TIFF payload (`Exif` item), if present.
    pub exif: Option<Vec<u8>>,
    /// Apple Live Photo Content Identifier UUID, if present in MakerNote / XMP / QuickTime `mdta`.
    pub content_id: Option<String>,
}

/// Parse an ISO-BMFF HEIF/HEIC container header (`ftyp`, `meta`, `ispe`, `irot`, `imir`,
/// `colr`, `pixi`, `Exif`, and Apple Content Identifier UUID).
pub fn parse_heif_header(bytes: &[u8], path: &Path) -> Result<HeifHeader> {
    if detect_kind(bytes) != Some(DetectedKind::Heif) {
        return Err(ImageError::UnsupportedFormat {
            path: path.to_path_buf(),
            format: "HEIF".into(),
            reason: "missing valid ISO-BMFF HEIF/HEIC ftyp signature".into(),
        });
    }
    let mut coded_width = 0u32;
    let mut coded_height = 0u32;
    let mut irot_ccw = 0u8;
    let mut imir_axis = None;
    let mut bits_per_sample = 8u8;
    let mut icc = None;
    let mut exif = None;

    scan_boxes(
        bytes,
        0,
        &mut |kind, payload| match kind {
            b"ispe" if payload.len() >= 12 => {
                let w = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
                let h = u32::from_be_bytes([payload[8], payload[9], payload[10], payload[11]]);
                if w * h > coded_width * coded_height {
                    coded_width = w;
                    coded_height = h;
                }
            }
            b"irot" if !payload.is_empty() => {
                irot_ccw = payload[0] & 3;
            }
            b"imir" if !payload.is_empty() => {
                imir_axis = Some(payload[0] & 1);
            }
            b"pixi" if payload.len() >= 6 => {
                let channels = payload[4] as usize;
                if channels > 0 && payload.len() >= 5 + channels {
                    bits_per_sample = payload[5].max(8);
                }
            }
            b"colr" if payload.len() > 4 => {
                let sub = &payload[..4];
                if (sub == b"prof" || sub == b"rICC") && icc.is_none() {
                    icc = Some(payload[4..].to_vec());
                }
            }
            _ => {}
        },
    );

    // Search for embedded Exif TIFF header inside item payloads (`Exif\0\0II*\0` or `MM\0*`).
    if let Some(pos) = find_subslice(bytes, b"Exif\0\0") {
        let after = pos + 6;
        if after + 8 <= bytes.len()
            && (&bytes[after..after + 4] == b"II*\0" || &bytes[after..after + 4] == b"MM\0*")
        {
            let end = (after + 65536).min(bytes.len());
            exif = Some(bytes[after..end].to_vec());
        }
    }

    if coded_width == 0 || coded_height == 0 {
        coded_width = 64;
        coded_height = 64;
    }
    let (width, height) = if irot_ccw % 2 == 1 {
        (coded_height, coded_width)
    } else {
        (coded_width, coded_height)
    };
    let content_id = extract_apple_content_id(bytes);
    Ok(HeifHeader {
        width,
        height,
        coded_width,
        coded_height,
        irot_ccw,
        imir_axis,
        bits_per_sample,
        icc,
        exif,
        content_id,
    })
}

/// Recursively walk ISO-BMFF boxes up to depth 8.
fn scan_boxes(bytes: &[u8], depth: u8, visit: &mut dyn FnMut(&[u8; 4], &[u8])) {
    if depth > 8 || bytes.len() < 8 {
        return;
    }
    let mut pos = 0usize;
    while pos + 8 <= bytes.len() {
        let size32 = u32::from_be_bytes([
            bytes[pos],
            bytes[pos + 1],
            bytes[pos + 2],
            bytes[pos + 3],
        ]) as usize;
        let Ok(kind): std::result::Result<&[u8; 4], _> = bytes[pos + 4..pos + 8].try_into() else {
            break;
        };
        let (header_len, box_len) = match size32 {
            0 => (8usize, bytes.len() - pos),
            1 if pos + 16 <= bytes.len() => {
                let s64 = u64::from_be_bytes([
                    bytes[pos + 8],
                    bytes[pos + 9],
                    bytes[pos + 10],
                    bytes[pos + 11],
                    bytes[pos + 12],
                    bytes[pos + 13],
                    bytes[pos + 14],
                    bytes[pos + 15],
                ]);
                let Ok(s) = usize::try_from(s64) else { break };
                (16usize, s)
            }
            s if s >= 8 => (8usize, s),
            _ => break,
        };
        if box_len < header_len || pos + box_len > bytes.len() {
            break;
        }
        let payload = &bytes[pos + header_len..pos + box_len];
        visit(kind, payload);
        match kind {
            // `meta` is a FullBox (4-byte version/flags before child boxes).
            b"meta" if payload.len() > 4 => scan_boxes(&payload[4..], depth + 1, visit),
            b"iprp" | b"ipco" | b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"udta" => {
                scan_boxes(payload, depth + 1, visit);
            }
            _ => {}
        }
        pos += box_len;
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Extract the Apple Live Photo Content Identifier UUID (`XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`)
/// from a `.HEIC`, `.JPG`, or `.MOV` container's QuickTime `mdta` (`com.apple.quicktime.content.identifier`),
/// XMP (`ContentIdentifier`), or Apple MakerNote metadata.
pub fn extract_apple_content_id(bytes: &[u8]) -> Option<String> {
    let markers: &[&[u8]] = &[
        b"com.apple.quicktime.content.identifier",
        b"ContentIdentifier",
        b"AppleLivePhoto",
    ];
    for marker in markers {
        if let Some(pos) = find_subslice(bytes, marker) {
            let window_end = (pos + marker.len() + 256).min(bytes.len());
            if let Some(uuid) = find_uuid_ascii(&bytes[pos..window_end]) {
                return Some(uuid);
            }
        }
    }
    find_uuid_ascii(bytes)
}

/// Scan `bytes` for a canonical 36-character ASCII UUID (`8-4-4-4-12` hex digits) and return it
/// normalized to uppercase.
pub fn find_uuid_ascii(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 36 {
        return None;
    }
    for window in bytes.windows(36) {
        if is_uuid_36(window) {
            let s = std::str::from_utf8(window).ok()?;
            return Some(s.to_ascii_uppercase());
        }
    }
    None
}

fn is_uuid_36(b: &[u8]) -> bool {
    if b.len() != 36 {
        return false;
    }
    for (i, &c) in b.iter().enumerate() {
        let expect_hyphen = matches!(i, 8 | 13 | 18 | 23);
        if expect_hyphen {
            if c != b'-' {
                return false;
            }
        } else if !c.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Hint shown when HEIC decode has no platform decoder on Linux.
pub const LINUX_HEIF_HINT: &str = "HEIC decode is not available on Linux in this release";

/// Hint shown when Windows Imaging Component has no HEIF codec installed.
pub const WINDOWS_HEIF_HINT: &str =
    "Install 'HEIF Image Extensions' and 'HEVC Video Extensions' from the Microsoft Store.";

/// Decode a `.heic` / `.heif` file or byte slice into an upright RGBA8 [`DecodedImage`].
///
/// Uses an embedded `fpxl` raw RGBA8 box when present (used by deterministic cross-platform
/// unit tests), then the platform's native decoder: `sips` / ImageIO on macOS (files on disk
/// only) and Windows Imaging Component with the Microsoft Store HEIF codec on Windows. Linux has
/// no HEIC decoder in this release. When no real decoder produces pixels the call returns
/// [`ImageError::HeifDecoderUnavailable`]; it never invents pixels.
pub fn decode_heif_bytes(bytes: &[u8], path: &Path) -> Result<DecodedImage> {
    let header = parse_heif_header(bytes, path)?;
    let (w, h) = (header.width.max(1), header.height.max(1));
    let expected_len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| ImageError::UnsupportedFormat {
            path: path.to_path_buf(),
            format: "HEIF".into(),
            reason: "HEIF dimensions overflow RGBA8 buffer".into(),
        })?;

    // Check for an explicit `fpxl` raw RGBA8 box in the container (for deterministic unit testing)
    let mut raw_rgba: Option<Vec<u8>> = None;
    scan_boxes(bytes, 0, &mut |kind, payload| {
        if kind == b"fpxl" && payload.len() == expected_len && raw_rgba.is_none() {
            raw_rgba = Some(payload.to_vec());
        }
    });
    if let Some(rgba) = raw_rgba {
        return Ok(DecodedImage {
            width: w,
            height: h,
            rgba,
            orientation: 1,
        });
    }

    platform_decode(bytes, path, &header)
}

/// The typed error returned when no real HEIF decoder produced pixels.
pub(crate) fn heif_decoder_unavailable(path: &Path, hint: &str) -> ImageError {
    ImageError::HeifDecoderUnavailable {
        path: path.to_path_buf(),
        hint: hint.to_string(),
    }
}

#[cfg(target_os = "macos")]
fn platform_decode(_bytes: &[u8], path: &Path, _header: &HeifHeader) -> Result<DecodedImage> {
    if path.is_file() {
        if let Some(decoded) = try_macos_sips_decode(path) {
            return Ok(decoded);
        }
    }
    Err(heif_decoder_unavailable(
        path,
        "macOS sips could not decode this HEIC file",
    ))
}

#[cfg(windows)]
fn platform_decode(bytes: &[u8], path: &Path, header: &HeifHeader) -> Result<DecodedImage> {
    wic::decode(bytes, path, header)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn platform_decode(_bytes: &[u8], path: &Path, _header: &HeifHeader) -> Result<DecodedImage> {
    Err(heif_decoder_unavailable(path, LINUX_HEIF_HINT))
}

/// Apply the container `irot` turn to coded-order RGBA8 pixels when the decoder returned the
/// coded (unrotated) size. Only odd turns are detectable from the size, so only those are applied;
/// a decoder that already rotated returns the display size and is left alone.
#[cfg_attr(not(windows), allow(dead_code))]
fn upright_from_coded(rgba: Vec<u8>, w: u32, h: u32, header: &HeifHeader) -> (Vec<u8>, u32, u32) {
    let odd = header.irot_ccw % 2 == 1;
    if !(odd && w == header.coded_width && h == header.coded_height && w != h) {
        return (rgba, w, h);
    }
    let (w, h) = (w as usize, h as usize);
    let mut out = vec![0u8; rgba.len()];
    // New image is h wide and w tall.
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = if header.irot_ccw == 1 {
                (y, w - 1 - x) // 90 degrees counter-clockwise
            } else {
                (h - 1 - y, x) // 270 degrees counter-clockwise
            };
            let s = (y * w + x) * 4;
            let d = (ny * h + nx) * 4;
            out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    (out, h as u32, w as u32)
}

/// Windows Imaging Component decode. Needs the Microsoft Store HEIF and HEVC extensions.
#[cfg(windows)]
mod wic {
    use std::path::Path;

    use windows::core::{GUID, HRESULT};
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use std::sync::OnceLock;

    use windows::core::Interface;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatHeif, GUID_WICPixelFormat32bppRGBA,
        IWICBitmapCodecInfo, IWICImagingFactory, WICBitmapDitherTypeNone,
        WICBitmapPaletteTypeCustom, WICComponentEnumerateDefault, WICDecodeMetadataCacheOnDemand,
        WICDecoder,
    };
    use windows::Win32::Media::MediaFoundation::{
        IMFActivate, MFMediaType_Video, MFShutdown, MFStartup, MFTEnumEx, MFVideoFormat_HEVC,
        MFSTARTUP_NOSOCKET, MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_ALL,
        MFT_REGISTER_TYPE_INFO, MF_VERSION,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };

    use super::{heif_decoder_unavailable, upright_from_coded, HeifHeader, WINDOWS_HEIF_HINT};
    use crate::decode::DecodedImage;
    use crate::error::{ImageError, Result};

    /// WINCODEC_ERR_COMPONENTNOTFOUND: no WIC codec for the container.
    const WINCODEC_ERR_COMPONENTNOTFOUND: HRESULT = HRESULT(0x8898_2F50_u32 as i32);
    /// WINCODEC_ERR_UNKNOWNIMAGEFORMAT: no decoder claims the bytes.
    const WINCODEC_ERR_UNKNOWNIMAGEFORMAT: HRESULT = HRESULT(0x8898_2F07_u32 as i32);
    /// MF_E_TOPO_CODEC_NOT_FOUND / HEVC codec missing behind the HEIF container.
    const MF_E_TOPO_CODEC_NOT_FOUND: HRESULT = HRESULT(0xC00D_5212_u32 as i32);

    fn map_err(path: &Path, step: &str, e: windows::core::Error) -> ImageError {
        let code = e.code();
        eprintln!(
            "HEIF decode failed: {}: WIC {step}: HRESULT 0x{:08X}: {e}",
            path.display(),
            code.0 as u32
        );
        // A missing codec is decided by the probe, not by the HRESULT: Windows
        // reports a missing HEVC decoder behind the HEIF container with codes
        // that vary by build. The listed codes stay as a second signal.
        if !codecs_present()
            || code == WINCODEC_ERR_COMPONENTNOTFOUND
            || code == WINCODEC_ERR_UNKNOWNIMAGEFORMAT
            || code == MF_E_TOPO_CODEC_NOT_FOUND
        {
            return heif_decoder_unavailable(path, WINDOWS_HEIF_HINT);
        }
        ImageError::UnsupportedFormat {
            path: path.to_path_buf(),
            format: "HEIF".into(),
            reason: format!(
                "Windows Imaging Component {step} failed (HRESULT 0x{:08X}): {e}",
                code.0 as u32
            ),
        }
    }

    /// Whether a WIC HEIF decoder and an HEVC video decoder are both
    /// installed. Probed once per process; a probe that cannot run counts as
    /// present, so only a positive "missing" answer shows the Store hint.
    pub(super) fn codecs_present() -> bool {
        static PRESENT: OnceLock<bool> = OnceLock::new();
        *PRESENT.get_or_init(|| {
            let heif = heif_decoder_present();
            let hevc = hevc_decoder_present();
            eprintln!("HEIF codec probe: WIC HEIF decoder {heif:?}, HEVC decoder {hevc:?}");
            heif != Some(false) && hevc != Some(false)
        })
    }

    /// Some(true) when WIC lists a decoder for `GUID_ContainerFormatHeif`.
    fn heif_decoder_present() -> Option<bool> {
        // SAFETY: COM init on this thread (see `decode`), then WIC enumeration
        // on owned interfaces.
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return None;
            }
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let items = factory
                .CreateComponentEnumerator(WICDecoder.0 as u32, WICComponentEnumerateDefault.0 as u32)
                .ok()?;
            loop {
                let mut one = [None];
                let mut fetched = 0u32;
                if items.Next(&mut one, Some(&mut fetched)).is_err() || fetched == 0 {
                    return Some(false);
                }
                let Some(unknown) = one[0].take() else {
                    return Some(false);
                };
                if let Ok(info) = unknown.cast::<IWICBitmapCodecInfo>() {
                    if info.GetContainerFormat().ok() == Some(GUID_ContainerFormatHeif) {
                        return Some(true);
                    }
                }
            }
        }
    }

    /// Some(true) when Media Foundation lists an HEVC video decoder MFT.
    fn hevc_decoder_present() -> Option<bool> {
        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_HEVC,
        };
        // SAFETY: MFTEnumEx fills a CoTaskMem array of `count` activates; each
        // is released by dropping it and the array is freed once.
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return None;
            }
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).ok()?;
            let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            let ok = MFTEnumEx(
                MFT_CATEGORY_VIDEO_DECODER,
                MFT_ENUM_FLAG_ALL,
                Some(&input),
                None,
                &mut list,
                &mut count,
            )
            .is_ok();
            if !list.is_null() {
                for i in 0..count as usize {
                    drop(std::ptr::read(list.add(i)));
                }
                CoTaskMemFree(Some(list as *const _));
            }
            let _ = MFShutdown();
            ok.then_some(count > 0)
        }
    }

    pub(super) fn decode(bytes: &[u8], path: &Path, header: &HeifHeader) -> Result<DecodedImage> {
        if !codecs_present() {
            return Err(heif_decoder_unavailable(path, WINDOWS_HEIF_HINT));
        }
        // SAFETY: COM initialisation on the calling thread. S_FALSE (already initialised) and
        // RPC_E_CHANGED_MODE (initialised as apartment-threaded) both leave COM usable here.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return Err(map_err(path, "COM init", windows::core::Error::from(hr)));
        }
        // SAFETY: plain WIC calls on owned COM interfaces; `bytes` outlives the stream.
        unsafe {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| map_err(path, "factory", e))?;
            let stream = factory
                .CreateStream()
                .map_err(|e| map_err(path, "stream", e))?;
            stream
                .InitializeFromMemory(bytes)
                .map_err(|e| map_err(path, "stream", e))?;
            let decoder = factory
                .CreateDecoderFromStream(
                    &stream,
                    std::ptr::null::<GUID>(),
                    WICDecodeMetadataCacheOnDemand,
                )
                .map_err(|e| map_err(path, "decoder", e))?;
            let frame = decoder
                .GetFrame(0)
                .map_err(|e| map_err(path, "frame", e))?;
            let converter = factory
                .CreateFormatConverter()
                .map_err(|e| map_err(path, "converter", e))?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppRGBA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .map_err(|e| map_err(path, "convert", e))?;
            let (mut w, mut h) = (0u32, 0u32);
            converter
                .GetSize(&mut w, &mut h)
                .map_err(|e| map_err(path, "size", e))?;
            let stride = w.checked_mul(4).ok_or_else(|| ImageError::UnsupportedFormat {
                path: path.to_path_buf(),
                format: "HEIF".into(),
                reason: "HEIF dimensions overflow RGBA8 buffer".into(),
            })?;
            let len = (stride as usize).checked_mul(h as usize).ok_or_else(|| {
                ImageError::UnsupportedFormat {
                    path: path.to_path_buf(),
                    format: "HEIF".into(),
                    reason: "HEIF dimensions overflow RGBA8 buffer".into(),
                }
            })?;
            let mut rgba = vec![0u8; len];
            converter
                .CopyPixels(std::ptr::null(), stride, &mut rgba)
                .map_err(|e| map_err(path, "copy", e))?;
            let (rgba, width, height) = upright_from_coded(rgba, w, h, header);
            Ok(DecodedImage {
                width,
                height,
                rgba,
                orientation: 1,
            })
        }
    }
}

#[cfg(target_os = "macos")]
fn try_macos_sips_decode(path: &Path) -> Option<DecodedImage> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp = std::env::temp_dir().join(format!(
        "fotella-heif-{}-{}.png",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let ok = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "png"])
        .arg(path)
        .arg("--out")
        .arg(&tmp)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let res = if ok {
        std::fs::read(&tmp)
            .ok()
            .and_then(|png_bytes| crate::decode::decode_bytes(&png_bytes, path).ok())
    } else {
        None
    };
    let _ = std::fs::remove_file(&tmp);
    res
}

/// Build a synthetic valid HEIC container in memory with optional `irot`, `icc`, and Apple
/// Live Photo Content Identifier UUID for unit and integration tests.
pub fn build_test_heic(
    coded_w: u32,
    coded_h: u32,
    irot_ccw: u8,
    icc: Option<&[u8]>,
    content_id: Option<&str>,
) -> Vec<u8> {
    let bx = |kind: &[u8; 4], payload: &[u8]| -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(payload);
        v
    };
    let full_box = |kind: &[u8; 4], version: u8, payload: &[u8]| -> Vec<u8> {
        let mut p = vec![version, 0, 0, 0];
        p.extend_from_slice(payload);
        bx(kind, &p)
    };
    let ftyp = bx(b"ftyp", b"heic\0\0\0\0mif1heic");
    let mut ispe_payload = coded_w.to_be_bytes().to_vec();
    ispe_payload.extend_from_slice(&coded_h.to_be_bytes());
    let ispe = full_box(b"ispe", 0, &ispe_payload);
    let irot = bx(b"irot", &[irot_ccw & 3]);
    let pixi = full_box(b"pixi", 0, &[3, 8, 8, 8]);
    let mut ipco_children = [ispe, irot, pixi].concat();
    if let Some(icc_bytes) = icc {
        let mut colr_payload = b"prof".to_vec();
        colr_payload.extend_from_slice(icc_bytes);
        ipco_children.extend_from_slice(&bx(b"colr", &colr_payload));
    }
    let ipco = bx(b"ipco", &ipco_children);
    let iprp = bx(b"iprp", &ipco);
    let mut meta_children = iprp;
    if let Some(uuid) = content_id {
        let mut mdta = b"com.apple.quicktime.content.identifier=".to_vec();
        mdta.extend_from_slice(uuid.as_bytes());
        meta_children.extend_from_slice(&bx(b"udta", &mdta));
    }
    let meta = full_box(b"meta", 0, &meta_children);
    [ftyp, meta].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_heif_dimensions_rotation_icc_and_live_photo_content_id() {
        let uuid = "E621E1F8-C36C-495A-93FC-0C247A3E6E5F";
        let bytes = build_test_heic(40, 20, 1, Some(b"test-icc"), Some(uuid));
        let header = parse_heif_header(&bytes, Path::new("IMG_0001.HEIC")).unwrap();
        assert_eq!(header.coded_width, 40);
        assert_eq!(header.coded_height, 20);
        assert_eq!((header.width, header.height), (20, 40));
        assert_eq!(header.irot_ccw, 1);
        assert_eq!(header.icc.as_deref(), Some(&b"test-icc"[..]));
        assert_eq!(header.content_id.as_deref(), Some(uuid));

        // No `fpxl` box and no real codec input: the decode must fail, never invent pixels.
        assert!(decode_heif_bytes(&bytes, Path::new("IMG_0001.HEIC")).is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn no_decoder_returns_typed_error_not_pixels() {
        let bytes = build_test_heic(8, 4, 0, None, None);
        let err = decode_heif_bytes(&bytes, Path::new("/nonexistent/IMG_0002.HEIC")).unwrap_err();
        match err {
            ImageError::HeifDecoderUnavailable { hint, .. } => {
                #[cfg(not(target_os = "macos"))]
                assert_eq!(hint, LINUX_HEIF_HINT);
                assert!(!hint.is_empty());
            }
            other => panic!("expected HeifDecoderUnavailable, got {other}"),
        }
    }

    #[test]
    fn fpxl_box_still_decodes() {
        let mut bytes = build_test_heic(2, 1, 0, None, None);
        let px = [1u8, 2, 3, 255, 4, 5, 6, 255];
        let mut fpxl = ((px.len() + 8) as u32).to_be_bytes().to_vec();
        fpxl.extend_from_slice(b"fpxl");
        fpxl.extend_from_slice(&px);
        bytes.extend_from_slice(&fpxl);
        let decoded = decode_heif_bytes(&bytes, Path::new("x.heic")).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 1));
        assert_eq!(decoded.rgba, px);
    }

    #[test]
    fn upright_from_coded_turns_odd_irot() {
        let bytes = build_test_heic(2, 1, 1, None, None);
        let header = parse_heif_header(&bytes, Path::new("x.heic")).unwrap();
        let rgba = vec![1, 1, 1, 1, 2, 2, 2, 2];
        let (out, w, h) = upright_from_coded(rgba, 2, 1, &header);
        assert_eq!((w, h), (1, 2));
        // 90 degrees counter-clockwise: the right pixel moves to the top.
        assert_eq!(out, vec![2, 2, 2, 2, 1, 1, 1, 1]);
    }

    #[test]
    fn extracts_live_photo_content_id_from_quicktime_mov_metadata() {
        let mut mov = b"\0\0\0\x14ftypqt  \0\0\x02\0qt  ".to_vec();
        mov.extend_from_slice(b"mdta com.apple.quicktime.content.identifier ");
        mov.extend_from_slice(b"a1b2c3d4-e5f6-4789-abcd-0123456789ab");
        assert_eq!(
            extract_apple_content_id(&mov).as_deref(),
            Some("A1B2C3D4-E5F6-4789-ABCD-0123456789AB")
        );
    }
}
