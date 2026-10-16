//! Read-only MCP access to a Grainfold catalog and a review-only proposal queue.
//!
//! The MCP boundary deliberately has no confirmation or execution tool. An MCP
//! client can read the rebuildable catalog index and append a pending proposal.
//! A trusted application host must collect a human confirmation out of band,
//! construct [`ExplicitConfirmation`], and call [`AgentServer::confirm_and_apply`]
//! with a [`ConfirmedChangeSink`]. This keeps an agent from approving its own
//! work, even if it calls every tool the server advertises.

mod catalog;
mod model;
mod proposal;
mod server;

pub use catalog::CatalogReadModel;
pub use model::*;
pub use proposal::{ConfirmedChangeSink, ExplicitConfirmation, ProposalQueue};
pub use server::{AgentServer, MCP_TOOL_NAMES, TOOL_API_VERSION};
