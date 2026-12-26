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

async fn verify_organization_exists(
    writer: &DatabaseConnection,
    organization: Uuid,
) -> Result<Uuid, Refusal> {
    if organization.is_nil() {
        return Err(Refusal::Missing);
    }
    let scoped =
        crate::repository::organization_repository::begin_org_read_txn(writer, organization)
            .await
            .map_err(|_| Refusal::Unavailable)?;
    let row = scoped
        .transaction()
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM organizations WHERE id=$1",
            [organization.into()],
        ))
        .await
        .map_err(|_| Refusal::Unavailable);
    let row = match row {
        Ok(Some(row)) => {
            scoped.commit().await.map_err(|_| Refusal::Unavailable)?;
            row
        }
        Ok(None) => {
            let _ = scoped.commit().await;
            return Err(Refusal::Missing);
        }
        Err(err) => {
            let _ = scoped.rollback().await;
            return Err(err);
        }
    };
    let id: Uuid = row.try_get("", "id").map_err(|_| Refusal::Unavailable)?;
    if id != organization || id.is_nil() {
        return Err(Refusal::Unavailable);
    }
    Ok(id)
}

#[async_trait]
impl OrganizationBudget for HiveBudget {
    async fn charge(&self, organization: Uuid, operation: Operation) -> Result<(), Refusal> {
        // A grant can outlive a row. A completed scoped read holds no SQL lock
        // or pooled connection while the Redis decision is pending.
        let id = verify_organization_exists(self.writer.as_ref(), organization).await?;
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

#[cfg(test)]
mod scoped_rls_tests {
    use super::verify_organization_exists;
    use hive_application::organization_admission::Refusal;
    use sea_orm::{DbBackend, DbErr, MockDatabase};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[tokio::test]
    async fn verify_organization_exists_uses_scoped_org_read_and_fails_closed() {
        let org = Uuid::new_v4();
        let tenant = vec![BTreeMap::from([(
            "tenant_scope".to_owned(),
            sea_orm::Value::from(org.to_string()),
        )])];
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([tenant.clone()])
            .append_query_results([Vec::<BTreeMap<String, sea_orm::Value>>::new()])
            .append_query_results([tenant.clone()])
            .append_query_errors([DbErr::Custom("db down".into())])
            .append_query_results([tenant])
            .append_query_results([vec![BTreeMap::from([(
                "id".to_owned(),
                sea_orm::Value::from(org),
            )])]])
            .into_connection();
        assert_eq!(
            verify_organization_exists(&db, Uuid::nil()).await,
            Err(Refusal::Missing)
        );
        assert_eq!(
            verify_organization_exists(&db, org).await,
            Err(Refusal::Missing)
        );
        assert_eq!(
            verify_organization_exists(&db, org).await,
            Err(Refusal::Unavailable)
        );
        assert_eq!(verify_organization_exists(&db, org).await, Ok(org));
    }
}
