//! Local face detection, recognition, and People cluster management (`fotella-faces`).
//!
//! Compliant with Licence Gate 4 and Gate 13: zero `.onnx` or `.bin` model weights are
//! bundled in the repository or installers. Cleared open-source model weights (Apache-2.0
//! AuraFace-v1 and MIT YuNet) are downloaded only on explicit user opt-in consent, verified
//! against pinned SHA-256 digests, and stored in the user's application cache directory with
//! full offline fallback when weights are not yet downloaded.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Exact SHA-256 digest of the cleared YuNet face detector (`face_detection_yunet_2023mar.onnx`, MIT).
pub const YUNET_SHA256: &str = "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4";
/// Exact file size of `face_detection_yunet_2023mar.onnx`.
pub const YUNET_SIZE_BYTES: u64 = 232_589;
/// Canonical download URL for YuNet (`MIT`).
pub const YUNET_URL: &str = "https://github.com/opencv/opencv_zoo/raw/131637e6d8fb4fa1fb0fd4fcfa6ec3fbcfbe2c91/models/face_detection_yunet/face_detection_yunet_2023mar.onnx";

/// Exact SHA-256 digest of the cleared AuraFace-v1 face recognition embedder (`auraface_v1.onnx`, Apache-2.0).
pub const AURAFACE_SHA256: &str =
    "a7933ea5330113b01c9b60351d8f4c33003f145d8470ac5f0e52ee2effe25c60";
/// Exact file size of `auraface_v1.onnx`.
pub const AURAFACE_SIZE_BYTES: u64 = 261_046_037;
/// Canonical download URL for AuraFace-v1 (`Apache-2.0`).
pub const AURAFACE_URL: &str = "https://huggingface.co/fal/AuraFace-v1/resolve/3ebfd1ab18df2b08ca7a74fb2bc24be4d73aa20f/glintr100.onnx";

/// Standard 5-landmark 112x112 alignment template (left eye, right eye, nose tip, left mouth, right mouth).
pub const TEMPLATE_112: [(f32, f32); 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

/// Top faces averaged when scoring a person cluster.
pub const TOP_FACES: usize = 2;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FaceError {
    #[error("face recognition requires opt-in consent before downloading or running models")]
    ConsentRequired,
    #[error("model `{id}` digest mismatch: expected {expected}, got {actual}")]
    DigestMismatch {
        id: String,
        expected: String,
        actual: String,
    },
    #[error("model `{0}` is not downloaded in the local cache (offline fallback active)")]
    ModelOffline(String),
    #[error("invalid face input: {0}")]
    InvalidInput(String),
    #[error("person cluster `{0}` was not found")]
    ClusterNotFound(String),
    #[error("I/O error: {0}")]
    Io(String),
}

/// Role of a cleared local face model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelRole {
    Detector,
    Embedder,
}

/// Pinned model specification for opt-in runtime download into the user's app-data cache.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedModelSpec {
    pub id: String,
    pub name: String,
    pub role: ModelRole,
    pub license: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub file_name: String,
}

/// Cleared open-source model specifications (`YuNet` MIT detector + `AuraFace-v1` Apache-2.0 embedder).
pub fn cleared_models() -> [PinnedModelSpec; 2] {
    [
        PinnedModelSpec {
            id: "yunet-2023mar".into(),
            name: "YuNet Face Detector (2023mar)".into(),
            role: ModelRole::Detector,
            license: "MIT".into(),
            url: YUNET_URL.into(),
            sha256: YUNET_SHA256.into(),
            size_bytes: YUNET_SIZE_BYTES,
            file_name: "face_detection_yunet_2023mar.onnx".into(),
        },
        PinnedModelSpec {
            id: "auraface-v1".into(),
            name: "AuraFace v1 Embedder".into(),
            role: ModelRole::Embedder,
            license: "Apache-2.0".into(),
            url: AURAFACE_URL.into(),
            sha256: AURAFACE_SHA256.into(),
            size_bytes: AURAFACE_SIZE_BYTES,
            file_name: "auraface_v1.onnx".into(),
        },
    ]
}

