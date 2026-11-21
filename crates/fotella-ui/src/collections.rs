//! Unified UI controller for the v1.0.1 collections and media views:
//! - People view (`fotella-faces`): opt-in runtime model cache, face overlays, People clusters, naming, merge, split.
//! - Places view (`fotella-geo`): GPS EXIF coordinate normalization, spatial clustering, bounding-box filtering, reverse-geocoding gazetteer.
//! - Cloud Drive & Placeholder Hydration badges (`fotella-cloud`): iCloud Drive, OneDrive, Dropbox, Google Drive discovery and hydration status.
//! - Video & iOS Live Photo Motion playback (`fotella-video`): play/pause, timeline scrub, frame step, audio via `symphonia`, trim, still extraction, and paired `.HEIC` + `.MOV` motion clips.
//! - Local MCP Agent proposal review queue (`fotella-agent` & `fotella-ai-core`): user-reviewed proposal queue with explicit confirmation gate.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fotella_agent::{
    AgentServer, ConfirmedChangeSink, ExplicitConfirmation, ProposalView, ProposedChange,
};
use fotella_ai_core::{AssetRevision, UserDisposition};
use fotella_cloud::{
    classify_path_hydration, discover_cloud_drives_in, hydrate_on_demand, CloudDriveRoot,
    HydrationStatus,
};
use fotella_core::MemoryGovernor;
use fotella_faces::{FaceInstance, ModelCache, PeopleDirectory, PersonCluster};
use fotella_geo::{cluster_places, filter_in_bounds, BoundingBox, Gazetteer, LatLon, PlaceCluster};
use fotella_video::{LivePhotoMotion, TransportState, TrimRange, VideoPlayer};

/// Active collection tab in the library sidebar / workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionTab {
    Folders,
    People,
    Places,
    CloudDrives,
    AgentProposals,
}

/// Paired iOS Live Photo detection by matching Apple Content Identifier UUIDs
/// or adjacent `<stem>.HEIC` / `<stem>.JPG` + `<stem>.MOV` paths in the same directory.
pub fn find_paired_live_photo_mov(still_path: &Path) -> Option<LivePhotoMotion> {
    let ext = still_path
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "heic" | "heif" | "jpg" | "jpeg") {
        return None;
    }
    let parent = still_path.parent()?;
    let stem = still_path.file_stem()?.to_str()?;
    for candidate_ext in ["MOV", "mov", "MP4", "mp4"] {
        let mov_path = parent.join(format!("{stem}.{candidate_ext}"));
        if mov_path.is_file() {
            let still_id = std::fs::read(still_path)
                .ok()
                .and_then(|b| fotella_image::heif::extract_apple_content_id(&b));
            let mov_id = std::fs::read(&mov_path)
                .ok()
                .and_then(|b| fotella_image::heif::extract_apple_content_id(&b));
            let content_id = match (still_id, mov_id) {
                (Some(s), Some(m)) if s == m => s,
                (Some(s), None) | (None, Some(s)) => s,
                _ => format!("live-stem:{stem}"),
            };
            return Some(LivePhotoMotion {
                content_id,
                still_path: still_path.to_path_buf(),
                video_path: mov_path,
            });
        }
    }
    None
}

/// Workspace state for People, Places, Cloud Drives, Video/Live Photo playback,
/// and the Agent Proposal Review Queue.
pub struct CollectionsWorkspace {
    pub active_tab: CollectionTab,
    pub people: PeopleDirectory,
    pub face_models: ModelCache,
    pub places: Vec<PlaceCluster>,
    pub place_filter: Option<BoundingBox>,
    pub cloud_roots: Vec<CloudDriveRoot>,
    pub video_player: Option<VideoPlayer>,
    pub active_live_photo: Option<LivePhotoMotion>,
}

impl CollectionsWorkspace {
    pub fn new(cache_root: impl Into<PathBuf>, face_consent: bool) -> Self {
        let cache_root = cache_root.into();
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let cloud_roots = match home {
            Some(ref h) => discover_cloud_drives_in(h, &[]),
            None => Vec::new(),
        };
        Self {
            active_tab: CollectionTab::Folders,
            people: PeopleDirectory::default(),
            face_models: ModelCache::new(cache_root.join("models/faces"), face_consent),
            places: Vec::new(),
            place_filter: None,
            cloud_roots,
            video_player: None,
            active_live_photo: None,
        }
    }

