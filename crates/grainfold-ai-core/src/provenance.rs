use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{ModelIdentity, ModelManifest};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AssetRevision {
    pub asset_id: String,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContentDigest {
    pub algorithm: String,
    pub value: String,
}

impl ContentDigest {
    pub fn sha256(value: impl Into<String>) -> Self {
        Self {
            algorithm: "sha256".into(),
            value: value.into(),
        }
    }
}

/// Confidence constrained to the inclusive range 0.0 through 1.0.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f32", into = "f32")]
pub struct Confidence(f32);

impl Confidence {
    pub fn new(value: f32) -> Result<Self, InvalidConfidence> {
        if value.is_finite() && (0.0..=1.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err(InvalidConfidence(value))
        }
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl From<Confidence> for f32 {
    fn from(value: Confidence) -> Self {
        value.0
    }
}

impl TryFrom<f32> for Confidence {
    type Error = InvalidConfidence;

    fn try_from(value: f32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

#[derive(Clone, Copy, Debug, Error, PartialEq)]
#[error("confidence {0} is outside the inclusive range 0.0 through 1.0")]
pub struct InvalidConfidence(pub f32);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeProvenance {
    pub runtime: String,
    pub runtime_version: String,
    pub backend: String,
    pub processor: Option<String>,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserDisposition {
    PendingReview,
    Accepted,
    Rejected,
    Modified,
}

/// Everything needed to explain and invalidate one derived result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    pub asset: AssetRevision,
    pub model: ModelIdentity,
    pub weight_digest: ContentDigest,
    pub preprocessing_version: String,
    pub prompt_version: Option<String>,
    pub confidence: Option<Confidence>,
    pub runtime: RuntimeProvenance,
    pub generated_at_unix_ms: u64,
    pub user_disposition: UserDisposition,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DerivedRecord<T> {
    pub value: T,
    pub provenance: Provenance,
}

impl<T> DerivedRecord<T> {
    pub fn validity_against(
        &self,
        asset: &AssetRevision,
        manifest: &ModelManifest,
    ) -> RecordValidity {
        if &self.provenance.asset != asset {
            return RecordValidity::Invalid(InvalidationReason::AssetRevisionChanged {
                recorded: self.provenance.asset.clone(),
                current: asset.clone(),
            });
        }
        if self.provenance.model != manifest.model {
            return RecordValidity::Invalid(InvalidationReason::ModelChanged {
                recorded: self.provenance.model.clone(),
                current: manifest.model.clone(),
            });
        }
        if self.provenance.weight_digest != manifest.weight_digest {
            return RecordValidity::Invalid(InvalidationReason::WeightDigestChanged {
                recorded: self.provenance.weight_digest.clone(),
                current: manifest.weight_digest.clone(),
            });
        }
        if self.provenance.preprocessing_version != manifest.preprocessing_version {
            return RecordValidity::Invalid(InvalidationReason::PreprocessingChanged {
                recorded: self.provenance.preprocessing_version.clone(),
                current: manifest.preprocessing_version.clone(),
            });
        }
        if self.provenance.prompt_version != manifest.prompt_version {
            return RecordValidity::Invalid(InvalidationReason::PromptChanged {
                recorded: self.provenance.prompt_version.clone(),
                current: manifest.prompt_version.clone(),
            });
        }
        RecordValidity::Current
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordValidity {
    Current,
    Invalid(InvalidationReason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InvalidationReason {
    AssetRevisionChanged {
        recorded: AssetRevision,
        current: AssetRevision,
    },
    ModelChanged {
        recorded: ModelIdentity,
        current: ModelIdentity,
    },
    WeightDigestChanged {
        recorded: ContentDigest,
        current: ContentDigest,
    },
    PreprocessingChanged {
        recorded: String,
        current: String,
    },
    PromptChanged {
        recorded: Option<String>,
        current: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CapabilitySpec;

    fn manifest(digest: &str) -> ModelManifest {
        ModelManifest {
            manifest_version: 1,
            model: ModelIdentity {
                provider: "local".into(),
                family: "test-model".into(),
                version: "1".into(),
            },
            weight_digest: ContentDigest::sha256(digest),
            preprocessing_version: "resize-v1".into(),
            prompt_version: Some("caption-v1".into()),
            capabilities: Vec::<CapabilitySpec>::new(),
            license: None,
            artifacts: vec![],
        }
    }

    fn record() -> DerivedRecord<String> {
        let manifest = manifest("digest-a");
        DerivedRecord {
            value: "result".into(),
            provenance: Provenance {
                asset: AssetRevision {
                    asset_id: "asset-1".into(),
                    revision: 7,
                },
                model: manifest.model,
                weight_digest: manifest.weight_digest,
                preprocessing_version: manifest.preprocessing_version,
                prompt_version: manifest.prompt_version,
                confidence: Some(Confidence::new(0.8).unwrap()),
                runtime: RuntimeProvenance {
                    runtime: "test".into(),
                    runtime_version: "1".into(),
                    backend: "cpu".into(),
                    processor: None,
                    duration_ms: 12,
                },
                generated_at_unix_ms: 100,
                user_disposition: UserDisposition::PendingReview,
            },
        }
    }

    #[test]
    fn changed_weight_digest_invalidates_record() {
        let record = record();
        let current_asset = record.provenance.asset.clone();
        let changed_manifest = manifest("digest-b");

        assert_eq!(
            record.validity_against(&current_asset, &changed_manifest),
            RecordValidity::Invalid(InvalidationReason::WeightDigestChanged {
                recorded: ContentDigest::sha256("digest-a"),
                current: ContentDigest::sha256("digest-b"),
            })
        );
    }

    #[test]
    fn confidence_rejects_non_finite_and_out_of_range_values() {
        assert!(Confidence::new(f32::NAN).is_err());
        assert!(Confidence::new(-0.1).is_err());
        assert!(Confidence::new(1.1).is_err());
        assert_eq!(Confidence::new(1.0).unwrap().get(), 1.0);
    }
}
