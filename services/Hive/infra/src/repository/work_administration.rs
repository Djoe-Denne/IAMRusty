mod enrollment;
pub(crate) use enrollment::lock_grant;

use super::organization_repository::{OrganizationMapper, OrganizationWriteRepositoryImpl};
use async_trait::async_trait;
use hive_domain::{port::repository::WorkAdministrationRepository, Organization};
use rustycog::{core::error::DomainError, permission::PrincipalRef};
use sea_orm::{
    ActiveModelTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    Statement,
};
use std::sync::Arc;
use uuid::Uuid;

pub struct WriterAdministration(pub Arc<DatabaseConnection>);

impl OrganizationWriteRepositoryImpl {
    /// Only the creation transaction can establish local-only provenance.
    /// A duplicate ID must fail rather than adopting an existing organization.
    pub(crate) async fn insert_new_local(
        tx: &DatabaseTransaction,
        organization: &Organization,
    ) -> Result<Organization, DomainError> {
        let inserted = OrganizationMapper::to_active_model(organization)
            .insert(tx)
            .await
            .map_err(|e| {
                if matches!(
                    e.sql_err(),
                    Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
                ) && e.to_string().contains("slug")
                {
                    DomainError::resource_already_exists(
                        "Organization",
                        &format!("slug={}", organization.slug),
                    )
                } else {
                    DomainError::internal_error(&e.to_string())
                }
            })?;
        // This column is deliberately absent from the editable organization model.
        let result = tx
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE organizations SET directory_managed=false
             WHERE id=$1 AND directory_managed IS NULL",
                [inserted.id.into()],
            ))
            .await
            .map_err(|_| DomainError::internal_error("Unable to record directory authority"))?;
        if result.rows_affected() != 1 {
            return Err(DomainError::internal_error(
                "Missing initial directory authority",
            ));
        }
        Ok(OrganizationMapper::to_domain(inserted))
    }
}

#[async_trait]
impl WorkAdministrationRepository for WriterAdministration {
    async fn local_admin(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
    ) -> Result<bool, DomainError> {
        if organization.is_nil() {
            return Ok(false);
        }
        // A single scoped transaction reads one writer snapshot under FORCE RLS,
        // after the network permission check.
        let scoped =
            super::organization_repository::begin_org_read_txn(self.0.as_ref(), organization)
                .await?;
        let row = scoped
            .transaction()
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1
             FROM organizations a
             JOIN organization_members m ON m.organization_id=a.id
             JOIN organization_member_role_permissions g ON g.member_id=m.id
             JOIN role_permissions p ON p.id=g.role_permission_id AND p.organization_id=a.id
             WHERE a.id=$1 AND a.directory_managed IS FALSE
               AND m.issuer=$2 AND m.user_id=$3 AND m.status='active'
               AND p.resource_id='organization' AND p.permission_id IN ('owner','admin')
             LIMIT 1",
                [
                    organization.into(),
                    actor.issuer.clone().into(),
                    actor.subject.into(),
                ],
            ))
            .await
            .map_err(|_| DomainError::internal_error("Work administration writer unavailable"));
        match row {
            Ok(found) => {
                scoped.commit().await.map_err(|_| {
                    DomainError::internal_error("Work administration writer commit unavailable")
                })?;
                Ok(found.is_some())
            }
            Err(err) => {
                let _ = scoped.rollback().await;
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod scoped_rls_tests {
    use super::{OrganizationWriteRepositoryImpl, WriterAdministration};
    use hive_domain::port::repository::WorkAdministrationRepository;
    use hive_domain::Organization;
    use rustycog::core::error::DomainError;
    use rustycog::permission::PrincipalRef;
    use sea_orm::{DbBackend, DbErr, MockDatabase, MockExecResult, TransactionTrait as _};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn local_admin_and_enrollment_txn_enforce_rls() -> Result<(), Box<dyn std::error::Error>>
    {
        let org_id = Uuid::new_v4();
        let actor = PrincipalRef::new("https://iam.test", Uuid::new_v4())?;
        let tenant = vec![BTreeMap::from([(
            "tenant_scope".to_owned(),
            sea_orm::Value::from(org_id.to_string()),
        )])];
        let admin_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([tenant.clone()])
            .append_query_results([vec![BTreeMap::from([(
                "1".to_owned(),
                sea_orm::Value::from(1_i32),
            )])]])
            .append_query_results([tenant])
            .append_query_errors([DbErr::Custom("db down".into())])
            .into_connection();
        let writer = WriterAdministration(Arc::new(admin_db));
        assert!(!writer.local_admin(Uuid::nil(), &actor).await?);
        assert!(writer.local_admin(org_id, &actor).await?);
        assert!(writer.local_admin(org_id, &actor).await.is_err());

        let enrollment_db = MockDatabase::new(DbBackend::Postgres)
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 0,
            }])
            .append_query_results([vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(org_id.to_string()),
            )])]])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 0,
            }])
            .append_query_results([Vec::<BTreeMap<String, sea_orm::Value>>::new()])
            .into_connection();
        let enrollment_writer = WriterAdministration(Arc::new(enrollment_db));
        assert!(enrollment_writer
            .enrollment_transaction(Uuid::nil())
            .await
            .is_err());
        let ok_tx = enrollment_writer
            .enrollment_transaction(org_id)
            .await
            .unwrap();
        ok_tx.rollback().await?;
        assert!(enrollment_writer
            .enrollment_transaction(org_id)
            .await
            .is_err());
        Ok(())
    }

    #[tokio::test]
    async fn insert_new_local_handles_success_and_errors() -> Result<(), Box<dyn std::error::Error>>
    {
        let org = Organization::new("Acme".into(), "acme-dup".into(), None, Uuid::new_v4())?;
        let now = chrono::Utc::now();
        let org_row = super::super::entity::organizations::Model {
            id: org.id,
            name: org.name.clone(),
            slug: org.slug.clone(),
            description: None,
            avatar_url: None,
            owner_user_id: org.owner_user_id,
            owner_issuer: None,
            settings: serde_json::json!({}),
            signing_profile_id: None,
            signing_status: None,
            archived_at: None,
            archived_by_user_id: None,
            archived_by_issuer: None,
            owner_erased: false,
            created_at: now,
            updated_at: now,
        };
        let err_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![org_row.clone()]])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_results([vec![org_row]])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 0,
            }])
            .append_query_errors([DbErr::Custom(
                "duplicate key value violates unique constraint organizations_slug_key".into(),
            )])
            .append_query_errors([DbErr::Custom("connection lost".into())])
            .into_connection();
        let tx = err_db.begin().await?;
        assert_eq!(
            OrganizationWriteRepositoryImpl::insert_new_local(&tx, &org)
                .await?
                .id,
            org.id
        );
        assert!(OrganizationWriteRepositoryImpl::insert_new_local(&tx, &org)
            .await
            .is_err());
        assert!(OrganizationWriteRepositoryImpl::insert_new_local(&tx, &org)
            .await
            .is_err());
        assert!(matches!(
            OrganizationWriteRepositoryImpl::insert_new_local(&tx, &org).await,
            Err(DomainError::Internal { .. })
        ));
        tx.rollback().await?;
        Ok(())
    }
}