/// Pure-Rust FIPS 180-4 SHA-256 implementation for verifying opt-in model downloads against pinned digests.
pub fn sha256_hex(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(bytes.len() + 72);
    padded.extend_from_slice(bytes);
    padded.push(0x80);
    while (padded.len() + 8) % 64 != 0 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (acc, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *acc = acc.wrapping_add(v);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

/// Manages opt-in model consent and verified cache storage in the user's app-data cache directory.
#[derive(Clone, Debug)]
pub struct ModelCache {
    cache_dir: PathBuf,
    consented: bool,
}

impl ModelCache {
    pub fn new(cache_dir: impl Into<PathBuf>, consented: bool) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            consented,
        }
    }

    pub fn consented(&self) -> bool {
        self.consented
    }

    pub fn set_consented(&mut self, consented: bool) {
        self.consented = consented;
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn model_path(&self, spec: &PinnedModelSpec) -> PathBuf {
        self.cache_dir.join(&spec.file_name)
    }

    /// Stage downloaded model bytes into the user's cache directory after verifying
    /// consent and the exact pinned SHA-256 digest.
    pub fn stage_verified_bytes(
        &self,
        spec: &PinnedModelSpec,
        bytes: &[u8],
    ) -> Result<PathBuf, FaceError> {
        if !self.consented {
            return Err(FaceError::ConsentRequired);
        }
        let actual = sha256_hex(bytes);
        if actual != spec.sha256 {
            return Err(FaceError::DigestMismatch {
                id: spec.id.clone(),
                expected: spec.sha256.clone(),
                actual,
            });
        }
        fs::create_dir_all(&self.cache_dir).map_err(|e| FaceError::Io(e.to_string()))?;
        let dest = self.model_path(spec);
        fs::write(&dest, bytes).map_err(|e| FaceError::Io(e.to_string()))?;
        Ok(dest)
    }

    /// Check whether a pinned model is present in the cache and matches its SHA-256 digest.
    /// When absent, returns `Err(FaceError::ModelOffline)` for graceful offline fallback.
    pub fn verify_cached(&self, spec: &PinnedModelSpec) -> Result<PathBuf, FaceError> {
        if !self.consented {
            return Err(FaceError::ConsentRequired);
        }
        let path = self.model_path(spec);
        let Ok(bytes) = fs::read(&path) else {
            return Err(FaceError::ModelOffline(spec.id.clone()));
        };
        let actual = sha256_hex(&bytes);
        if actual != spec.sha256 {
            return Err(FaceError::DigestMismatch {
                id: spec.id.clone(),
                expected: spec.sha256.clone(),
                actual,
            });
        }
        Ok(path)
    }
}

/// A detected face bounding box in normalized image coordinates (`0.0..=1.0`) plus landmarks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DetectedFace {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub score: f32,
    pub landmarks: [(f32, f32); 5],
}

impl DetectedFace {
    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }
}

/// Intersection-over-union of two face boxes.
pub fn iou(a: &DetectedFace, b: &DetectedFace) -> f32 {
    let w = (a.x1.min(b.x1) - a.x0.max(b.x0)).max(0.0);
    let h = (a.y1.min(b.y1) - a.y0.max(b.y0)).max(0.0);
    let inter = w * h;
    let union = a.area() + b.area() - inter;
    if union > 0.0 {
        inter / union
    } else {
        0.0
    }
}

