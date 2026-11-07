//! Spool submission and lookup seam (plan section 3.7).

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::time::Duration;

use crate::SpoolJobReceipt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpoolRequest {
    pub queue: String,
    pub nonce: String,
    pub title: String,
    pub copies: NonZeroU32,
    pub file: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpoolAttempt {
    Acknowledged(SpoolJobReceipt),
    Refused {
        reason: String,
    },
    /// Response lost, or the worker is still running.
    Unknown {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpoolLookup {
    Found { job_id: String, state: String },
    NotFound,
    LookupFailed(String),
}

pub trait SpoolRunner: Send + Sync {
    fn submit(&self, job: &SpoolRequest, deadline: Duration) -> SpoolAttempt;
    fn lookup(&self, queue: &str, nonce: &str, deadline: Duration) -> SpoolLookup;
}

#[cfg(unix)]
pub mod unix;

pub mod windows;
