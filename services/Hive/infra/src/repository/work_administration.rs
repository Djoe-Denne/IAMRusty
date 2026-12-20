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
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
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
        // A single statement reads one writer snapshot, after the network
        // permission check. Neither a role label nor a project grant qualifies.
        let row = self
            .0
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
            .map_err(|_| DomainError::internal_error("Work administration writer unavailable"))?;
        Ok(row.is_some())
    }
}