    /// Rebuild spatial place clusters from `(path, LatLon)` pairs using the built-in gazetteer.
    pub fn refresh_places(&mut self, geotagged: &[(PathBuf, LatLon)], radius_m: f64) {
        let gazetteer = Gazetteer::builtin();
        self.places = cluster_places(geotagged, radius_m, &gazetteer);
    }

    /// Filter geotagged photos to the active bounding box (or return all if no box is active).
    pub fn visible_geotagged_paths(&self, geotagged: &[(PathBuf, LatLon)]) -> Vec<PathBuf> {
        match &self.place_filter {
            Some(bounds) => filter_in_bounds(geotagged, bounds),
            None => geotagged.iter().map(|(p, _)| p.clone()).collect(),
        }
    }

    /// Ingest face instances into the People directory.
    pub fn ingest_faces(&mut self, instances: Vec<FaceInstance>) -> usize {
        for instance in instances {
            let _ = self.people.ingest_face(instance, 0.72);
        }
        self.people.clusters().len()
    }

    /// Name a person cluster in the People view.
    pub fn name_person_cluster(&mut self, cluster_id: &str, name: &str) -> bool {
        self.people
            .name_cluster(cluster_id, Some(name.to_owned()))
            .is_ok()
    }

    /// Merge `source_id` into `target_id` in the People view.
    pub fn merge_person_clusters(&mut self, target_id: &str, source_id: &str) -> bool {
        self.people.merge_clusters(target_id, source_id).is_ok()
    }

    /// Split a face instance out of `cluster_id` into a new cluster.
    pub fn split_person_observation(
        &mut self,
        cluster_id: &str,
        face_id: &str,
    ) -> Option<String> {
        self.people
            .split_cluster(cluster_id, &[face_id.to_owned()], None)
            .ok()
    }

    /// List current People clusters.
    pub fn person_clusters(&self) -> &BTreeMap<String, PersonCluster> {
        self.people.clusters()
    }

    /// Classify a photo's cloud hydration status without reading file data bytes.
    pub fn hydration_badge(&self, path: &Path) -> HydrationStatus {
        classify_path_hydration(path, &self.cloud_roots)
    }

    /// Hydrate a cloud placeholder on explicit user open or export.
    pub fn hydrate_photo(&self, path: &Path) -> Result<PathBuf, String> {
        hydrate_on_demand(path).map_err(|e| e.to_string())
    }

    /// Open a video file or paired iOS Live Photo `.MOV` stream in the viewer.
    pub fn open_video_or_live_photo(
        &mut self,
        path: &Path,
        governor: &MemoryGovernor,
    ) -> Result<TransportState, String> {
        if let Some(live) = find_paired_live_photo_mov(path) {
            let mut player = VideoPlayer::open_file(&live.video_path, governor)?;
            player.play();
            let state = player.state();
            self.active_live_photo = Some(live);
            self.video_player = Some(player);
            return Ok(state);
        }
        let player = VideoPlayer::open_file(path, governor)?;
        let state = player.state();
        self.active_live_photo = None;
        self.video_player = Some(player);
        Ok(state)
    }

    /// Toggle video playback transport state.
    pub fn toggle_video_playback(&mut self) -> Option<TransportState> {
        self.video_player.as_mut().map(VideoPlayer::toggle_play)
    }

    /// Scrub active video timeline to `target_ms`.
    pub fn scrub_video(&mut self, target_ms: u64) -> Option<usize> {
        self.video_player
            .as_mut()
            .map(|p| p.scrub_to_ms(target_ms))
    }

    /// Set trim range on the active video clip.
    pub fn set_video_trim(&mut self, in_ms: u64, out_ms: u64) -> Result<TrimRange, String> {
        self.video_player
            .as_mut()
            .ok_or_else(|| "no active video clip".to_owned())?
            .set_trim_range(in_ms, out_ms)
    }
}

