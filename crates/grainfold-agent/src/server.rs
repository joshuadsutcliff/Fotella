use grainfold_ai_core::{AssetRevision, UserDisposition};
use grainfold_catalog::CatalogIndex;
use rmcp::{
    handler::server::{
        router::tool::ToolRouter,
        wrapper::{Json, Parameters},
    },
    tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler,
};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    AgentError, CatalogReadModel, ChangeProposal, ConfirmedChangeSink, ExplicitConfirmation,
    LibrarySummaryOutput, ListAssetsOutput, ListAssetsParams, ListProposalsOutput,
    ListProposalsParams, ProposalQueue, ProposeChangeOutput, ProposeChangeParams, ReadAssetOutput,
    ReadAssetParams, MAX_PAGE_SIZE,
};

pub const TOOL_API_VERSION: u32 = 1;

/// Exact public MCP surface. Confirmation and application are absent by design.
pub const MCP_TOOL_NAMES: [&str; 5] = [
    "grainfold.library_summary",
    "grainfold.list_assets",
    "grainfold.list_proposals",
    "grainfold.propose_change",
    "grainfold.read_asset",
];

#[derive(Clone)]
pub struct AgentServer {
    catalog: CatalogReadModel,
    proposals: ProposalQueue,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl AgentServer {
    /// Construct a server with a process-local queue, primarily for tests and
    /// hosts that supply persistence elsewhere.
    pub fn new(index: CatalogIndex) -> Self {
        Self::with_parts(CatalogReadModel::new(index), ProposalQueue::default())
    }

    /// Construct a server backed by a durable proposal queue.
    pub fn with_durable_queue(
        index: CatalogIndex,
        proposal_path: impl AsRef<Path>,
    ) -> Result<Self, AgentError> {
        Ok(Self::with_parts(
            CatalogReadModel::new(index),
            ProposalQueue::open(proposal_path)?,
        ))
    }

    pub fn with_parts(catalog: CatalogReadModel, proposals: ProposalQueue) -> Self {
        Self {
            catalog,
            proposals,
            tool_router: Self::tool_router(),
        }
    }

    pub fn catalog(&self) -> &CatalogReadModel {
        &self.catalog
    }

    pub fn proposals(&self) -> &ProposalQueue {
        &self.proposals
    }

    /// MCP definitions advertised by this server, sorted by tool name.
    pub fn mcp_tools(&self) -> Vec<rmcp::model::Tool> {
        self.tool_router.list_all()
    }

    /// Apply one pending proposal after trusted UI collected human approval.
    /// This method is intentionally absent from [`MCP_TOOL_NAMES`].
    pub fn confirm_and_apply(
        &self,
        proposal_id: &str,
        confirmation: ExplicitConfirmation,
        sink: &dyn ConfirmedChangeSink,
    ) -> Result<crate::ProposalView, AgentError> {
        let pending = self
            .proposals
            .list(true)?
            .into_iter()
            .find(|proposal| proposal.proposal_id == proposal_id)
            .ok_or_else(|| AgentError::ProposalNotFound(proposal_id.to_owned()))?;
        let current = self
            .catalog
            .asset(&pending.asset_id)?
            .ok_or_else(|| AgentError::AssetNotFound(pending.asset_id.clone()))?;
        if current.revision != pending.asset_revision {
            return Err(AgentError::StaleAssetRevision {
                proposed: pending.asset_revision,
                current: current.revision,
            });
        }
        self.proposals
            .confirm_and_apply(proposal_id, confirmation, sink)
    }

    #[tool(
        name = "grainfold.library_summary",
        description = "Read the number of assets in the rebuildable Grainfold catalog index.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub fn library_summary(&self) -> Result<Json<LibrarySummaryOutput>, McpError> {
        let asset_count = self.catalog.count().map_err(internal_error)?;
        Ok(Json(LibrarySummaryOutput {
            api_version: TOOL_API_VERSION,
            asset_count,
            index_role: "rebuildable_cache".into(),
        }))
    }

