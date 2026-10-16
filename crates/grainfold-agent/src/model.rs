use grainfold_ai_core::{
    AssetRevision, Confidence, Provenance, RuntimeProvenance, UserDisposition,
};
use rmcp::schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

pub const MAX_PAGE_SIZE: u32 = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AssetRecord {
    pub asset_id: String,
    pub path: String,
    pub extension: String,
    pub size: Option<u64>,
    pub modified_unix_ms: Option<u64>,
    pub revision: u64,
}

impl AssetRecord {
    pub fn revision_ref(&self) -> AssetRevision {
        AssetRevision {
            asset_id: self.asset_id.clone(),
            revision: self.revision,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LibrarySummaryOutput {
    pub api_version: u32,
    pub asset_count: u64,
    pub index_role: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ListAssetsParams {
    /// Opaque cursor returned by the preceding page.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Page size from 1 through 100. Defaults to 50.
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ListAssetsOutput {
    pub api_version: u32,
    pub assets: Vec<AssetRecord>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReadAssetParams {
    /// Exact asset identifier returned by `grainfold.list_assets`.
    pub asset_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReadAssetOutput {
    pub api_version: u32,
    pub asset: AssetRecord,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposedChange {
    SetCaption { caption: String },
    AddKeywords { keywords: Vec<String> },
    SetRating { stars: u8 },
    SuggestEdit { edit: EditSuggestion },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum EditSuggestion {
    Rotate {
        quarter_turns: i8,
    },
    Crop {
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
    },
    Straighten {
        degrees: f32,
    },
    Exposure {
        stops: f32,
    },
    Contrast {
        amount: f32,
    },
    WhiteBalance {
        kelvin: u16,
        tint: f32,
    },
    Saturation {
        amount: f32,
    },
}

impl ProposedChange {
    pub(crate) fn validate(&self) -> Result<(), AgentError> {
        match self {
            Self::SetCaption { caption } if caption.len() > 16_384 => Err(
                AgentError::InvalidProposal("caption exceeds 16384 bytes".into()),
            ),
            Self::AddKeywords { keywords } if keywords.is_empty() => Err(
                AgentError::InvalidProposal("at least one keyword is required".into()),
            ),
            Self::AddKeywords { keywords }
                if keywords.len() > 100
                    || keywords
                        .iter()
                        .any(|keyword| keyword.trim().is_empty() || keyword.len() > 256) =>
            {
                Err(AgentError::InvalidProposal(
                    "keywords must be non-empty, at most 256 bytes each, and at most 100 total"
                        .into(),
                ))
            }
            Self::SetRating { stars } if *stars > 5 => Err(AgentError::InvalidProposal(
                "rating must be between zero and five".into(),
            )),
            Self::SuggestEdit { edit } => edit.validate(),
            _ => Ok(()),
        }
    }
}

impl EditSuggestion {
    fn validate(&self) -> Result<(), AgentError> {
        let valid = match self {
            Self::Rotate { quarter_turns } => (-3..=3).contains(quarter_turns),
            Self::Crop {
                left,
                top,
                right,
                bottom,
            } => {
                [left, top, right, bottom]
                    .into_iter()
                    .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
                    && left < right
                    && top < bottom
            }
            Self::Straighten { degrees } => finite_in(*degrees, -45.0, 45.0),
            Self::Exposure { stops } => finite_in(*stops, -5.0, 5.0),
            Self::Contrast { amount } | Self::Saturation { amount } => {
                finite_in(*amount, -1.0, 1.0)
            }
            Self::WhiteBalance { kelvin, tint } => {
                (2_000..=50_000).contains(kelvin) && finite_in(*tint, -1.0, 1.0)
            }
        };
        if valid {
            Ok(())
        } else {
            Err(AgentError::InvalidProposal(
                "edit suggestion is outside its local safety bounds".into(),
            ))
        }
    }
}

fn finite_in(value: f32, minimum: f32, maximum: f32) -> bool {
    value.is_finite() && (minimum..=maximum).contains(&value)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChangeProposal {
    pub proposal_id: String,
    pub target: AssetRevision,
    pub change: ProposedChange,
    pub rationale: String,
    pub provenance: Option<Provenance>,
    pub disposition: UserDisposition,
    pub created_at_unix_ms: u64,
    pub confirmation: Option<ConfirmationRecord>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProposalView {
    pub proposal_id: String,
    pub asset_id: String,
    pub asset_revision: u64,
    pub change: ProposedChange,
    pub rationale: String,
    pub provenance: Option<ProvenanceView>,
    pub status: ProposalStatus,
    pub created_at_unix_ms: u64,
    pub confirmation: Option<ConfirmationRecord>,
}

impl From<&ChangeProposal> for ProposalView {
    fn from(value: &ChangeProposal) -> Self {
        Self {
            proposal_id: value.proposal_id.clone(),
            asset_id: value.target.asset_id.clone(),
            asset_revision: value.target.revision,
            change: value.change.clone(),
            rationale: value.rationale.clone(),
            provenance: value.provenance.as_ref().map(ProvenanceView::from),
            status: ProposalStatus::from(&value.disposition),
            created_at_unix_ms: value.created_at_unix_ms,
            confirmation: value.confirmation.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    PendingReview,
    Confirmed,
    Rejected,
}

impl From<&UserDisposition> for ProposalStatus {
    fn from(value: &UserDisposition) -> Self {
        match value {
            UserDisposition::PendingReview => Self::PendingReview,
            UserDisposition::Accepted | UserDisposition::Modified => Self::Confirmed,
            UserDisposition::Rejected => Self::Rejected,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConfirmationRecord {
    pub confirmed_by: String,
    pub confirmed_at_unix_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProvenanceView {
    pub model_provider: String,
    pub model_family: String,
    pub model_version: String,
    pub weight_digest_sha256: String,
    pub preprocessing_version: String,
    pub prompt_version: Option<String>,
    pub confidence: Option<f32>,
    pub runtime: String,
    pub runtime_version: String,
    pub backend: String,
    pub processor: Option<String>,
    pub duration_ms: u64,
    pub generated_at_unix_ms: u64,
}

impl From<&Provenance> for ProvenanceView {
    fn from(value: &Provenance) -> Self {
        Self {
            model_provider: value.model.provider.clone(),
            model_family: value.model.family.clone(),
            model_version: value.model.version.clone(),
            weight_digest_sha256: value.weight_digest.value.clone(),
            preprocessing_version: value.preprocessing_version.clone(),
            prompt_version: value.prompt_version.clone(),
            confidence: value.confidence.map(Confidence::get),
            runtime: value.runtime.runtime.clone(),
            runtime_version: value.runtime.runtime_version.clone(),
            backend: value.runtime.backend.clone(),
            processor: value.runtime.processor.clone(),
            duration_ms: value.runtime.duration_ms,
            generated_at_unix_ms: value.generated_at_unix_ms,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProvenanceParams {
    pub model_provider: String,
    pub model_family: String,
    pub model_version: String,
    pub weight_digest_sha256: String,
    pub preprocessing_version: String,
    #[serde(default)]
    pub prompt_version: Option<String>,
    #[serde(default)]
    pub confidence: Option<f32>,
    pub runtime: String,
    pub runtime_version: String,
    pub backend: String,
    #[serde(default)]
    pub processor: Option<String>,
    pub duration_ms: u64,
    pub generated_at_unix_ms: u64,
}

impl ProvenanceParams {
    pub(crate) fn into_core(self, target: AssetRevision) -> Result<Provenance, AgentError> {
        if self.weight_digest_sha256.len() != 64
            || !self
                .weight_digest_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(AgentError::InvalidProposal(
                "weight digest must be 64 hexadecimal SHA-256 characters".into(),
            ));
        }
        if [
            &self.model_provider,
            &self.model_family,
            &self.model_version,
            &self.preprocessing_version,
            &self.runtime,
            &self.runtime_version,
            &self.backend,
        ]
        .into_iter()
        .any(|value| value.trim().is_empty())
        {
            return Err(AgentError::InvalidProposal(
                "provenance identity and runtime fields are required".into(),
            ));
        }
        let confidence = self
            .confidence
            .map(Confidence::new)
            .transpose()
            .map_err(|error| AgentError::InvalidProposal(error.to_string()))?;
        Ok(Provenance {
            asset: target,
            model: grainfold_ai_core::ModelIdentity {
                provider: self.model_provider,
                family: self.model_family,
                version: self.model_version,
            },
            weight_digest: grainfold_ai_core::ContentDigest::sha256(self.weight_digest_sha256),
            preprocessing_version: self.preprocessing_version,
            prompt_version: self.prompt_version,
            confidence,
            runtime: RuntimeProvenance {
                runtime: self.runtime,
                runtime_version: self.runtime_version,
                backend: self.backend,
                processor: self.processor,
                duration_ms: self.duration_ms,
            },
            generated_at_unix_ms: self.generated_at_unix_ms,
            user_disposition: UserDisposition::PendingReview,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProposeChangeParams {
    /// Exact asset identifier returned by `grainfold.list_assets`.
    pub asset_id: String,
    /// Revision returned with the asset. Stale revisions are rejected.
    pub asset_revision: u64,
    pub change: ProposedChange,
    pub rationale: String,
    #[serde(default)]
    pub provenance: Option<ProvenanceParams>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProposeChangeOutput {
    pub api_version: u32,
    pub proposal: ProposalView,
    pub requires_explicit_confirmation: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ListProposalsParams {
    /// When true, include confirmed and rejected proposals.
    #[serde(default)]
    pub include_resolved: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ListProposalsOutput {
    pub api_version: u32,
    pub proposals: Vec<ProposalView>,
}

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("catalog read failed: {0}")]
    Catalog(#[source] grainfold_catalog::CatalogError),
    #[error("catalog read lock was poisoned")]
    CatalogLockPoisoned,
    #[error("proposal queue lock was poisoned")]
    ProposalLockPoisoned,
    #[error("proposal queue I/O failed for {path}: {source}")]
    ProposalIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("proposal queue JSON is invalid at {path}: {source}")]
    ProposalDecode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("unsupported proposal queue format version {0}")]
    UnsupportedProposalFormat(u32),
    #[error("invalid cursor: {0}")]
    InvalidCursor(String),
    #[error("page size must be between 1 and {MAX_PAGE_SIZE}")]
    InvalidPageSize,
    #[error("asset not found in the catalog: {0}")]
    AssetNotFound(String),
    #[error("asset revision changed: proposed {proposed}, current {current}")]
    StaleAssetRevision { proposed: u64, current: u64 },
    #[error("invalid proposal: {0}")]
    InvalidProposal(String),
    #[error("proposal not found: {0}")]
    ProposalNotFound(String),
    #[error("proposal is no longer pending review: {0}")]
    ProposalNotPending(String),
    #[error("explicit confirmation is invalid: {0}")]
    InvalidConfirmation(String),
    #[error("confirmed change sink failed: {0}")]
    ApplyFailed(String),
    #[error("system clock is before the Unix epoch")]
    ClockBeforeUnixEpoch,
}
