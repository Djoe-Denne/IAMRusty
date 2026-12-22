//! Manifesto organization budget independent of the optional directory integration.

use crate::directory::{project_owner, ProjectOwner};
use async_trait::async_trait;
use manifesto_application::organization_budget::{
    Operation, OrganizationBudget, Refusal, Scope, SharedBudget,
};
use rate_budget::{Budget, Service};
use sea_orm::DatabaseConnection;
use std::sync::Arc;

/// A client can charge only the Manifesto service namespace.
#[derive(Clone)]
pub struct Client(Budget);

impl Client {
    /// # Errors
    /// Rejects missing or invalid shared Redis settings at startup.
    pub fn from_env() -> Result<Self, &'static str> {
        Budget::from_env(Service::Manifesto).map(Self)
    }

    /// Only explicit integration fixtures can construct the isolated client.
    #[cfg(feature = "test-utils")]
    #[must_use]
    pub fn fixture(read_limit: u32, write_limit: u32) -> Self {
        Self(Budget::fixture(
            Service::Manifesto,
            rate_budget::OperationPolicy {
                read_limit,
                write_limit,
                ..Default::default()
            },
        ))
    }

    #[must_use]
    pub fn bind(self, writer: Arc<DatabaseConnection>) -> SharedBudget {
        Arc::new(ManifestoBudget {
            writer,
            budget: self.0,
        })
    }
}

struct ManifestoBudget {
    writer: Arc<DatabaseConnection>,
    budget: Budget,
}

#[async_trait]
impl OrganizationBudget for ManifestoBudget {
    async fn charge(&self, scope: Scope, operation: Operation) -> Result<(), Refusal> {
        let owner = match scope {
            Scope::Organization(id) => id,
            Scope::Project(project) => {
                match project_owner(&self.writer, project)
                    .await
                    .map_err(|_| Refusal::Unavailable)?
                {
                    ProjectOwner::Missing => return Err(Refusal::Missing),
                    ProjectOwner::Personal => return Ok(()),
                    ProjectOwner::Organization { id, .. } => id,
                }
            }
        };
        let operation = match operation {
            Operation::Read => rate_budget::Operation::Read,
            Operation::Write => rate_budget::Operation::Write,
        };
        self.budget
            .organization(owner, operation)
            .await
            .map_err(|error| match error {
                rate_budget::Refusal::Exhausted(n) => Refusal::Exhausted(n),
                rate_budget::Refusal::Unavailable => Refusal::Unavailable,
            })
    }
}
