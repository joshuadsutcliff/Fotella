//! Poster frames: one still frame from a video file, for the grid thumbnail.
//!
//! Only operating-system decoders are used, so no new codec licence enters
//! the build: AVFoundation (`AVAssetImageGenerator`) on macOS and Media
//! Foundation (`IMFSourceReader`) on Windows. Other platforms return
//! [`PosterError::Unavailable`] and the caller shows a placeholder.
//! Playback stays out of scope.

use std::path::Path;

/// The hint shown when Windows has no HEVC decoder for an iPhone video.
pub const HEVC_HINT: &str = "Install 'HEVC Video Extensions' from the Microsoft Store.";

/// Video extensions that get a poster frame, lower case.
pub const POSTER_EXTENSIONS: &[&str] = &["mov", "mp4", "m4v"];

/// Whether a file with extension `ext` gets a poster frame attempt.
pub fn is_poster_extension(ext: &str) -> bool {
    POSTER_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

/// One decoded poster frame: straight 8-bit RGBA, rows top to bottom.
#[derive(Clone, PartialEq, Eq)]
pub struct PosterFrame {
    /// Width in pixels, after rotation.
    pub width: u32,
    /// Height in pixels, after rotation.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for PosterFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PosterFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

/// Why no poster frame came back.
#[derive(Debug, thiserror::Error)]
pub enum PosterError {
    /// This platform has no operating-system video decoder wired in.
    #[error("video poster frames are not available on this platform")]
    Unavailable,
    /// The operating system has no decoder for this video's codec.
    #[error("no decoder for this video ({detail}). {hint}")]
    DecoderMissing {
        /// The operating-system error.
        detail: String,
        /// What the user can do about it.
        hint: &'static str,
    },
    /// The decoder ran and failed.
    #[error("video poster frame failed: {0}")]
    Failed(String),
}

/// Decode one poster frame from `path`, at most `max_edge` pixels on the
/// long edge where the platform can scale for free (macOS). The orientation
/// the file asks for (iPhone rotation) is applied.
pub fn poster_frame(path: &Path, max_edge: u32) -> Result<PosterFrame, PosterError> {
    platform::poster_frame(path, max_edge)
}

/// Rotate an RGBA image clockwise by `degrees` (0, 90, 180 or 270; other
/// values are treated as 0). Returns the new width, height and pixels.
pub fn rotate_rgba(rgba: &[u8], w: u32, h: u32, degrees: u32) -> (u32, u32, Vec<u8>) {
    let (w_us, h_us) = (w as usize, h as usize);
    let px = |x: usize, y: usize| {
        let i = (y * w_us + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    match degrees % 360 {
        90 => {
            let mut out = Vec::with_capacity(rgba.len());
            for ny in 0..w_us {
                for nx in 0..h_us {
                    out.extend_from_slice(&px(ny, h_us - 1 - nx));
                }
            }
            (h, w, out)
        }
        180 => {
            let mut out = Vec::with_capacity(rgba.len());
            for ny in 0..h_us {
                for nx in 0..w_us {
                    out.extend_from_slice(&px(w_us - 1 - nx, h_us - 1 - ny));
                }
            }
            (w, h, out)
        }
        270 => {
            let mut out = Vec::with_capacity(rgba.len());
            for ny in 0..w_us {
                for nx in 0..h_us {
                    out.extend_from_slice(&px(w_us - 1 - ny, nx));
                }
            }
            (h, w, out)
        }
        _ => (w, h, rgba.to_vec()),
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{PosterError, PosterFrame};
    use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    };
    use objc2_core_media::CMTime;
    use objc2_foundation::NSURL;
    use std::path::Path;

    pub(super) fn poster_frame(path: &Path, max_edge: u32) -> Result<PosterFrame, PosterError> {
        if !path.is_file() {
            return Err(PosterError::Failed(format!(
                "{} is not a file",
                path.display()
            )));
        }
        let url = NSURL::from_file_path(path)
            .ok_or_else(|| PosterError::Failed("path is not a file URL".into()))?;
        // SAFETY: AVFoundation calls on owned, retained objects. The image
        // generator blocks this (worker) thread, which is what we want.
        let image = unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
            let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
            generator.setAppliesPreferredTrackTransform(true);
            if max_edge > 0 {
                let edge = max_edge as f64;
                generator.setMaximumSize(CGSize::new(edge, edge));
            }
            // One second in skips a black first frame; a clip shorter than
            // that falls back to time zero.
            #[allow(deprecated)]
            let first = generator
                .copyCGImageAtTime_actualTime_error(CMTime::new(600, 600), std::ptr::null_mut());
            match first {
                Ok(img) => img,
                Err(_) => {
                    #[allow(deprecated)]
                    let zero = generator.copyCGImageAtTime_actualTime_error(
                        CMTime::new(0, 600),
                        std::ptr::null_mut(),
                    );
                    zero.map_err(|e| PosterError::Failed(e.localizedDescription().to_string()))?
                }
            }
        };
        cgimage_to_rgba(&image)
    }

    fn cgimage_to_rgba(image: &CGImage) -> Result<PosterFrame, PosterError> {
        let w = CGImage::width(Some(image));
        let h = CGImage::height(Some(image));
        if w == 0 || h == 0 {
            return Err(PosterError::Failed(
                "decoder returned an empty frame".into(),
            ));
        }
        let stride = w * 4;
        let mut buf = vec![0u8; stride * h];
        let space = CGColorSpace::new_device_rgb()
            .ok_or_else(|| PosterError::Failed("no RGB colour space".into()))?;
        // SAFETY: `buf` outlives the context, which is dropped at the end of
        // this function; the layout matches `stride * h` bytes.
        let ctx = unsafe {
            CGBitmapContextCreate(
                buf.as_mut_ptr().cast(),
                w,
                h,
                8,
                stride,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
        .ok_or_else(|| PosterError::Failed("could not create a bitmap context".into()))?;
        let rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
        CGContext::draw_image(Some(&ctx), rect, Some(image));
        drop(ctx);
        // Video frames are opaque, so premultiplied equals straight alpha.
        for a in buf.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
        Ok(PosterFrame {
            width: w as u32,
            height: h as u32,
            rgba: buf,
        })
    }
}

#[cfg(windows)]
mod platform {
    use super::{rotate_rgba, PosterError, PosterFrame, HEVC_HINT};
    use std::path::Path;
    use std::sync::OnceLock;
    use windows::core::HSTRING;
    use windows::Win32::Media::MediaFoundation::{
        IMFActivate, IMFAttributes, IMFSample, MFCreateAttributes, MFCreateMediaType,
        MFCreateSourceReaderFromURL, MFMediaType_Video, MFShutdown, MFStartup, MFTEnumEx,
        MFVideoFormat_HEVC, MFVideoFormat_RGB32, MFSTARTUP_NOSOCKET, MFT_CATEGORY_VIDEO_DECODER,
        MFT_ENUM_FLAG_ALL, MFT_REGISTER_TYPE_INFO, MF_E_INVALIDMEDIATYPE,
        MF_E_TOPO_CODEC_NOT_FOUND, MF_E_UNSUPPORTED_FORMAT, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE,
        MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_VIDEO_ROTATION, MF_SOURCE_READERF_ENDOFSTREAM,
        MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    };
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
    };

    /// Maps an operating-system error to the typed error, with the HEVC hint
    /// when the decoder is missing. Any failure while no HEVC decoder is
    /// installed counts as missing: the HRESULT Windows returns for an HEVC
    /// file without the codec varies, so the probe decides, not the code.
    fn map_err(e: windows::core::Error) -> PosterError {
        let code = e.code();
        let detail = format!("HRESULT 0x{:08X}: {e}", code.0 as u32);
        eprintln!("video poster frame failed: {detail}");
        if code == MF_E_TOPO_CODEC_NOT_FOUND
            || code == MF_E_INVALIDMEDIATYPE
            || code == MF_E_UNSUPPORTED_FORMAT
            || !hevc_decoder_present()
        {
            PosterError::DecoderMissing {
                detail,
                hint: HEVC_HINT,
            }
        } else {
            PosterError::Failed(detail)
        }
    }

    /// Whether Media Foundation lists an HEVC video decoder MFT. Probed once
    /// per process; a probe that cannot run counts as present.
    fn hevc_decoder_present() -> bool {
        static PRESENT: OnceLock<bool> = OnceLock::new();
        *PRESENT.get_or_init(|| {
            let found = probe_hevc();
            eprintln!("HEVC decoder probe: {found:?}");
            found != Some(false)
        })
    }

    fn probe_hevc() -> Option<bool> {
        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_HEVC,
        };
        // SAFETY: MFTEnumEx fills a CoTaskMem array of `count` activates; each
        // is released by dropping it and the array is freed once. MFStartup /
        // CoInitializeEx are balanced by the Session guard.
        unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).ok()?;
            let _session = Session { com };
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
            ok.then_some(count > 0)
        }
    }

    struct Session {
        com: bool,
    }

    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: balanced with the successful MFStartup / CoInitializeEx.
            unsafe {
                let _ = MFShutdown();
                if self.com {
                    CoUninitialize();
                }
            }
        }
    }

    pub(super) fn poster_frame(path: &Path, _max_edge: u32) -> Result<PosterFrame, PosterError> {
        if !path.is_file() {
            return Err(PosterError::Failed(format!(
                "{} is not a file",
                path.display()
            )));
        }
        // SAFETY: Media Foundation calls on owned COM interfaces; the buffer
        // is locked only while it is copied.
        unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(map_err)?;
            let _session = Session { com };

            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1).map_err(map_err)?;
            let attrs = attrs.ok_or_else(|| PosterError::Failed("no attributes".into()))?;
            attrs
                .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
                .map_err(map_err)?;
            let reader =
                MFCreateSourceReaderFromURL(&HSTRING::from(path), &attrs).map_err(map_err)?;
            let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
                .map_err(map_err)?;
            reader.SetStreamSelection(stream, true).map_err(map_err)?;

            let rotation = reader
                .GetNativeMediaType(stream, 0)
                .and_then(|t| t.GetUINT32(&MF_MT_VIDEO_ROTATION))
                .unwrap_or(0);

            let want = MFCreateMediaType().map_err(map_err)?;
            want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(map_err)?;
            want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
                .map_err(map_err)?;
            reader
                .SetCurrentMediaType(stream, None, &want)
                .map_err(map_err)?;
            let current = reader.GetCurrentMediaType(stream).map_err(map_err)?;
            let size = current.GetUINT64(&MF_MT_FRAME_SIZE).map_err(map_err)?;
            let w = (size >> 32) as usize;
            let h = (size & 0xffff_ffff) as usize;
            if w == 0 || h == 0 {
                return Err(PosterError::Failed(
                    "decoder reported an empty frame".into(),
                ));
            }
            let stride = current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|s| s as i32)
                .unwrap_or((w * 4) as i32);

            let mut sample: Option<IMFSample> = None;
            for _ in 0..16 {
                let mut flags = 0u32;
                reader
                    .ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))
                    .map_err(map_err)?;
                if sample.is_some() {
                    break;
                }
                if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                    break;
                }
            }
            let sample = sample.ok_or_else(|| PosterError::Failed("no video frame".into()))?;
            let buffer = sample.ConvertToContiguousBuffer().map_err(map_err)?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            buffer
                .Lock(&mut ptr, None, Some(&mut len))
                .map_err(map_err)?;
            let row = w * 4;
            let abs = stride.unsigned_abs() as usize;
            let mut rgba = Vec::with_capacity(row * h);
            let ok = !ptr.is_null() && abs >= row && (len as usize) >= abs * (h - 1) + row;
            if ok {
                let data = std::slice::from_raw_parts(ptr, len as usize);
                for y in 0..h {
                    // A negative stride means the rows are stored bottom-up.
                    let src_row = if stride < 0 { h - 1 - y } else { y };
                    let start = src_row * abs;
                    for px in data[start..start + row].chunks_exact(4) {
                        // RGB32 is B, G, R, X in memory.
                        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                    }
                }
            }
            let _ = buffer.Unlock();
            if !ok {
                return Err(PosterError::Failed(
                    "frame buffer is smaller than its layout".into(),
                ));
            }
            let (rw, rh, rgba) = rotate_rgba(&rgba, w as u32, h as u32, rotation);
            Ok(PosterFrame {
                width: rw,
                height: rh,
                rgba,
            })
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    use super::{PosterError, PosterFrame};
    use std::path::Path;

    pub(super) fn poster_frame(_path: &Path, _max_edge: u32) -> Result<PosterFrame, PosterError> {
        Err(PosterError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poster_extensions_cover_iphone_video() {
        for e in ["mov", "MOV", "mp4", "m4v"] {
            assert!(is_poster_extension(e), "{e}");
        }
        assert!(!is_poster_extension("jpg"));
        assert!(!is_poster_extension("mkv"));
    }

    #[test]
    fn rotation_moves_pixels_clockwise() {
        // 2x1: red, green.
        let img = [255, 0, 0, 255, 0, 255, 0, 255];
        let (w, h, out) = rotate_rgba(&img, 2, 1, 90);
        assert_eq!((w, h), (1, 2));
        assert_eq!(&out[..4], &[255, 0, 0, 255]);
        let (w, h, out) = rotate_rgba(&img, 2, 1, 180);
        assert_eq!((w, h), (2, 1));
        assert_eq!(&out[..4], &[0, 255, 0, 255]);
        let (w, h, out) = rotate_rgba(&img, 2, 1, 270);
        assert_eq!((w, h), (1, 2));
        assert_eq!(&out[..4], &[0, 255, 0, 255]);
        assert_eq!(rotate_rgba(&img, 2, 1, 0).2, img.to_vec());
    }

    #[test]
    fn missing_file_is_an_error() {
        let err = poster_frame(Path::new("/nonexistent/fotella/clip.mov"), 256).unwrap_err();
        #[cfg(not(any(target_os = "macos", windows)))]
        assert!(matches!(err, PosterError::Unavailable));
        #[cfg(any(target_os = "macos", windows))]
        assert!(matches!(err, PosterError::Failed(_)));
    }

    #[test]
    fn hevc_hint_names_the_store_package() {
        let e = PosterError::DecoderMissing {
            detail: "0xC00D5212".into(),
            hint: HEVC_HINT,
        };
        assert!(e.to_string().contains("HEVC Video Extensions"));
    }

    /// Decodes a real clip. Set FOTELLA_TEST_MOV to a small .mov path.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs FOTELLA_TEST_MOV=/path/to/clip.mov"]
    fn decodes_a_real_mov() {
        let p = std::env::var("FOTELLA_TEST_MOV").expect("FOTELLA_TEST_MOV");
        let f = poster_frame(Path::new(&p), 256).expect("poster frame");
        assert!(f.width > 0 && f.height > 0 && f.width.max(f.height) <= 256);
        assert_eq!(f.rgba.len(), (f.width * f.height * 4) as usize);
    }
}
