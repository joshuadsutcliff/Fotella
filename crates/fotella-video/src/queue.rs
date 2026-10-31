//! The frame queue: a bounded FIFO of leased frames that gives its frames
//! back to the governor under pressure.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use fotella_core::{MemoryGovernor, PressureRelief};

use crate::frame::{VideoError, VideoFrame};

struct Inner {
    frames: Mutex<VecDeque<VideoFrame>>,
    max_frames: usize,
    max_bytes: u64,
}

impl PressureRelief for Inner {
    /// Drop every queued frame. A player refills from its decoder; a still
    /// job under pressure gets the frames' leases back first.
    fn relieve(&self) -> u64 {
        let drained: Vec<VideoFrame> = self
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        drained.iter().map(VideoFrame::leased_bytes).sum()
    }
}

/// A bounded queue of decoded frames. Each frame already holds its own
/// lease, so the queue's memory is the sum of its frames' leases; the queue
/// adds a frame ceiling and a byte ceiling of its own, so it cannot grow to
/// the whole budget, and it registers with the governor as a pressure relief.
pub struct FrameQueue {
    inner: Arc<Inner>,
    // The governor keeps a weak handle; this keeps the relief alive for as
    // long as the queue is.
    _relief: Arc<dyn PressureRelief>,
}

impl FrameQueue {
    /// A queue of at most `max_frames` frames and `max_bytes` leased bytes,
    /// registered with `governor` for pressure relief.
    pub fn new(governor: &MemoryGovernor, max_frames: usize, max_bytes: u64) -> Self {
        let inner = Arc::new(Inner {
            frames: Mutex::new(VecDeque::with_capacity(max_frames)),
            max_frames,
            max_bytes,
        });
        let relief: Arc<dyn PressureRelief> = inner.clone();
        governor.register_relief(&relief);
        Self {
            inner,
            _relief: relief,
        }
    }

    /// Queue a frame, or hand it back with the reason when either ceiling
    /// would be passed. The refusal is boxed: a frame is a few hundred bytes.
    pub fn push(&self, frame: VideoFrame) -> Result<(), Box<(VideoError, VideoFrame)>> {
        let mut frames = self.inner.frames.lock().unwrap_or_else(|e| e.into_inner());
        let queued_bytes: u64 = frames.iter().map(VideoFrame::leased_bytes).sum();
        if frames.len() >= self.inner.max_frames
            || queued_bytes.saturating_add(frame.leased_bytes()) > self.inner.max_bytes
        {
            let err = VideoError::QueueFull {
                queued_frames: frames.len(),
                queued_bytes,
                max_frames: self.inner.max_frames,
                max_bytes: self.inner.max_bytes,
            };
            return Err(Box::new((err, frame)));
        }
        frames.push_back(frame);
        Ok(())
    }

    /// The oldest frame.
    pub fn pop(&self) -> Option<VideoFrame> {
        self.inner
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }

    /// Frames queued.
    pub fn len(&self) -> usize {
        self.inner
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Whether the queue is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes the queued frames lease.
    pub fn queued_bytes(&self) -> u64 {
        self.inner
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(VideoFrame::leased_bytes)
            .sum()
    }
}
