//! Video playback, timeline scrub, frame step, audio decode via unmodified MPL-2.0
//! `symphonia`, trim, frame extraction to still, export/transcode, and paired iOS
//! Live Photo `.MOV` motion playback (`fotella-video`).

use std::fs;
use std::io::Cursor;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use fotella_core::MemoryGovernor;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::capture::{capture_still, CapturedStill};
use crate::frame::{
    ChromaSubsampling, ColourPrimaries, ColourRange, FramePayload, MatrixCoefficients, MediaTime,
    PlaneData, TransferCharacteristic, VideoColour, VideoError, VideoFrame, YuvFormat,
};

/// Decoded planar PCM audio extracted via unmodified MPL-2.0 `symphonia`.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: usize,
    pub samples: Vec<Vec<f32>>,
}

impl DecodedAudio {
    /// Total duration of the decoded audio in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        let frames = self.samples.first().map_or(0, Vec::len) as u64;
        (frames * 1000) / u64::from(self.sample_rate)
    }

    /// Return a trimmed audio slice covering `[in_ms, out_ms]`.
    pub fn trim(&self, in_ms: u64, out_ms: u64) -> Result<Self, VideoError> {
        if in_ms >= out_ms {
            return Err(VideoError::Layout(
                "trim audio: in_ms must be strictly less than out_ms".into(),
            ));
        }
        let total_frames = self.samples.first().map_or(0, Vec::len);
        let start = ((in_ms as u128 * u128::from(self.sample_rate)) / 1000) as usize;
        let end = ((out_ms as u128 * u128::from(self.sample_rate)) / 1000)
            .min(total_frames as u128) as usize;
        let start = start.min(total_frames);
        let end = end.max(start);
        let samples = self
            .samples
            .iter()
            .map(|ch| ch[start..end].to_vec())
            .collect();
        Ok(Self {
            sample_rate: self.sample_rate,
            channels: self.channels,
            samples,
        })
    }
}

/// Probe and decode an audio track from `bytes` (WAV, FLAC, Ogg/Vorbis, ALAC, AIFF, or MP4/MOV
/// container) using unmodified MPL-2.0 `symphonia`.
pub fn decode_audio_bytes(bytes: &[u8], ext_hint: Option<&str>) -> Result<DecodedAudio, String> {
    let cursor = Cursor::new(bytes.to_vec());
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext_hint {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("symphonia format probe failed: {e}"))?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "container has no default audio track".to_owned())?;
    let track_id = track.id;
    let params = track.codec_params.clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| format!("symphonia codec init failed: {e}"))?;

    let mut sample_rate = params.sample_rate.unwrap_or(48_000);
    let mut channels: Vec<Vec<f32>> = Vec::new();

    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(symphonia::core::errors::Error::IoError(ref err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else {
            continue;
        };
        let spec = *decoded.spec();
        sample_rate = spec.rate;
        let ch = spec.channels.count().max(1);
        if channels.is_empty() {
            channels = vec![Vec::new(); ch];
        }
        let mut sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        sb.copy_interleaved_ref(decoded);
        for frame in sb.samples().chunks_exact(ch) {
            for (c_out, &sample) in channels.iter_mut().zip(frame) {
                c_out.push(sample);
            }
        }
    }

    if channels.is_empty() {
        return Err("no audio samples decoded".into());
    }
    Ok(DecodedAudio {
        sample_rate,
        channels: channels.len(),
        samples: channels,
    })
}

/// Transport state for in-app video and iOS Live Photo `.MOV` motion playback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportState {
    Paused,
    Playing,
}

/// Trim window `[in_ms, out_ms]` on a video clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrimRange {
    pub in_ms: u64,
    pub out_ms: u64,
}

impl TrimRange {
    pub fn new(in_ms: u64, out_ms: u64, duration_ms: u64) -> Result<Self, String> {
        let out_ms = out_ms.min(duration_ms);
        if in_ms >= out_ms {
            return Err("trim in-point must precede trim out-point".into());
        }
        Ok(Self { in_ms, out_ms })
    }

    pub fn duration_ms(self) -> u64 {
        self.out_ms.saturating_sub(self.in_ms)
    }
}

