use serde::{Deserialize, Serialize};

use crate::{CapabilitySpec, ContentDigest};

/// Stable identity for a model, separate from the digest of its weights.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelIdentity {
    pub provider: String,
    pub family: String,
    pub version: String,
}

/// A model manifest is the local source of capability and reproducibility data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub manifest_version: u32,
    pub model: ModelIdentity,
    pub weight_digest: ContentDigest,
    pub preprocessing_version: String,
    pub prompt_version: Option<String>,
    pub capabilities: Vec<CapabilitySpec>,
    pub license: Option<String>,
    pub artifacts: Vec<ModelArtifact>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelArtifact {
    pub name: String,
    pub digest: ContentDigest,
    pub byte_len: u64,
}