/// Non-maximum suppression over candidate face detections.
pub fn non_max_suppression(
    mut candidates: Vec<DetectedFace>,
    min_score: f32,
    nms_iou: f32,
    max_faces: usize,
) -> Vec<DetectedFace> {
    candidates.retain(|c| c.score.is_finite() && c.score >= min_score);
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<DetectedFace> = Vec::new();
    for c in candidates {
        if kept.len() >= max_faces {
            break;
        }
        let clipped = DetectedFace {
            x0: c.x0.clamp(0.0, 1.0),
            y0: c.y0.clamp(0.0, 1.0),
            x1: c.x1.clamp(0.0, 1.0),
            y1: c.y1.clamp(0.0, 1.0),
            ..c
        };
        if clipped.width() <= 1e-4 || clipped.height() <= 1e-4 {
            continue;
        }
        if kept.iter().any(|k| iou(k, &clipped) > nms_iou) {
            continue;
        }
        kept.push(clipped);
    }
    kept
}

/// Similarity transform `q = a * p + t` for 5-landmark face alignment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Similarity {
    pub a: (f32, f32),
    pub t: (f32, f32),
}

impl Similarity {
    pub fn scale(&self) -> f32 {
        self.a.0.hypot(self.a.1)
    }

    pub fn apply(&self, p: (f32, f32)) -> (f32, f32) {
        (
            self.a.0 * p.0 - self.a.1 * p.1 + self.t.0,
            self.a.0 * p.1 + self.a.1 * p.0 + self.t.1,
        )
    }
}

/// Least-squares similarity transform mapping `from` points onto `to` points.
pub fn fit_similarity(from: &[(f32, f32)], to: &[(f32, f32)]) -> Option<Similarity> {
    if from.len() != to.len() || from.len() < 2 {
        return None;
    }
    let n = from.len() as f32;
    let mean = |pts: &[(f32, f32)]| {
        (
            pts.iter().map(|p| p.0).sum::<f32>() / n,
            pts.iter().map(|p| p.1).sum::<f32>() / n,
        )
    };
    let (mp, mq) = (mean(from), mean(to));
    let (mut re, mut im, mut norm) = (0.0f32, 0.0f32, 0.0f32);
    for (p, q) in from.iter().zip(to) {
        let (px, py, qx, qy) = (p.0 - mp.0, p.1 - mp.1, q.0 - mq.0, q.1 - mq.1);
        re += px * qx + py * qy;
        im += px * qy - py * qx;
        norm += px * px + py * py;
    }
    if !(norm.is_finite() && norm > 1e-9) {
        return None;
    }
    let a = (re / norm, im / norm);
    let t = (
        mq.0 - (a.0 * mp.0 - a.1 * mp.1),
        mq.1 - (a.0 * mp.1 + a.1 * mp.0),
    );
    (a.0.is_finite() && a.1.is_finite() && t.0.is_finite() && t.1.is_finite())
        .then_some(Similarity { a, t })
}

/// Normalize an embedding vector to unit L2 length.
pub fn normalize_embedding(raw: &[f32]) -> Result<Vec<f32>, FaceError> {
    if raw.is_empty() || raw.iter().any(|v| !v.is_finite()) {
        return Err(FaceError::InvalidInput(
            "embedding must be non-empty and finite".into(),
        ));
    }
    let norm = raw
        .iter()
        .map(|&v| f64::from(v).powi(2))
        .sum::<f64>()
        .sqrt();
    if !norm.is_finite() || norm < 1e-9 {
        return Err(FaceError::InvalidInput("embedding norm is zero".into()));
    }
    Ok(raw.iter().map(|&v| (f64::from(v) / norm) as f32).collect())
}

/// Cosine similarity of two unit embedding vectors.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let mut sum = 0.0f32;
    for (x, y) in a.iter().zip(b) {
        sum += x * y;
    }
    sum.is_finite().then_some(sum)
}

/// One face instance belonging to a photo in the library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceInstance {
    pub id: String,
    pub photo_path: PathBuf,
    pub face: DetectedFace,
    pub embedding: Vec<f32>,
}

/// A person cluster in the People view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonCluster {
    pub id: String,
    pub name: Option<String>,
    pub face_ids: Vec<String>,
}

/// People directory managing face instances, cosine clustering, cluster naming, merge, and split.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PeopleDirectory {
    faces: BTreeMap<String, FaceInstance>,
    clusters: BTreeMap<String, PersonCluster>,
    next_cluster_seq: u64,
}

