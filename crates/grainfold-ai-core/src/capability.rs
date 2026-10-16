use std::{future::Future, pin::Pin};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::{AiJob, AssetRevision, Confidence};

/// A provider feature discovered from the provider itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityKind {
    ImageEmbedding,
    TextEmbedding,
    Caption,
    AutoTags,
    Culling,
    DuplicateDetection,
    FaceNaming,
    EditSuggestions,
}

/// The class of user data a capability needs to receive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataClass {
    GeneratedPreview,
    OriginalAsset,
    Metadata,
    Text,
    FaceIdentity,
}

/// A capability reported by a provider during discovery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitySpec {
    pub kind: CapabilityKind,
    pub accepted_data: Vec<DataClass>,
    pub supports_structured_output: bool,
    pub max_batch_size: u32,
}

/// Where provider code executes. This is explicit and never inferred from a model name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLocation {
    Local,
    Remote,
}

/// A provider's discovered contract, suitable for caching by higher layers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderDescriptor {
    pub provider_id: String,
    pub display_name: String,
    pub execution_location: ExecutionLocation,
    pub capabilities: Vec<CapabilitySpec>,
    pub discovered_at_unix_ms: u64,
    pub expires_at_unix_ms: Option<u64>,
}

impl ProviderDescriptor {
    pub fn capability(&self, kind: CapabilityKind) -> Option<&CapabilitySpec> {
        self.capabilities.iter().find(|spec| spec.kind == kind)
    }
}

/// An asset representation passed to an adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetInput {
    pub asset: AssetRevision,
    pub data_class: DataClass,
    pub media_type: String,
    pub byte_len: u64,
}

/// Typed inputs accepted by the shared capability contract.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "input", rename_all = "snake_case")]
pub enum CapabilityInput {
    ImageEmbedding {
        image: AssetInput,
    },
    TextEmbedding {
        text: String,
    },
    Caption {
        image: AssetInput,
    },
    AutoTags {
        image: AssetInput,
    },
    Culling {
        images: Vec<AssetInput>,
    },
    DuplicateDetection {
        images: Vec<AssetInput>,
    },
    FaceNaming {
        image: AssetInput,
        candidates: Vec<String>,
    },
    EditSuggestions {
        image: AssetInput,
    },
}

impl CapabilityInput {
    pub fn kind(&self) -> CapabilityKind {
        match self {
            Self::ImageEmbedding { .. } => CapabilityKind::ImageEmbedding,
            Self::TextEmbedding { .. } => CapabilityKind::TextEmbedding,
            Self::Caption { .. } => CapabilityKind::Caption,
            Self::AutoTags { .. } => CapabilityKind::AutoTags,
            Self::Culling { .. } => CapabilityKind::Culling,
            Self::DuplicateDetection { .. } => CapabilityKind::DuplicateDetection,
            Self::FaceNaming { .. } => CapabilityKind::FaceNaming,
            Self::EditSuggestions { .. } => CapabilityKind::EditSuggestions,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingResult {
    pub values: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptionResult {
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TagSuggestion {
    pub tag: String,
    pub confidence: Confidence,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CullScore {
    pub asset: AssetRevision,
    pub score: Confidence,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub assets: Vec<AssetRevision>,
    pub similarity: Confidence,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceNameSuggestion {
    pub name: String,
    pub confidence: Confidence,
}

/// A bounded, previewable edit proposal. The edit crate owns final validation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditSuggestion {
    pub operation: String,
    pub parameters: Value,
    pub confidence: Confidence,
}

/// Typed outputs from every capability currently in scope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "snake_case")]
pub enum CapabilityResult {
    ImageEmbedding(EmbeddingResult),
    TextEmbedding(EmbeddingResult),
    Caption(CaptionResult),
    AutoTags(Vec<TagSuggestion>),
    Culling(Vec<CullScore>),
    DuplicateDetection(Vec<DuplicateGroup>),
    FaceNaming(Vec<FaceNameSuggestion>),
    EditSuggestions(Vec<EditSuggestion>),
}

impl CapabilityResult {
    pub fn kind(&self) -> CapabilityKind {
        match self {
            Self::ImageEmbedding(_) => CapabilityKind::ImageEmbedding,
            Self::TextEmbedding(_) => CapabilityKind::TextEmbedding,
            Self::Caption(_) => CapabilityKind::Caption,
            Self::AutoTags(_) => CapabilityKind::AutoTags,
            Self::Culling(_) => CapabilityKind::Culling,
            Self::DuplicateDetection(_) => CapabilityKind::DuplicateDetection,
            Self::FaceNaming(_) => CapabilityKind::FaceNaming,
            Self::EditSuggestions(_) => CapabilityKind::EditSuggestions,
        }
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ProviderError {
    #[error("provider does not support capability {0:?}")]
    UnsupportedCapability(CapabilityKind),
    #[error("provider rejected the request: {0}")]
    InvalidRequest(String),
    #[error("provider execution failed: {0}")]
    Execution(String),
}

pub type ProviderFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CapabilityResult, ProviderError>> + Send + 'a>>;

/// Provider-neutral runtime boundary. Implementations belong in runtime crates.
pub trait CapabilityProvider: Send + Sync {
    fn descriptor(&self) -> &ProviderDescriptor;

    fn execute<'a>(&'a self, job: &'a AiJob) -> ProviderFuture<'a>;
}
