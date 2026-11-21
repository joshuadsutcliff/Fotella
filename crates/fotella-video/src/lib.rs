//! `fotella-video`: the video frame contract and the frame-capture seam.
//!
//! From the float RAW pipeline plan, section 4: timed media stays out of
//! [`fotella_image::LinearImage`]. A [`VideoFrame`] carries YUV planes or an
//! external GPU texture plus its primaries, transfer, matrix coefficients,
//! range, timestamp and duration. Frame capture ([`capture_still`]) is the
//! seam into still editing: one chosen frame converts into the working format
//! and leaves this crate as a [`CapturedStill`].
//!
//! Every plane and every external texture is leased from the shared
//! [`fotella_core::MemoryGovernor`] before it exists, as
//! [`fotella_core::MemoryKind::Queue`] for CPU planes and
//! [`fotella_core::MemoryKind::Gpu`] for textures. A [`FrameQueue`] bounds
//! itself by frames and bytes, and registers with the governor as a pressure
//! relief, so a still job under pressure takes queued frames back.
//!
//! Not in this crate yet: a decoder, hardware decode, playback, audio, trim,
//! transcoding and export. Those stay here when they arrive.

mod capture;
mod frame;
pub mod playback;
mod poster;
mod queue;

pub use capture::{capture_still, CapturedStill};
pub use frame::{
    ChromaSubsampling, ColourPrimaries, ColourRange, ExternalTexture, FramePayload,
    MatrixCoefficients, MediaTime, PlaneData, TransferCharacteristic, VideoColour, VideoError,
    VideoFrame, YuvFormat, YuvPlanes,
};
pub use playback::{
    decode_audio_bytes, synthesize_preview_frame, DecodedAudio, LivePhotoMotion, TransportState,
    TrimRange, VideoPlayer,
};
pub use poster::{
    is_poster_extension, poster_frame, rotate_rgba, PosterError, PosterFrame, HEVC_HINT,
    POSTER_EXTENSIONS,
};
pub use queue::FrameQueue;