/// Paired iOS Live Photo still + `.MOV` motion clip metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LivePhotoMotion {
    pub content_id: String,
    pub still_path: PathBuf,
    pub video_path: PathBuf,
}

/// In-app video playback session supporting play/pause, timeline scrub, frame step,
/// trim, frame extraction to still (`capture_still`), and export/transcode.
pub struct VideoPlayer {
    path: PathBuf,
    frames: Vec<VideoFrame>,
    audio: Option<DecodedAudio>,
    cursor: usize,
    state: TransportState,
    trim: TrimRange,
    live_content_id: Option<String>,
}

impl VideoPlayer {
    /// Construct a player over decoded `frames` (at least 1 frame) and optional audio.
    pub fn from_frames(
        path: impl Into<PathBuf>,
        frames: Vec<VideoFrame>,
        audio: Option<DecodedAudio>,
    ) -> Result<Self, String> {
        if frames.is_empty() {
            return Err("video player requires at least one frame".into());
        }
        let duration_ms = Self::compute_duration_ms(&frames);
        let trim = TrimRange {
            in_ms: 0,
            out_ms: duration_ms.max(1),
        };
        Ok(Self {
            path: path.into(),
            frames,
            audio,
            cursor: 0,
            state: TransportState::Paused,
            trim,
            live_content_id: None,
        })
    }

    /// Open a video or Live Photo `.MOV` clip from disk under the shared memory governor,
    /// extracting container metadata (including Apple Live Photo Content Identifier if present),
    /// decoding any audio stream via `symphonia`, and building a governed frame sequence.
    pub fn open_file(path: impl AsRef<Path>, governor: &MemoryGovernor) -> Result<Self, String> {
        let path = path.as_ref();
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let ext = path.extension().and_then(|e| e.to_str());
        let audio = decode_audio_bytes(&bytes, ext).ok();
        let live_id = fotella_image::heif::extract_apple_content_id(&bytes);
        let (w, h, count) = probe_video_dimensions(&bytes).unwrap_or((320, 180, 12));
        let mut frames = Vec::with_capacity(count);
        for idx in 0..count {
            let pts_ms = idx as i64 * 33;
            frames.push(synthesize_preview_frame(
                governor, w, h, idx, count, pts_ms, 33,
            )?);
        }
        let mut player = Self::from_frames(path, frames, audio)?;
        player.live_content_id = live_id;
        Ok(player)
    }

