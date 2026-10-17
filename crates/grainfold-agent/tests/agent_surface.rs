use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// Per-process counter so two test threads that read the same clock value still get distinct scratch
/// paths. The clock alone is not unique: on this machine parallel threads have been observed reading the
/// identical nanosecond, which silently shares a temp file between tests and cross-contaminates them.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn scratch_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{sequence}", std::process::id())
}

use grainfold_agent::{
    AgentServer, CatalogReadModel, ChangeProposal, ConfirmedChangeSink, EditSuggestion,
    ExplicitConfirmation, ListAssetsParams, ProposalQueue, ProposalStatus, ProposeChangeParams,
    ProposedChange, MCP_TOOL_NAMES,
};
use grainfold_catalog::{CatalogIndex, ScannedPhoto};
use rmcp::handler::server::wrapper::Parameters;

struct ScratchFile(PathBuf);

impl ScratchFile {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("grainfold-agent-{}.jpg", scratch_suffix()));
        fs::write(&path, b"catalog fixture").unwrap();
        Self(path)
    }
}

impl Drop for ScratchFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct ScratchDirectory(PathBuf);

impl ScratchDirectory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("grainfold-agent-queue-{}", scratch_suffix()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn server_with_one_asset() -> (AgentServer, ScratchFile) {
    let file = ScratchFile::new();
    let metadata = fs::metadata(&file.0).unwrap();
    let index = CatalogIndex::open_in_memory().unwrap();
    index
        .upsert(&ScannedPhoto {
            path: file.0.clone(),
            size: metadata.len(),
            modified: metadata.modified().ok(),
            extension: "jpg".into(),
        })
        .unwrap();
    (AgentServer::new(index), file)
}

#[derive(Default)]
struct RecordingSink {
    applied: Arc<Mutex<Vec<String>>>,
}

impl RecordingSink {
    fn applied(&self) -> Vec<String> {
        self.applied.lock().unwrap().clone()
    }
}

impl ConfirmedChangeSink for RecordingSink {
    fn apply_confirmed(&self, proposal: &ChangeProposal) -> Result<(), String> {
        assert!(proposal.confirmation.is_some());
        self.applied
            .lock()
            .unwrap()
            .push(proposal.proposal_id.clone());
        Ok(())
    }
}

fn first_asset(server: &AgentServer) -> grainfold_agent::AssetRecord {
    server.catalog().all_assets().unwrap().remove(0)
}

#[test]
fn mcp_surface_is_exact_and_contains_no_action_or_confirmation_tool() {
    let (server, _file) = server_with_one_asset();
    let mut names: Vec<_> = server
        .mcp_tools()
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect();
    names.sort();
    assert_eq!(names, MCP_TOOL_NAMES);

    let definitions = serde_json::to_string(&server.mcp_tools())
        .unwrap()
        .to_ascii_lowercase();
    for forbidden in [
        "delete",
        "move_asset",
        "publish",
        "upload",
        "confirm_proposal",
        "apply_proposal",
    ] {
        assert!(
            !definitions.contains(forbidden),
            "forbidden capability leaked into MCP definitions: {forbidden}"
        );
    }

    for tool in server.mcp_tools() {
        assert!(
            tool.output_schema.is_some(),
            "tool lacks output schema: {}",
            tool.name
        );
        let annotations = tool.annotations.expect("every tool has safety annotations");
        assert_eq!(annotations.destructive_hint, Some(false));
        assert_eq!(annotations.open_world_hint, Some(false));
        assert_eq!(
            annotations.read_only_hint,
            Some(tool.name != "grainfold.propose_change")
        );
    }
}

#[test]
fn read_surface_comes_from_catalog_and_uses_stable_pagination() {
    let (server, file) = server_with_one_asset();
    assert_eq!(server.catalog().count().unwrap(), 1);

    let page = server
        .list_assets(Parameters(ListAssetsParams {
            cursor: None,
            limit: Some(1),
        }))
        .unwrap()
        .0;
    assert_eq!(page.assets.len(), 1);
    assert_eq!(page.assets[0].path, file.0.to_string_lossy());
    assert_eq!(page.assets[0].extension, "jpg");
    assert_ne!(page.assets[0].revision, 0);
    assert_eq!(page.next_cursor, None);
}

#[test]
fn proposal_cannot_mutate_library_state_without_explicit_confirmation() {
    let (server, _file) = server_with_one_asset();
    let asset = first_asset(&server);
    let sink = RecordingSink::default();

    let proposed = server
        .propose_change(Parameters(ProposeChangeParams {
            asset_id: asset.asset_id,
            asset_revision: asset.revision,
            change: ProposedChange::SetCaption {
                caption: "Candidate caption".into(),
            },
            rationale: "The caption describes the visible subject.".into(),
            provenance: None,
        }))
        .unwrap()
        .0;

    assert!(proposed.requires_explicit_confirmation);
    assert_eq!(proposed.proposal.status, ProposalStatus::PendingReview);
    assert!(sink.applied().is_empty());

    let confirmation = ExplicitConfirmation::new("local-user", 1_760_000_000_100).unwrap();
    let confirmed = server
        .confirm_and_apply(&proposed.proposal.proposal_id, confirmation, &sink)
        .unwrap();
    assert_eq!(confirmed.status, ProposalStatus::Confirmed);
    assert_eq!(sink.applied(), vec![proposed.proposal.proposal_id.clone()]);

    let second = server.confirm_and_apply(
        &proposed.proposal.proposal_id,
        ExplicitConfirmation::new("local-user", 1_760_000_000_200).unwrap(),
        &sink,
    );
    assert!(second
        .unwrap_err()
        .to_string()
        .contains("no longer pending"));
    assert_eq!(sink.applied(), vec![proposed.proposal.proposal_id]);
}

#[test]
fn stale_revision_blocks_confirmation_and_sink_execution() {
    let (server, file) = server_with_one_asset();
    let asset = first_asset(&server);
    let proposed = server
        .propose_change(Parameters(ProposeChangeParams {
            asset_id: asset.asset_id,
            asset_revision: asset.revision,
            change: ProposedChange::AddKeywords {
                keywords: vec!["grain".into()],
            },
            rationale: "Candidate keyword.".into(),
            provenance: None,
        }))
        .unwrap()
        .0;

    fs::write(&file.0, b"changed catalog fixture with another size").unwrap();
    let sink = RecordingSink::default();
    let error = server
        .confirm_and_apply(
            &proposed.proposal.proposal_id,
            ExplicitConfirmation::new("local-user", 2).unwrap(),
            &sink,
        )
        .unwrap_err();
    assert!(error.to_string().contains("asset revision changed"));
    assert!(sink.applied().is_empty());
}

#[test]
fn proposed_change_schema_has_only_review_safe_variants() {
    let schema = serde_json::to_string(&AgentServer::propose_change_tool_attr().input_schema)
        .unwrap()
        .to_ascii_lowercase();
    for forbidden in ["delete", "move", "publish", "upload"] {
        assert!(
            !schema.contains(forbidden),
            "forbidden operation leaked into proposal schema: {forbidden}"
        );
    }
    for allowed in ["set_caption", "add_keywords", "set_rating", "suggest_edit"] {
        assert!(schema.contains(allowed), "missing safe variant: {allowed}");
    }
    for safe_edit in [
        "rotate",
        "crop",
        "straighten",
        "exposure",
        "contrast",
        "white_balance",
        "saturation",
    ] {
        assert!(schema.contains(safe_edit), "missing safe edit: {safe_edit}");
    }
}

#[test]
fn out_of_bounds_edit_is_rejected_before_queueing() {
    let (server, _file) = server_with_one_asset();
    let asset = first_asset(&server);
    let result = server.propose_change(Parameters(ProposeChangeParams {
        asset_id: asset.asset_id,
        asset_revision: asset.revision,
        change: ProposedChange::SuggestEdit {
            edit: EditSuggestion::Crop {
                left: 0.8,
                top: 0.0,
                right: 0.2,
                bottom: 1.0,
            },
        },
        rationale: "Invalid crop must not enter review.".into(),
        provenance: None,
    }));
    assert!(result.is_err());
    assert!(server.proposals().list(true).unwrap().is_empty());
}

#[test]
fn durable_queue_survives_reopen_and_keeps_confirmation() {
    let directory = ScratchDirectory::new();
    let queue_path = directory.0.join("proposals.json");
    let file = ScratchFile::new();
    let metadata = fs::metadata(&file.0).unwrap();
    let index = CatalogIndex::open_in_memory().unwrap();
    index
        .upsert(&ScannedPhoto {
            path: file.0.clone(),
            size: metadata.len(),
            modified: metadata.modified().ok(),
            extension: "jpg".into(),
        })
        .unwrap();
    let server = AgentServer::with_parts(
        CatalogReadModel::new(index),
        ProposalQueue::open(&queue_path).unwrap(),
    );
    let asset = first_asset(&server);
    let proposed = server
        .propose_change(Parameters(ProposeChangeParams {
            asset_id: asset.asset_id,
            asset_revision: asset.revision,
            change: ProposedChange::SetRating { stars: 4 },
            rationale: "Candidate rating.".into(),
            provenance: None,
        }))
        .unwrap()
        .0;
    let sink = RecordingSink::default();
    server
        .confirm_and_apply(
            &proposed.proposal.proposal_id,
            ExplicitConfirmation::new("local-user", 1_760_000_000_100).unwrap(),
            &sink,
        )
        .unwrap();
    drop(server);

    let reopened = ProposalQueue::open(&queue_path).unwrap();
    assert!(reopened.list(false).unwrap().is_empty());
    let all = reopened.list(true).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].proposal_id, proposed.proposal.proposal_id);
    assert_eq!(all[0].status, ProposalStatus::Confirmed);
    assert_eq!(
        all[0].confirmation.as_ref().unwrap().confirmed_by,
        "local-user"
    );
}

#[test]
fn durable_queue_rejects_unknown_format_version() {
    let directory = ScratchDirectory::new();
    let queue_path = directory.0.join("proposals.json");
    fs::write(
        &queue_path,
        br#"{"format_version":99,"next_id":0,"proposals":{}}"#,
    )
    .unwrap();

    let error = match ProposalQueue::open(queue_path) {
        Ok(_) => panic!("unknown queue format was accepted"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("format version 99"));
}