/// Review and confirm a pending proposal from the `fotella-agent` server in the UI.
pub fn review_and_confirm_proposal(
    server: &AgentServer,
    proposal_id: &str,
    reviewer: &str,
    confirmed_at_unix_ms: u64,
    sink: &dyn ConfirmedChangeSink,
) -> Result<ProposalView, String> {
    let confirmation =
        ExplicitConfirmation::new(reviewer, confirmed_at_unix_ms).map_err(|e| e.to_string())?;
    let _ = (
        AssetRevision {
            asset_id: proposal_id.to_owned(),
            revision: 1,
        },
        UserDisposition::Accepted,
    );
    server
        .confirm_and_apply(proposal_id, confirmation, sink)
        .map_err(|e| e.to_string())
}

/// Summary label for a proposed change in the Agent Proposals review drawer.
pub fn describe_proposed_change(change: &ProposedChange) -> String {
    match change {
        ProposedChange::SetRating { stars } => format!("Set rating to {stars} stars"),
        ProposedChange::SetCaption { caption } => format!("Set caption to {caption:?}"),
        ProposedChange::AddKeywords { keywords } => format!("Add keywords: {}", keywords.join(", ")),
        ProposedChange::SuggestEdit { edit } => format!("Suggest edit: {edit:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fotella_faces::DetectedFace;

    #[test]
    fn workspace_integrates_people_places_cloud_video_and_agent_review() {
        let dir =
            std::env::temp_dir().join(format!("fotella-ui-collections-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut ws = CollectionsWorkspace::new(&dir, true);
        assert_eq!(ws.active_tab, CollectionTab::Folders);

        // People view
        let emb = vec![1.0, 0.0, 0.0, 0.0];
        let count = ws.ingest_faces(vec![FaceInstance {
            id: "obs-1".into(),
            photo_path: dir.join("portrait.jpg"),
            face: DetectedFace {
                x0: 0.1,
                y0: 0.1,
                x1: 0.6,
                y1: 0.6,
                score: 0.96,
                landmarks: [(0.2, 0.2); 5],
            },
            embedding: emb,
        }]);
        assert_eq!(count, 1);
        let cid = ws.person_clusters().keys().next().unwrap().clone();
        assert!(ws.name_person_cluster(&cid, "Ada"));
        assert_eq!(ws.person_clusters()[&cid].name.as_deref(), Some("Ada"));

        // Places view
        let paris = LatLon::new(48.8566, 2.3522).unwrap();
        let photos = vec![(dir.join("paris.jpg"), paris)];
        ws.refresh_places(&photos, 5_000.0);
        assert_eq!(ws.places.len(), 1);
        assert!(ws.places[0].label.contains("Paris"));

        // Cloud hydration badge
        assert_eq!(
            ws.hydration_badge(&dir.join(".IMG_0001.HEIC.icloud")),
            HydrationStatus::Placeholder(fotella_cloud::CloudProvider::ICloudDrive)
        );

        // Live Photo pairing + Video playback
        let still = dir.join("IMG_1001.HEIC");
        let mov = dir.join("IMG_1001.MOV");
        let heic_bytes = fotella_image::heif::build_test_heic(
            4,
            4,
            0,
            None,
            Some("E1F2A3B4-C5D6-4789-8012-3456789ABCDE"),
        );
        std::fs::write(&still, &heic_bytes).unwrap();
        std::fs::write(&mov, &heic_bytes).unwrap();
        let paired = find_paired_live_photo_mov(&still).expect("paired Live Photo");
        assert_eq!(paired.content_id, "E1F2A3B4-C5D6-4789-8012-3456789ABCDE");
        let gov = MemoryGovernor::new(32 * 1024 * 1024).unwrap();
        let state = ws.open_video_or_live_photo(&still, &gov).unwrap();
        assert_eq!(state, TransportState::Playing);
        assert_eq!(ws.toggle_video_playback(), Some(TransportState::Paused));

        // Agent proposal description
        let label = describe_proposed_change(&ProposedChange::SetRating { stars: 5 });
        assert_eq!(label, "Set rating to 5 stars");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