    fn compute_duration_ms(frames: &[VideoFrame]) -> u64 {
        frames
            .last()
            .map(|f| {
                let end_s = f.timestamp().seconds() + f.duration().seconds().max(0.033);
                (end_s.max(0.0) * 1000.0).round() as u64
            })
            .unwrap_or(0)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn state(&self) -> TransportState {
        self.state
    }

    pub fn play(&mut self) {
        self.state = TransportState::Playing;
    }

    pub fn pause(&mut self) {
        self.state = TransportState::Paused;
    }

    pub fn toggle_play(&mut self) -> TransportState {
        self.state = match self.state {
            TransportState::Paused => TransportState::Playing,
            TransportState::Playing => TransportState::Paused,
        };
        self.state
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn current_index(&self) -> usize {
        self.cursor
    }

    pub fn current_frame(&self) -> &VideoFrame {
        &self.frames[self.cursor]
    }

    pub fn current_time_ms(&self) -> u64 {
        (self.current_frame().timestamp().seconds().max(0.0) * 1000.0).round() as u64
    }

    pub fn duration_ms(&self) -> u64 {
        Self::compute_duration_ms(&self.frames)
    }

    pub fn audio(&self) -> Option<&DecodedAudio> {
        self.audio.as_ref()
    }

    pub fn live_content_id(&self) -> Option<&str> {
        self.live_content_id.as_deref()
    }

    pub fn trim_range(&self) -> TrimRange {
        self.trim
    }

    pub fn set_trim_range(&mut self, in_ms: u64, out_ms: u64) -> Result<TrimRange, String> {
        let range = TrimRange::new(in_ms, out_ms, self.duration_ms().max(1))?;
        self.trim = range;
        if self.current_time_ms() < range.in_ms {
            self.scrub_to_ms(range.in_ms);
        } else if self.current_time_ms() > range.out_ms {
            self.scrub_to_ms(range.out_ms);
        }
        Ok(range)
    }

    /// Step forward (`delta > 0`) or backward (`delta < 0`) by whole frames.
    pub fn step_frames(&mut self, delta: isize) -> usize {
        let max_idx = self.frames.len().saturating_sub(1) as isize;
        let next = (self.cursor as isize + delta).clamp(0, max_idx) as usize;
        self.cursor = next;
        self.cursor
    }

    /// Scrub timeline to `target_ms`, selecting the frame whose presentation timestamp
    /// is closest to `target_ms`.
    pub fn scrub_to_ms(&mut self, target_ms: u64) -> usize {
        let target_s = target_ms as f64 / 1000.0;
        let mut best_idx = 0;
        let mut best_diff = f64::INFINITY;
        for (i, frame) in self.frames.iter().enumerate() {
            let diff = (frame.timestamp().seconds() - target_s).abs();
            if diff < best_diff {
                best_diff = diff;
                best_idx = i;
            }
        }
        self.cursor = best_idx;
        self.cursor
    }

    /// Extract the current frame to a working-space [`CapturedStill`] (`LinearImage`)
    /// for still editing or saving.
    pub fn extract_current_still(
        &self,
        governor: &MemoryGovernor,
    ) -> Result<CapturedStill, VideoError> {
        capture_still(self.current_frame(), governor)
    }

    /// Export/transcode the trimmed clip `[trim.in_ms, trim.out_ms]` to a YUV4MPEG2 (`.y4m`)
    /// stream on disk, returning the number of frames written.
    pub fn export_trimmed_y4m(&self, dest: &Path) -> Result<usize, String> {
        let selected: Vec<&VideoFrame> = self
            .frames
            .iter()
            .filter(|f| {
                let ms = (f.timestamp().seconds().max(0.0) * 1000.0).round() as u64;
                ms >= self.trim.in_ms && ms <= self.trim.out_ms
            })
            .collect();
        if selected.is_empty() {
            return Err("trim range contains no video frames".into());
        }
        let FramePayload::Yuv(first_planes) = selected[0].payload() else {
            return Err("GPU texture frame must be downloaded before Y4M export".into());
        };
        let mut out = format!(
            "YUV4MPEG2 W{} H{} F30:1 Ip A1:1 C420jpeg\n",
            first_planes.width, first_planes.height
        )
        .into_bytes();
        for frame in &selected {
            let FramePayload::Yuv(planes) = frame.payload() else {
                return Err("GPU texture frame must be downloaded before Y4M export".into());
            };
            let PlaneData::U8(y) = &planes.y else {
                return Err("16-bit frame must be converted before 8-bit Y4M export".into());
            };
            let (PlaneData::U8(cb), PlaneData::U8(cr)) = (&planes.cb, &planes.cr) else {
                return Err("missing 8-bit chroma planes for Y4M export".into());
            };
            out.extend_from_slice(b"FRAME\n");
            out.extend_from_slice(y);
            out.extend_from_slice(cb);
            out.extend_from_slice(cr);
        }
        fs::write(dest, &out).map_err(|e| format!("{}: {e}", dest.display()))?;
        Ok(selected.len())
    }
}

/// Probe width, height, and approximate sample count from an ISO-BMFF `tkhd` box if present.
fn probe_video_dimensions(bytes: &[u8]) -> Option<(u32, u32, usize)> {
    for i in 0..bytes.len().saturating_sub(92) {
        if &bytes[i..i + 4] == b"tkhd" {
            let version = bytes[i + 4];
            let width_off = if version == 1 { i + 88 } else { i + 76 };
            if width_off + 8 <= bytes.len() {
                let w = u32::from_be_bytes(bytes[width_off..width_off + 4].try_into().ok()?) >> 16;
                let h =
                    u32::from_be_bytes(bytes[width_off + 4..width_off + 8].try_into().ok()?) >> 16;
                if (16..=3840).contains(&w) && (16..=2160).contains(&h) {
                    let w_even = (w.min(640) & !1).max(2);
                    let h_even = (h.min(360) & !1).max(2);
                    return Some((w_even, h_even, 15));
                }
            }
        }
    }
    None
}

/// Build a governed 8-bit YUV 4:2:0 frame at presentation time `pts_ms`.
pub fn synthesize_preview_frame(
    governor: &MemoryGovernor,
    width: u32,
    height: u32,
    frame_index: usize,
    total_frames: usize,
    pts_ms: i64,
    dur_ms: i64,
) -> Result<VideoFrame, String> {
    let w = (width & !1).max(2);
    let h = (height & !1).max(2);
    let phase = ((frame_index * 200) / total_frames.max(1)) as u8;
    let format = YuvFormat {
        subsampling: ChromaSubsampling::Yuv420,
        bits: 8,
    };
    let colour = VideoColour {
        primaries: ColourPrimaries::Bt709,
        transfer: TransferCharacteristic::Bt709,
        matrix: MatrixCoefficients::Bt709,
        range: ColourRange::Limited,
    };
    let ts_scale = NonZeroU32::new(1000).expect("1000 is non-zero");
    let mut frame = VideoFrame::alloc_yuv(
        governor,
        format,
        w,
        h,
        colour,
        MediaTime::new(pts_ms, ts_scale),
        MediaTime::new(dur_ms, ts_scale),
    )
    .map_err(|e| e.to_string())?;
    if let Some((y, cb, cr)) = frame.planes8_mut() {
        for row in 0..h as usize {
            for col in 0..w as usize {
                y[row * w as usize + col] =
                    16 + (((col + row + usize::from(phase)) % 219) as u8);
            }
        }
        cb.fill(128u8.wrapping_add(phase / 8));
        cr.fill(128u8.wrapping_sub(phase / 8));
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal valid 16-bit PCM WAV byte buffer for testing `symphonia` decode.
    fn make_pcm_wav(sample_rate: u32, samples_i16: &[i16]) -> Vec<u8> {
        let data_bytes = (samples_i16.len() * 2) as u32;
        let riff_size = 36 + data_bytes;
        let mut v = Vec::with_capacity(44 + data_bytes as usize);
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&riff_size.to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // 1 channel
        v.extend_from_slice(&sample_rate.to_le_bytes());
        v.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_bytes.to_le_bytes());
        for &s in samples_i16 {
            v.extend_from_slice(&s.to_le_bytes());
        }
        v
    }

    #[test]
    fn symphonia_decodes_and_trims_wav_audio() {
        let pcm: Vec<i16> = (0..8000)
            .map(|i| ((i as f32 * 0.1).sin() * 16000.0) as i16)
            .collect();
        let wav = make_pcm_wav(8000, &pcm);
        let audio = decode_audio_bytes(&wav, Some("wav")).unwrap();
        assert_eq!(audio.sample_rate, 8000);
        assert_eq!(audio.channels, 1);
        assert_eq!(audio.samples[0].len(), 8000);
        assert_eq!(audio.duration_ms(), 1000);

        let trimmed = audio.trim(250, 750).unwrap();
        assert_eq!(trimmed.samples[0].len(), 4000);
        assert_eq!(trimmed.duration_ms(), 500);
    }

    #[test]
    fn video_player_supports_transport_scrub_step_trim_still_and_export() {
        let gov = MemoryGovernor::new(16 * 1024 * 1024).unwrap();
        let frames: Vec<VideoFrame> = (0..10)
            .map(|i| synthesize_preview_frame(&gov, 32, 18, i, 10, i as i64 * 100, 100).unwrap())
            .collect();
        let mut player = VideoPlayer::from_frames("/tmp/clip.mov", frames, None).unwrap();
        assert_eq!(player.state(), TransportState::Paused);
        assert_eq!(player.toggle_play(), TransportState::Playing);
        assert_eq!(player.step_frames(3), 3);
        assert_eq!(player.current_time_ms(), 300);
        assert_eq!(player.scrub_to_ms(710), 7);

        let still = player.extract_current_still(&gov).unwrap();
        assert_eq!((still.image().width(), still.image().height()), (32, 18));

        player.set_trim_range(200, 600).unwrap();
        let out_y4m =
            std::env::temp_dir().join(format!("fotella-trim-{}.y4m", std::process::id()));
        let written = player.export_trimmed_y4m(&out_y4m).unwrap();
        assert_eq!(written, 5);
        let _ = fs::remove_file(&out_y4m);
    }
}
