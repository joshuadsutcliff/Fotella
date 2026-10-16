use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    AssetRevision, CapabilityInput, CapabilityKind, CapabilityResult, ContentDigest, ModelIdentity,
    Provenance,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AiJob {
    pub job_id: String,
    pub asset: Option<AssetRevision>,
    pub model: ModelIdentity,
    pub weight_digest: ContentDigest,
    pub input: CapabilityInput,
    pub estimated_cost_microusd: u64,
    pub created_at_unix_ms: u64,
}

impl AiJob {
    pub fn capability(&self) -> CapabilityKind {
        self.input.kind()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running {
        started_at_unix_ms: u64,
    },
    Succeeded {
        finished_at_unix_ms: u64,
    },
    Failed {
        finished_at_unix_ms: u64,
        message: String,
    },
    Cancelled {
        finished_at_unix_ms: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobCompletion {
    pub job_id: String,
    pub result: CapabilityResult,
    pub provenance: Provenance,
}

impl JobCompletion {
    pub fn new(
        job: &AiJob,
        result: CapabilityResult,
        provenance: Provenance,
    ) -> Result<Self, JobCompletionError> {
        if result.kind() != job.capability() {
            return Err(JobCompletionError::ResultCapabilityMismatch {
                requested: job.capability(),
                returned: result.kind(),
            });
        }
        if let Some(asset) = &job.asset {
            if &provenance.asset != asset {
                return Err(JobCompletionError::AssetMismatch);
            }
        }
        if provenance.model != job.model || provenance.weight_digest != job.weight_digest {
            return Err(JobCompletionError::ModelMismatch);
        }
        Ok(Self {
            job_id: job.job_id.clone(),
            result,
            provenance,
        })
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum JobCompletionError {
    #[error("provider returned {returned:?} for a {requested:?} job")]
    ResultCapabilityMismatch {
        requested: CapabilityKind,
        returned: CapabilityKind,
    },
    #[error("result provenance references a different asset revision")]
    AssetMismatch,
    #[error("result provenance references a different model or weight digest")]
    ModelMismatch,
}