impl PeopleDirectory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn faces(&self) -> &BTreeMap<String, FaceInstance> {
        &self.faces
    }

    pub fn clusters(&self) -> &BTreeMap<String, PersonCluster> {
        &self.clusters
    }

    /// Add a face instance and assign it to the best matching cluster at or above
    /// `similarity_threshold`, or create a new cluster if none matches.
    pub fn ingest_face(
        &mut self,
        mut instance: FaceInstance,
        similarity_threshold: f32,
    ) -> Result<String, FaceError> {
        instance.embedding = normalize_embedding(&instance.embedding)?;
        let face_id = instance.id.clone();
        let mut best: Option<(String, f32)> = None;
        for (cid, cluster) in &self.clusters {
            let mut sims: Vec<f32> = cluster
                .face_ids
                .iter()
                .filter_map(|fid| self.faces.get(fid))
                .filter_map(|other| cosine_similarity(&instance.embedding, &other.embedding))
                .collect();
            if sims.is_empty() {
                continue;
            }
            sims.sort_by(|a, b| b.partial_cmp(a).unwrap_or(Ordering::Equal));
            let top = &sims[..sims.len().min(TOP_FACES)];
            let score = top.iter().sum::<f32>() / top.len() as f32;
            if score >= similarity_threshold
                && best
                    .as_ref()
                    .is_none_or(|(_, best_score)| score > *best_score)
            {
                best = Some((cid.clone(), score));
            }
        }
        self.faces.insert(face_id.clone(), instance);
        let cluster_id = match best {
            Some((cid, _)) => {
                if let Some(c) = self.clusters.get_mut(&cid) {
                    if !c.face_ids.contains(&face_id) {
                        c.face_ids.push(face_id);
                    }
                }
                cid
            }
            None => {
                self.next_cluster_seq += 1;
                let cid = format!("person-{}", self.next_cluster_seq);
                self.clusters.insert(
                    cid.clone(),
                    PersonCluster {
                        id: cid.clone(),
                        name: None,
                        face_ids: vec![face_id],
                    },
                );
                cid
            }
        };
        Ok(cluster_id)
    }

    /// Assign or update the display name of a person cluster.
    pub fn name_cluster(
        &mut self,
        cluster_id: &str,
        name: Option<String>,
    ) -> Result<(), FaceError> {
        let cluster = self
            .clusters
            .get_mut(cluster_id)
            .ok_or_else(|| FaceError::ClusterNotFound(cluster_id.to_owned()))?;
        cluster.name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        Ok(())
    }

    /// Merge `source_id` into `target_id`, preserving all face memberships and removing `source_id`.
    pub fn merge_clusters(&mut self, target_id: &str, source_id: &str) -> Result<(), FaceError> {
        if target_id == source_id {
            return Ok(());
        }
        if !self.clusters.contains_key(target_id) {
            return Err(FaceError::ClusterNotFound(target_id.to_owned()));
        }
        let source = self
            .clusters
            .remove(source_id)
            .ok_or_else(|| FaceError::ClusterNotFound(source_id.to_owned()))?;
        let target = self.clusters.get_mut(target_id).expect("checked above");
        if target.name.is_none() {
            target.name = source.name;
        }
        for fid in source.face_ids {
            if !target.face_ids.contains(&fid) {
                target.face_ids.push(fid);
            }
        }
        Ok(())
    }

    /// Split `face_ids_to_move` out of `cluster_id` into a newly created person cluster.
    pub fn split_cluster(
        &mut self,
        cluster_id: &str,
        face_ids_to_move: &[String],
        new_name: Option<String>,
    ) -> Result<String, FaceError> {
        let cluster = self
            .clusters
            .get_mut(cluster_id)
            .ok_or_else(|| FaceError::ClusterNotFound(cluster_id.to_owned()))?;
        let mut moved = Vec::new();
        cluster.face_ids.retain(|fid| {
            if face_ids_to_move.contains(fid) {
                moved.push(fid.clone());
                false
            } else {
                true
            }
        });
        if moved.is_empty() {
            return Err(FaceError::InvalidInput(
                "none of the requested faces belonged to the source cluster".into(),
            ));
        }
        if cluster.face_ids.is_empty() {
            self.clusters.remove(cluster_id);
        }
        self.next_cluster_seq += 1;
        let new_id = format!("person-{}", self.next_cluster_seq);
        self.clusters.insert(
            new_id.clone(),
            PersonCluster {
                id: new_id.clone(),
                name: new_name
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty()),
                face_ids: moved,
            },
        );
        Ok(new_id)
    }

    /// Return all unique photo paths containing a face in `cluster_id`.
    pub fn photos_for_cluster(&self, cluster_id: &str) -> Vec<PathBuf> {
        let Some(cluster) = self.clusters.get(cluster_id) else {
            return Vec::new();
        };
        let mut paths = Vec::new();
        for fid in &cluster.face_ids {
            if let Some(face) = self.faces.get(fid) {
                if !paths.contains(&face.photo_path) {
                    paths.push(face.photo_path.clone());
                }
            }
        }
        paths
    }

    /// Return all detected faces for a given photo path, with their cluster ID and optional person name.
    pub fn faces_for_photo(&self, photo: &Path) -> Vec<(FaceInstance, String, Option<String>)> {
        let mut out = Vec::new();
        for cluster in self.clusters.values() {
            for fid in &cluster.face_ids {
                if let Some(inst) = self.faces.get(fid) {
                    if inst.photo_path == photo {
                        out.push((inst.clone(), cluster.id.clone(), cluster.name.clone()));
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_face(score: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> DetectedFace {
        DetectedFace {
            x0,
            y0,
            x1,
            y1,
            score,
            landmarks: TEMPLATE_112,
        }
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn cleared_models_pin_yunet_and_auraface_digests() {
        let models = cleared_models();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].role, ModelRole::Detector);
        assert_eq!(models[0].license, "MIT");
        assert_eq!(models[0].sha256, YUNET_SHA256);
        assert_eq!(models[1].role, ModelRole::Embedder);
        assert_eq!(models[1].license, "Apache-2.0");
        assert_eq!(models[1].sha256, AURAFACE_SHA256);
    }

    #[test]
    fn model_cache_enforces_opt_in_consent_gate() {
        let dir =
            std::env::temp_dir().join(format!("fotella-faces-consent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = ModelCache::new(&dir, false);
        let spec = &cleared_models()[0];
        assert_eq!(
            cache.stage_verified_bytes(spec, b"test"),
            Err(FaceError::ConsentRequired)
        );
        assert_eq!(cache.verify_cached(spec), Err(FaceError::ConsentRequired));
    }

    #[test]
    fn model_cache_rejects_digest_mismatch() {
        let dir = std::env::temp_dir().join(format!("fotella-faces-digest-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = ModelCache::new(&dir, true);
        let spec = &cleared_models()[0];
        let err = cache
            .stage_verified_bytes(spec, b"wrong bytes")
            .unwrap_err();
        assert!(matches!(err, FaceError::DigestMismatch { .. }));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_cache_offline_fallback_when_weights_absent() {
        let dir =
            std::env::temp_dir().join(format!("fotella-faces-offline-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = ModelCache::new(&dir, true);
        let spec = &cleared_models()[0];
        assert_eq!(
            cache.verify_cached(spec),
            Err(FaceError::ModelOffline(spec.id.clone()))
        );
    }

    #[test]
    fn model_cache_stages_and_verifies_matching_digest() {
        let dir = std::env::temp_dir().join(format!("fotella-faces-stage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = ModelCache::new(&dir, true);
        let payload = b"synthetic-cleared-weights";
        let spec = PinnedModelSpec {
            id: "test-detector".into(),
            name: "Test Detector".into(),
            role: ModelRole::Detector,
            license: "MIT".into(),
            url: "https://example.org/test.onnx".into(),
            sha256: sha256_hex(payload),
            size_bytes: payload.len() as u64,
            file_name: "test.onnx".into(),
        };
        let path = cache.stage_verified_bytes(&spec, payload).unwrap();
        assert!(path.is_file());
        assert_eq!(cache.verify_cached(&spec).unwrap(), path);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_max_suppression_deduplicates_overlapping_boxes() {
        let a = sample_face(0.95, 0.1, 0.1, 0.3, 0.3);
        let b = sample_face(0.80, 0.11, 0.11, 0.31, 0.31);
        let c = sample_face(0.88, 0.6, 0.6, 0.8, 0.8);
        let kept = non_max_suppression(vec![b, c, a], 0.6, 0.3, 10);
        assert_eq!(kept.len(), 2);
        assert!((kept[0].score - 0.95).abs() < 1e-6);
        assert!((kept[1].score - 0.88).abs() < 1e-6);
    }

    #[test]
    fn fit_similarity_recovers_rotation_and_scale() {
        let (s, th) = (0.8f32, 18.0f32.to_radians());
        let truth = Similarity {
            a: (s * th.cos(), s * th.sin()),
            t: (12.0, -7.0),
        };
        let from = TEMPLATE_112.to_vec();
        let to: Vec<(f32, f32)> = from.iter().map(|&p| truth.apply(p)).collect();
        let m = fit_similarity(&from, &to).unwrap();
        assert!((m.a.0 - truth.a.0).abs() < 1e-4);
        assert!((m.a.1 - truth.a.1).abs() < 1e-4);
        assert!((m.t.0 - truth.t.0).abs() < 1e-3);
        assert!((m.t.1 - truth.t.1).abs() < 1e-3);
    }

    #[test]
    fn normalize_and_cosine_similarity_behave_accurately() {
        let u1 = normalize_embedding(&[3.0, 4.0, 0.0]).unwrap();
        let u2 = normalize_embedding(&[3.0, 4.0, 0.0]).unwrap();
        let ortho = normalize_embedding(&[0.0, 0.0, 5.0]).unwrap();
        assert!((cosine_similarity(&u1, &u2).unwrap() - 1.0).abs() < 1e-6);
        assert!(cosine_similarity(&u1, &ortho).unwrap().abs() < 1e-6);
        assert!(normalize_embedding(&[0.0, 0.0]).is_err());
        assert!(normalize_embedding(&[f32::NAN, 1.0]).is_err());
    }

    #[test]
    fn people_directory_clusters_similar_embeddings() {
        let mut dir = PeopleDirectory::new();
        let c1 = dir
            .ingest_face(
                FaceInstance {
                    id: "f1".into(),
                    photo_path: PathBuf::from("/photos/a.jpg"),
                    face: sample_face(0.9, 0.1, 0.1, 0.2, 0.2),
                    embedding: vec![1.0, 0.1, 0.0],
                },
                0.75,
            )
            .unwrap();
        let c2 = dir
            .ingest_face(
                FaceInstance {
                    id: "f2".into(),
                    photo_path: PathBuf::from("/photos/b.jpg"),
                    face: sample_face(0.92, 0.2, 0.2, 0.3, 0.3),
                    embedding: vec![0.98, 0.12, 0.0],
                },
                0.75,
            )
            .unwrap();
        let c3 = dir
            .ingest_face(
                FaceInstance {
                    id: "f3".into(),
                    photo_path: PathBuf::from("/photos/c.jpg"),
                    face: sample_face(0.91, 0.4, 0.4, 0.5, 0.5),
                    embedding: vec![0.0, 1.0, 0.0],
                },
                0.75,
            )
            .unwrap();
        assert_eq!(c1, c2);
        assert_ne!(c1, c3);
        assert_eq!(dir.clusters().len(), 2);
        assert_eq!(dir.photos_for_cluster(&c1).len(), 2);
    }

    #[test]
    fn people_directory_names_and_clears_cluster() {
        let mut dir = PeopleDirectory::new();
        let cid = dir
            .ingest_face(
                FaceInstance {
                    id: "f1".into(),
                    photo_path: PathBuf::from("/photos/a.jpg"),
                    face: sample_face(0.9, 0.1, 0.1, 0.2, 0.2),
                    embedding: vec![1.0, 0.0, 0.0],
                },
                0.75,
            )
            .unwrap();
        dir.name_cluster(&cid, Some("Alice".into())).unwrap();
        assert_eq!(
            dir.clusters().get(&cid).unwrap().name.as_deref(),
            Some("Alice")
        );
        dir.name_cluster(&cid, Some("   ".into())).unwrap();
        assert_eq!(dir.clusters().get(&cid).unwrap().name, None);
    }

    #[test]
    fn people_directory_merges_two_clusters() {
        let mut dir = PeopleDirectory::new();
        let c1 = dir
            .ingest_face(
                FaceInstance {
                    id: "f1".into(),
                    photo_path: PathBuf::from("/photos/a.jpg"),
                    face: sample_face(0.9, 0.1, 0.1, 0.2, 0.2),
                    embedding: vec![1.0, 0.0, 0.0],
                },
                0.75,
            )
            .unwrap();
        let c2 = dir
            .ingest_face(
                FaceInstance {
                    id: "f2".into(),
                    photo_path: PathBuf::from("/photos/b.jpg"),
                    face: sample_face(0.9, 0.3, 0.3, 0.4, 0.4),
                    embedding: vec![0.0, 1.0, 0.0],
                },
                0.75,
            )
            .unwrap();
        dir.name_cluster(&c2, Some("Bob".into())).unwrap();
        dir.merge_clusters(&c1, &c2).unwrap();
        assert_eq!(dir.clusters().len(), 1);
        let merged = dir.clusters().get(&c1).unwrap();
        assert_eq!(merged.name.as_deref(), Some("Bob"));
        assert_eq!(merged.face_ids, vec!["f1".to_string(), "f2".to_string()]);
    }

    #[test]
    fn people_directory_splits_cluster_and_queries_photo_faces() {
        let mut dir = PeopleDirectory::new();
        let c1 = dir
            .ingest_face(
                FaceInstance {
                    id: "f1".into(),
                    photo_path: PathBuf::from("/photos/a.jpg"),
                    face: sample_face(0.9, 0.1, 0.1, 0.2, 0.2),
                    embedding: vec![1.0, 0.0, 0.0],
                },
                0.75,
            )
            .unwrap();
        dir.ingest_face(
            FaceInstance {
                id: "f2".into(),
                photo_path: PathBuf::from("/photos/a.jpg"),
                face: sample_face(0.9, 0.5, 0.5, 0.6, 0.6),
                embedding: vec![0.99, 0.05, 0.0],
            },
            0.75,
        )
        .unwrap();
        let split_id = dir
            .split_cluster(&c1, &["f2".to_string()], Some("Charlie".into()))
            .unwrap();
        assert_ne!(c1, split_id);
        assert_eq!(dir.clusters().len(), 2);
        let overlays = dir.faces_for_photo(Path::new("/photos/a.jpg"));
        assert_eq!(overlays.len(), 2);
    }

    #[test]
    fn people_directory_round_trips_json_serialization() {
        let mut dir = PeopleDirectory::new();
        let cid = dir
            .ingest_face(
                FaceInstance {
                    id: "f1".into(),
                    photo_path: PathBuf::from("/photos/a.jpg"),
                    face: sample_face(0.94, 0.2, 0.2, 0.4, 0.4),
                    embedding: vec![0.6, 0.8, 0.0],
                },
                0.75,
            )
            .unwrap();
        dir.name_cluster(&cid, Some("Dana".into())).unwrap();
        let json = serde_json::to_string(&dir).unwrap();
        let decoded: PeopleDirectory = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.clusters(), dir.clusters());
        assert_eq!(decoded.faces(), dir.faces());
    }
}
