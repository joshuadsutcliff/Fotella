use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BillingPeriod {
    pub year: u16,
    pub month: u8,
}

impl BillingPeriod {
    pub fn new(year: u16, month: u8) -> Result<Self, BudgetError> {
        if (1..=12).contains(&month) {
            Ok(Self { year, month })
        } else {
            Err(BudgetError::InvalidMonth(month))
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetLimits {
    pub per_request_microusd: Option<u64>,
    pub monthly_microusd: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct BudgetLedger {
    inner: Arc<LedgerInner>,
}

#[derive(Debug)]
struct LedgerInner {
    period: BillingPeriod,
    limits: BudgetLimits,
    state: Mutex<LedgerState>,
}

#[derive(Debug, Default)]
struct LedgerState {
    spent_microusd: u64,
    reserved_microusd: u64,
    active: HashMap<String, u64>,
    completed_requests: u64,
}

impl BudgetLedger {
    pub fn new(period: BillingPeriod, limits: BudgetLimits) -> Self {
        Self {
            inner: Arc::new(LedgerInner {
                period,
                limits,
                state: Mutex::new(LedgerState::default()),
            }),
        }
    }

    /// Reserves estimated cost before a provider sees a request.
    pub fn reserve(
        &self,
        request_id: impl Into<String>,
        estimated_microusd: u64,
    ) -> Result<BudgetReservation, BudgetError> {
        let request_id = request_id.into();
        if let Some(limit) = self.inner.limits.per_request_microusd {
            if estimated_microusd > limit {
                return Err(BudgetError::PerRequestExceeded {
                    requested: estimated_microusd,
                    limit,
                });
            }
        }

        let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.active.contains_key(&request_id) {
            return Err(BudgetError::DuplicateRequest(request_id));
        }
        let projected = state
            .spent_microusd
            .checked_add(state.reserved_microusd)
            .and_then(|amount| amount.checked_add(estimated_microusd))
            .ok_or(BudgetError::AccountingOverflow)?;
        if let Some(limit) = self.inner.limits.monthly_microusd {
            if projected > limit {
                return Err(BudgetError::MonthlyExceeded { projected, limit });
            }
        }
        state.reserved_microusd = state
            .reserved_microusd
            .checked_add(estimated_microusd)
            .ok_or(BudgetError::AccountingOverflow)?;
        state.active.insert(request_id.clone(), estimated_microusd);
        drop(state);

        Ok(BudgetReservation {
            ledger: Arc::clone(&self.inner),
            request_id,
            finalized: false,
        })
    }

    pub fn snapshot(&self) -> BudgetSnapshot {
        let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        BudgetSnapshot {
            period: self.inner.period,
            limits: self.inner.limits,
            spent_microusd: state.spent_microusd,
            reserved_microusd: state.reserved_microusd,
            active_requests: state.active.len() as u64,
            completed_requests: state.completed_requests,
        }
    }
}

#[derive(Debug)]
pub struct BudgetReservation {
    ledger: Arc<LedgerInner>,
    request_id: String,
    finalized: bool,
}

impl BudgetReservation {
    /// Records actual cost. Provider variance is visible as an overrun instead of hidden.
    pub fn settle(mut self, actual_microusd: u64) -> Result<BudgetSettlement, BudgetError> {
        let mut state = self.ledger.state.lock().unwrap_or_else(|p| p.into_inner());
        let estimated_microusd = state
            .active
            .remove(&self.request_id)
            .ok_or_else(|| BudgetError::UnknownRequest(self.request_id.clone()))?;
        state.reserved_microusd -= estimated_microusd;
        state.spent_microusd = state
            .spent_microusd
            .checked_add(actual_microusd)
            .ok_or(BudgetError::AccountingOverflow)?;
        state.completed_requests += 1;

        let settlement = BudgetSettlement {
            request_id: self.request_id.clone(),
            estimated_microusd,
            actual_microusd,
            per_request_overrun_microusd: self
                .ledger
                .limits
                .per_request_microusd
                .map_or(0, |limit| actual_microusd.saturating_sub(limit)),
            monthly_overrun_microusd: self
                .ledger
                .limits
                .monthly_microusd
                .map_or(0, |limit| state.spent_microusd.saturating_sub(limit)),
        };
        self.finalized = true;
        Ok(settlement)
    }

    pub fn cancel(mut self) {
        self.release();
        self.finalized = true;
    }

    fn release(&self) {
        let mut state = self.ledger.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(estimated) = state.active.remove(&self.request_id) {
            state.reserved_microusd -= estimated;
        }
    }
}

impl Drop for BudgetReservation {
    fn drop(&mut self) {
        if !self.finalized {
            self.release();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetSnapshot {
    pub period: BillingPeriod,
    pub limits: BudgetLimits,
    pub spent_microusd: u64,
    pub reserved_microusd: u64,
    pub active_requests: u64,
    pub completed_requests: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetSettlement {
    pub request_id: String,
    pub estimated_microusd: u64,
    pub actual_microusd: u64,
    pub per_request_overrun_microusd: u64,
    pub monthly_overrun_microusd: u64,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum BudgetError {
    #[error("invalid billing month {0}")]
    InvalidMonth(u8),
    #[error("request estimate {requested} microusd exceeds limit {limit}")]
    PerRequestExceeded { requested: u64, limit: u64 },
    #[error("projected monthly use {projected} microusd exceeds limit {limit}")]
    MonthlyExceeded { projected: u64, limit: u64 },
    #[error("request id already has an active reservation: {0}")]
    DuplicateRequest(String),
    #[error("request id has no active reservation: {0}")]
    UnknownRequest(String),
    #[error("budget accounting overflowed u64")]
    AccountingOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservations_enforce_limits_and_expose_actual_usage() {
        let ledger = BudgetLedger::new(
            BillingPeriod::new(2026, 10).unwrap(),
            BudgetLimits {
                per_request_microusd: Some(500),
                monthly_microusd: Some(1_000),
            },
        );
        let first = ledger.reserve("first", 400).unwrap();
        let second = ledger.reserve("second", 500).unwrap();
        assert_eq!(ledger.snapshot().reserved_microusd, 900);
        assert!(matches!(
            ledger.reserve("third", 200),
            Err(BudgetError::MonthlyExceeded { .. })
        ));

        second.cancel();
        let settlement = first.settle(450).unwrap();
        assert_eq!(settlement.actual_microusd, 450);
        assert_eq!(ledger.snapshot().spent_microusd, 450);
        assert_eq!(ledger.snapshot().reserved_microusd, 0);
    }
}
