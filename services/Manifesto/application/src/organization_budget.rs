//! Resource budgets for authorized Manifesto operations.

use async_trait::async_trait;
use manifesto_domain::value_objects::OwnerType;
use rustycog::command::CommandError;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
    /// Resolve this project's current owner using the Manifesto writer.
    Project(Uuid),
    /// An owner already resolved and authorized by the use case.
    Organization(Uuid),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Refusal {
    #[error("Project not found")]
    Missing,
    #[error("Organization rate limit reached")]
    Exhausted(u32),
    #[error("Organization budget unavailable")]
    Unavailable,
}

#[async_trait]
pub trait OrganizationBudget: Send + Sync {
    /// # Errors
    /// Refuses missing projects, exhausted budgets and indeterminate decisions.
    async fn charge(&self, scope: Scope, operation: Operation) -> Result<(), Refusal>;
}

pub type SharedBudget = Arc<dyn OrganizationBudget>;

pub(crate) async fn admit_owner_write(
    budget: Option<&SharedBudget>,
    kind: OwnerType,
    owner: Uuid,
) -> Result<(), Refusal> {
    match kind {
        OwnerType::Personal => Ok(()),
        OwnerType::Organization => {
            budget
                .ok_or(Refusal::Unavailable)?
                .charge(Scope::Organization(owner), Operation::Write)
                .await
        }
    }
}

const LIMITED: &str = "organization_rate_limited";
const UNAVAILABLE: &str = "organization_budget_unavailable";
const MISSING: &str = "organization_budget_owner_missing";

impl From<Refusal> for CommandError {
    fn from(value: Refusal) -> Self {
        // Keep budget failures non-retryable across the command boundary.
        match value {
            Refusal::Exhausted(n) => Self::business(LIMITED, n.clamp(1, 60).to_string()),
            Refusal::Unavailable => Self::business(UNAVAILABLE, "Budget unavailable"),
            Refusal::Missing => Self::business(MISSING, "Project not found"),
        }
    }
}

impl Refusal {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unconfigured_owner_writes_fail_closed_only_for_organizations() {
        let id = Uuid::from_u128(1);
        assert_eq!(
            admit_owner_write(None, OwnerType::Personal, id).await,
            Ok(())
        );
        assert_eq!(
            admit_owner_write(None, OwnerType::Organization, id).await,
            Err(Refusal::Unavailable)
        );
    }
}