    #[tool(
        name = "grainfold.list_assets",
        description = "Read one stable, sorted page of assets from the Grainfold catalog.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub fn list_assets(
        &self,
        Parameters(params): Parameters<ListAssetsParams>,
    ) -> Result<Json<ListAssetsOutput>, McpError> {
        let limit = params.limit.unwrap_or(50);
        if limit == 0 || limit > MAX_PAGE_SIZE {
            return Err(invalid_params(AgentError::InvalidPageSize));
        }
        let offset = params
            .cursor
            .as_deref()
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(|_| {
                invalid_params(AgentError::InvalidCursor(
                    params.cursor.clone().unwrap_or_default(),
                ))
            })?;
        let assets = self.catalog.all_assets().map_err(internal_error)?;
        if offset > assets.len() {
            return Err(invalid_params(AgentError::InvalidCursor(
                offset.to_string(),
            )));
        }
        let end = offset.saturating_add(limit as usize).min(assets.len());
        let next_cursor = (end < assets.len()).then(|| end.to_string());
        Ok(Json(ListAssetsOutput {
            api_version: TOOL_API_VERSION,
            assets: assets[offset..end].to_vec(),
            next_cursor,
        }))
    }

    #[tool(
        name = "grainfold.read_asset",
        description = "Read one catalog asset and its current opaque revision.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub fn read_asset(
        &self,
        Parameters(params): Parameters<ReadAssetParams>,
    ) -> Result<Json<ReadAssetOutput>, McpError> {
        let asset = self
            .catalog
            .asset(&params.asset_id)
            .map_err(internal_error)?
            .ok_or_else(|| invalid_params(AgentError::AssetNotFound(params.asset_id)))?;
        Ok(Json(ReadAssetOutput {
            api_version: TOOL_API_VERSION,
            asset,
        }))
    }

    #[tool(
        name = "grainfold.list_proposals",
        description = "Read proposals in the local review queue.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub fn list_proposals(
        &self,
        Parameters(params): Parameters<ListProposalsParams>,
    ) -> Result<Json<ListProposalsOutput>, McpError> {
        let proposals = self
            .proposals
            .list(params.include_resolved)
            .map_err(internal_error)?;
        Ok(Json(ListProposalsOutput {
            api_version: TOOL_API_VERSION,
            proposals,
        }))
    }

    #[tool(
        name = "grainfold.propose_change",
        description = "Append a pending metadata or edit suggestion to the local review queue. Human confirmation is required through the trusted application UI.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub fn propose_change(
        &self,
        Parameters(params): Parameters<ProposeChangeParams>,
    ) -> Result<Json<ProposeChangeOutput>, McpError> {
        params.change.validate().map_err(invalid_params)?;
        if params.rationale.trim().is_empty() || params.rationale.len() > 16_384 {
            return Err(invalid_params(AgentError::InvalidProposal(
                "rationale must contain 1 through 16384 bytes".into(),
            )));
        }
        let asset = self
            .catalog
            .asset(&params.asset_id)
            .map_err(internal_error)?
            .ok_or_else(|| invalid_params(AgentError::AssetNotFound(params.asset_id.clone())))?;
        if asset.revision != params.asset_revision {
            return Err(invalid_params(AgentError::StaleAssetRevision {
                proposed: params.asset_revision,
                current: asset.revision,
            }));
        }
        let target = AssetRevision {
            asset_id: params.asset_id,
            revision: params.asset_revision,
        };
        let provenance = params
            .provenance
            .map(|value| value.into_core(target.clone()))
            .transpose()
            .map_err(invalid_params)?;
        let proposal = self
            .proposals
            .enqueue(ChangeProposal {
                proposal_id: String::new(),
                target,
                change: params.change,
                rationale: params.rationale,
                provenance,
                disposition: UserDisposition::PendingReview,
                created_at_unix_ms: unix_time_ms().map_err(internal_error)?,
                confirmation: None,
            })
            .map_err(internal_error)?;
        Ok(Json(ProposeChangeOutput {
            api_version: TOOL_API_VERSION,
            proposal,
            requires_explicit_confirmation: true,
        }))
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "grainfold-agent",
    version = "0.1.0",
    instructions = "Read the Grainfold library and submit review proposals. This MCP server cannot confirm or apply a proposal."
)]
impl ServerHandler for AgentServer {}

fn invalid_params(error: AgentError) -> McpError {
    McpError::invalid_params(error.to_string(), None)
}

fn internal_error(error: AgentError) -> McpError {
    McpError::internal_error(error.to_string(), None)
}

fn unix_time_ms() -> Result<u64, AgentError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .map_err(|_| AgentError::ClockBeforeUnixEpoch)
}
