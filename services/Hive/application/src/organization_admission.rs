//! Organization admission after Hive's permission decision, before business work.

use async_trait::async_trait;
use rustycog::command::CommandError;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Refusal {
    #[error("Organization not found")]
    Missing,
    #[error("Organization rate limit reached")]
    Exhausted(u32),
    #[error("Organization admission unavailable")]
    Unavailable,
}

/// A request has one resource owner. The service adapter checks the writer
/// and spends only this organization's budget. No principal or IP is accepted.
#[async_trait]
pub trait OrganizationBudget: Send + Sync {
    /// # Errors
    /// Refuses missing owners, exhausted budgets and unknown decisions.
    async fn charge(&self, organization: Uuid, operation: Operation) -> Result<(), Refusal>;
}

pub type SharedBudget = Arc<dyn OrganizationBudget>;

const LIMITED: &str = "organization_rate_limited";
const UNAVAILABLE: &str = "organization_budget_unavailable";
const MISSING: &str = "organization_budget_owner_missing";

impl From<Refusal> for CommandError {
    fn from(value: Refusal) -> Self {
        // A refusal is final for this command. Never retry a possibly committed debit.
        match value {
            Refusal::Exhausted(n) => Self::business(LIMITED, n.clamp(1, 60).to_string()),
            Refusal::Unavailable => Self::business(UNAVAILABLE, "Admission unavailable"),
            Refusal::Missing => Self::business(MISSING, "Organization not found"),
        }
    }
}

impl Refusal {
    /// Recover only a bounded delay from the internal command envelope.
    #[must_use]
    pub fn from_command(error: &CommandError) -> Option<Self> {
        let CommandError::Business { code, message } = error else {
            return None;
        };
        match code.as_str() {
            LIMITED => Some(message.parse::<u32>().map_or(Self::Unavailable, |delay| {
                Self::Exhausted(delay.clamp(1, 60))
            })),
            UNAVAILABLE => Some(Self::Unavailable),
            MISSING => Some(Self::Missing),
            _ => None,
        }
    }
}
