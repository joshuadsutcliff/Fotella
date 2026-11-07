//! A shared cancellation flag.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A shared cancellation flag (contract section 17.2). Clones share one flag.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that is not set.
    pub fn new() -> Self {
        CancelToken::default()
    }

    /// Set the token. Returns at once; a scan stops at its next boundary.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether the token has been set.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

// Admission lives in the memory module; this module re-exports it so a caller
// that already imports cancellation reaches the permit API at one path. The
// crate root does not name these yet.
pub use crate::memory::{
    AdmissionError, AdmissionMode, AdmissionPermit, AdmissionRequest, ExclusiveJob, JobCoverage,
    SharedJob, UnitGuard, ADMISSION_TIMEOUT, CANCEL_OBSERVE_BOUND, SHARED_UNIT_TARGET, WAIT_SLICE,
};
