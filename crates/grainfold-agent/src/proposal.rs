use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use grainfold_ai_core::UserDisposition;

use crate::{AgentError, ChangeProposal, ConfirmationRecord, ProposalStatus, ProposalView};

/// Confirmation collected by trusted application UI, outside the MCP surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplicitConfirmation {
    confirmed_by: String,
    confirmed_at_unix_ms: u64,
}

impl ExplicitConfirmation {
    pub fn new(
        confirmed_by: impl Into<String>,
        confirmed_at_unix_ms: u64,
    ) -> Result<Self, AgentError> {
        let confirmed_by = confirmed_by.into();
        if confirmed_by.trim().is_empty() {
            return Err(AgentError::InvalidConfirmation(
                "the confirming user identity is required".into(),
            ));
        }
        Ok(Self {
            confirmed_by,
            confirmed_at_unix_ms,
        })
    }

    fn into_record(self) -> ConfirmationRecord {
        ConfirmationRecord {
            confirmed_by: self.confirmed_by,
            confirmed_at_unix_ms: self.confirmed_at_unix_ms,
        }
    }
}

/// Host-owned mutation boundary. MCP tools never receive a sink reference.
pub trait ConfirmedChangeSink: Send + Sync {
    fn apply_confirmed(&self, proposal: &ChangeProposal) -> Result<(), String>;
}

#[derive(Clone, Default)]
pub struct ProposalQueue {
    inner: Arc<Mutex<QueueState>>,
}

#[derive(Default)]
struct QueueState {
    next_id: u64,
    proposals: BTreeMap<String, ChangeProposal>,
}

impl ProposalQueue {
    pub fn enqueue(&self, mut proposal: ChangeProposal) -> Result<ProposalView, AgentError> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| AgentError::ProposalLockPoisoned)?;
        state.next_id = state.next_id.saturating_add(1);
        proposal.proposal_id = format!("proposal-{:016x}", state.next_id);
        let view = ProposalView::from(&proposal);
        state
            .proposals
            .insert(proposal.proposal_id.clone(), proposal);
        Ok(view)
    }

    pub fn list(&self, include_resolved: bool) -> Result<Vec<ProposalView>, AgentError> {
        let state = self
            .inner
            .lock()
            .map_err(|_| AgentError::ProposalLockPoisoned)?;
        Ok(state
            .proposals
            .values()
            .filter(|proposal| {
                include_resolved
                    || ProposalStatus::from(&proposal.disposition) == ProposalStatus::PendingReview
            })
            .map(ProposalView::from)
            .collect())
    }

    pub(crate) fn confirm_and_apply(
        &self,
        proposal_id: &str,
        confirmation: ExplicitConfirmation,
        sink: &dyn ConfirmedChangeSink,
    ) -> Result<ProposalView, AgentError> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| AgentError::ProposalLockPoisoned)?;
        let proposal = state
            .proposals
            .get_mut(proposal_id)
            .ok_or_else(|| AgentError::ProposalNotFound(proposal_id.to_owned()))?;
        if proposal.disposition != UserDisposition::PendingReview {
            return Err(AgentError::ProposalNotPending(proposal_id.to_owned()));
        }

        // The sink receives a clone carrying the explicit confirmation. The
        // stored proposal remains pending if the host-owned sink rejects the
        // change. Holding the queue lock prevents a concurrent double
        // confirmation from applying the same proposal twice.
        let mut confirmed = proposal.clone();
        confirmed.disposition = UserDisposition::Accepted;
        confirmed.confirmation = Some(confirmation.into_record());
        sink.apply_confirmed(&confirmed)
            .map_err(AgentError::ApplyFailed)?;
        *proposal = confirmed;
        Ok(ProposalView::from(&*proposal))
    }
}
