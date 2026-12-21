//! Confirm a single authorized Hive organization on the writer before charging it.

use async_trait::async_trait;
use hive_application::organization_admission::{
    Operation, OrganizationBudget, Refusal, SharedBudget,
};
use rate_admission::{Admission, Service};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use std::sync::Arc;
use uuid::Uuid;

/// Bound to the Hive Redis ACL and key domain.
#[derive(Clone)]
pub struct Client(Admission);

impl Client {
    /// # Errors
    /// Rejects missing or invalid shared Redis settings at startup.
    pub fn from_env() -> Result<Self, &'static str> {
        Admission::from_env(Service::Hive).map(Self)
    }

    /// Only explicit integration fixtures can construct the isolated client.
    #[cfg(feature = "test-utils")]
    #[must_use]
    pub fn fixture(read_limit: u32, write_limit: u32) -> Self {
        Self(Admission::fixture(
            Service::Hive,
            rate_admission::OperationPolicy {
                read_limit,
                write_limit,
                ..Default::default()
            },
        ))
    }

    #[must_use]
    pub fn bind(self, writer: Arc<DatabaseConnection>) -> SharedBudget {
        Arc::new(HiveBudget {
            writer,
            admission: self.0,
        })
    }
}

struct HiveBudget {
    writer: Arc<DatabaseConnection>,
    admission: Admission,
}

#[async_trait]
impl OrganizationBudget for HiveBudget {
    async fn charge(&self, organization: Uuid, operation: Operation) -> Result<(), Refusal> {
        // A grant can outlive a row. A completed autocommit lookup holds no
        // SQL lock or pooled connection while the Redis decision is pending.
        let row = self
            .writer
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id FROM organizations WHERE id=$1",
                [organization.into()],
            ))
            .await
            .map_err(|_| Refusal::Unavailable)?
            .ok_or(Refusal::Missing)?;
        let id: Uuid = row.try_get("", "id").map_err(|_| Refusal::Unavailable)?;
        if id != organization || id.is_nil() {
            return Err(Refusal::Unavailable);
        }
        let operation = match operation {
            Operation::Read => rate_admission::Operation::Read,
            Operation::Write => rate_admission::Operation::Write,
        };
        self.admission
            .organization(id, operation)
            .await
            .map_err(|error| match error {
                rate_admission::Refusal::Exhausted(n) => Refusal::Exhausted(n),
                rate_admission::Refusal::Unavailable => Refusal::Unavailable,
            })
    }
}
