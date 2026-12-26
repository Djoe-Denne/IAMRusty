//! `OrganizationInvitationRepository` `SeaORM` implementation

use async_trait::async_trait;
use chrono::Utc;
use hive_domain::entity::{InvitationStatus, OrganizationInvitation};
use hive_domain::port::repository::{
    OrganizationInvitationReadRepository, OrganizationInvitationRepository,
    OrganizationInvitationWriteRepository,
};
use rustycog::core::error::DomainError;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
    Order, PaginatorTrait, QueryFilter, QueryOrder, TransactionTrait as _,
};
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{organization_invitations, prelude::OrganizationInvitations};

pub struct OrganizationInvitationMapper;

impl OrganizationInvitationMapper {
    // The existing SQL state machine uses title case; API status labels are lowercase.
    const fn stored_status(status: &InvitationStatus) -> &'static str {
        match status {
            InvitationStatus::Pending => "Pending",
            InvitationStatus::Accepted => "Accepted",
            InvitationStatus::Expired => "Expired",
            InvitationStatus::Cancelled => "Cancelled",
        }
    }

    /// Maps a persisted invitation row to the domain entity.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `model.status` is not a recognized [`InvitationStatus`]
    /// or if `role_permissions` is not valid JSON for the domain type.
    pub fn to_domain(
        model: organization_invitations::Model,
    ) -> Result<OrganizationInvitation, DomainError> {
        let status = match model.status.as_str() {
            "Pending" => InvitationStatus::Pending,
            "Accepted" => InvitationStatus::Accepted,
            "Expired" => InvitationStatus::Expired,
            "Cancelled" => InvitationStatus::Cancelled,
            _ => {
                return Err(DomainError::invalid_input(&format!(
                    "Invalid invitation status: {}",
                    model.status
                )))
            }
        };

        Ok(OrganizationInvitation {
            id: model.id,
            organization_id: model.organization_id,
            organization_name: None,
            aggregate_id: model.aggregate_id,
            role_permissions: serde_json::from_value(model.role_permissions).map_err(|e| {
                DomainError::invalid_input(&format!("Invalid role permissions: {e}"))
            })?,
            invited_by_user_id: model.invited_by_user_id,
            token_digest: model.token_digest,
            status,
            expires_at: model.expires_at,
            accepted_at: model.accepted_at,
            message: model.message,
            created_at: model.created_at,
        })
    }

    /// Builds a `SeaORM` active model from a domain invitation.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `invitation.role_permissions` cannot be serialized to JSON.
    pub fn to_active_model(
        invitation: &OrganizationInvitation,
    ) -> Result<organization_invitations::ActiveModel, DomainError> {
        let status_str = Self::stored_status(&invitation.status);
        let role_permissions = serde_json::to_value(&invitation.role_permissions)
            .map_err(|error| DomainError::internal_error(&error.to_string()))?;

        Ok(organization_invitations::ActiveModel {
            id: ActiveValue::Set(invitation.id),
            organization_id: ActiveValue::Set(invitation.organization_id),
            aggregate_id: ActiveValue::Set(invitation.aggregate_id.clone()),
            role_permissions: ActiveValue::Set(role_permissions),
            invited_by_user_id: ActiveValue::Set(invitation.invited_by_user_id),
            token_digest: ActiveValue::Set(invitation.token_digest.clone()),
            status: ActiveValue::Set(status_str.to_string()),
            expires_at: ActiveValue::Set(invitation.expires_at),
            accepted_at: ActiveValue::Set(invitation.accepted_at),
            message: ActiveValue::Set(invitation.message.clone()),
            created_at: ActiveValue::Set(invitation.created_at),
        })
    }
}

/// Read repository
#[derive(Clone)]
pub struct OrganizationInvitationReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl OrganizationInvitationReadRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    async fn find_by_token_scoped(
        &self,
        token: &str,
    ) -> Result<Option<OrganizationInvitation>, DomainError> {
        debug!("Finding organization invitation by token");
        let digest = OrganizationInvitation::digest(token);
        let txn = self
            .db
            .begin()
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        let invitation = async {
            tenant_vault::set_rls_setting(&txn, "app.current_invitation_token_digest", &digest)
                .await
                .map_err(|_| {
                    DomainError::internal_error("Failed to install invitation RLS scope")
                })?;
            OrganizationInvitations::find()
                .filter(organization_invitations::Column::TokenDigest.eq(digest))
                .one(&txn)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))
        }
        .await;
        let invitation = super::organization_repository::finish_plain_txn(txn, invitation).await?;

        match invitation {
            Some(model) => Ok(Some(OrganizationInvitationMapper::to_domain(model)?)),
            None => Ok(None),
        }
    }

    async fn find_by_organization_scoped(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        debug!(
            "Finding organization invitations by organization: {}",
            organization_id
        );
        if organization_id.is_nil() {
            return Ok(Vec::new());
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let invitations = OrganizationInvitations::find()
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
            .order_by(organization_invitations::Column::CreatedAt, Order::Desc)
            .all(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let invitations =
            super::organization_repository::finish_org_txn(scoped, invitations).await?;

        let mut result = Vec::new();
        for model in invitations {
            result.push(OrganizationInvitationMapper::to_domain(model)?);
        }
        Ok(result)
    }

    async fn find_by_org_target_status_scoped(
        &self,
        organization_id: &Uuid,
        aggregate_id: &str,
        status: &InvitationStatus,
    ) -> Result<Option<OrganizationInvitation>, DomainError> {
        debug!(%organization_id, ?status, "Finding invitation by organization and target");
        if organization_id.is_nil() {
            return Ok(None);
        }

        let mut query = OrganizationInvitations::find()
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
            .filter(organization_invitations::Column::AggregateId.eq(aggregate_id))
            .filter(
                organization_invitations::Column::Status
                    .eq(OrganizationInvitationMapper::stored_status(status)),
            );
        if matches!(status, InvitationStatus::Pending) {
            query = query
                .filter(organization_invitations::Column::ExpiresAt.gt(Utc::now()))
                .order_by(organization_invitations::Column::CreatedAt, Order::Desc);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let invitation = query
            .one(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let invitation = super::organization_repository::finish_org_txn(scoped, invitation).await?;

        match invitation {
            Some(model) => Ok(Some(OrganizationInvitationMapper::to_domain(model)?)),
            None => Ok(None),
        }
    }

    async fn count_by_organization_scoped(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        debug!("Counting invitations in organization: {}", organization_id);
        if organization_id.is_nil() {
            return Ok(0);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let count = OrganizationInvitations::find()
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
            .count(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = super::organization_repository::finish_org_txn(scoped, count).await?;

        i64::try_from(count).map_err(|e| DomainError::internal_error(&e.to_string()))
    }

    async fn count_pending_by_organization_scoped(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        debug!(
            "Counting pending invitations in organization: {}",
            organization_id
        );
        if organization_id.is_nil() {
            return Ok(0);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let count = OrganizationInvitations::find()
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
            .filter(organization_invitations::Column::Status.eq("Pending"))
            .count(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = super::organization_repository::finish_org_txn(scoped, count).await?;

        i64::try_from(count).map_err(|e| DomainError::internal_error(&e.to_string()))
    }
}

#[async_trait]
impl OrganizationInvitationReadRepository for OrganizationInvitationReadRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<OrganizationInvitation>, DomainError> {
        debug!("Finding organization invitation by ID: {}", id);

        let invitation = OrganizationInvitations::find_by_id(*id)
            .one(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        match invitation {
            Some(model) => Ok(Some(OrganizationInvitationMapper::to_domain(model)?)),
            None => Ok(None),
        }
    }

    async fn find_by_token(
        &self,
        token: &str,
    ) -> Result<Option<OrganizationInvitation>, DomainError> {
        self.find_by_token_scoped(token).await
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        self.find_by_organization_scoped(organization_id).await
    }

    async fn find_by_aggregate_id(
        &self,
        aggregate_id: &str,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        debug!("Finding organization invitations by target");

        let invitations = OrganizationInvitations::find()
            .filter(organization_invitations::Column::AggregateId.eq(aggregate_id))
            .order_by(organization_invitations::Column::CreatedAt, Order::Desc)
            .all(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        let mut result = Vec::new();
        for model in invitations {
            result.push(OrganizationInvitationMapper::to_domain(model)?);
        }
        Ok(result)
    }

    async fn find_by_organization_and_aggregate_id_status(
        &self,
        organization_id: &Uuid,
        aggregate_id: &str,
        status: &InvitationStatus,
    ) -> Result<Option<OrganizationInvitation>, DomainError> {
        self.find_by_org_target_status_scoped(organization_id, aggregate_id, status)
            .await
    }

    async fn find_by_status(
        &self,
        status: &InvitationStatus,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        debug!("Finding organization invitations by status: {:?}", status);

        let status_str = OrganizationInvitationMapper::stored_status(status);

        let invitations = OrganizationInvitations::find()
            .filter(organization_invitations::Column::Status.eq(status_str))
            .order_by(organization_invitations::Column::CreatedAt, Order::Desc)
            .all(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        let mut result = Vec::new();
        for model in invitations {
            result.push(OrganizationInvitationMapper::to_domain(model)?);
        }
        Ok(result)
    }

    async fn find_expired(&self) -> Result<Vec<OrganizationInvitation>, DomainError> {
        debug!("Finding expired organization invitations");

        let now = Utc::now();
        let invitations = OrganizationInvitations::find()
            .filter(organization_invitations::Column::Status.eq("Pending"))
            .filter(organization_invitations::Column::ExpiresAt.lt(now))
            .all(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        let mut result = Vec::new();
        for model in invitations {
            result.push(OrganizationInvitationMapper::to_domain(model)?);
        }
        Ok(result)
    }

    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError> {
        self.count_by_organization_scoped(organization_id).await
    }

    async fn count_pending_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        self.count_pending_by_organization_scoped(organization_id)
            .await
    }
}

/// Write repository
#[derive(Clone)]
pub struct OrganizationInvitationWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl OrganizationInvitationWriteRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Inserts or updates an invitation on `db`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the save fails, `status` is not a recognized [`InvitationStatus`],
    /// or `role_permissions` is not valid JSON for the domain type.
    pub async fn save_with_connection<C>(
        db: &C,
        invitation: &OrganizationInvitation,
    ) -> Result<OrganizationInvitation, DomainError>
    where
        C: ConnectionTrait,
    {
        let exists = OrganizationInvitations::find_by_id(invitation.id)
            .one(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?
            .is_some();

        let active_model = OrganizationInvitationMapper::to_active_model(invitation)?;
        if exists {
            let result = active_model
                .save(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;
            let saved_model = super::model_after_persist(result)?;
            return OrganizationInvitationMapper::to_domain(saved_model);
        }

        let inserted = active_model
            .insert(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        OrganizationInvitationMapper::to_domain(inserted)
    }
    async fn save_scoped(
        &self,
        invitation: &OrganizationInvitation,
    ) -> Result<OrganizationInvitation, DomainError> {
        debug!("Saving organization invitation with ID: {}", invitation.id);
        let scoped = super::organization_repository::begin_org_read_txn(
            self.db.as_ref(),
            invitation.organization_id,
        )
        .await?;
        let saved = Self::save_with_connection(scoped.transaction(), invitation).await;
        super::organization_repository::finish_org_txn(scoped, saved).await
    }

    async fn cancel_pending_scoped(
        &self,
        organization_id: &Uuid,
        id: &Uuid,
    ) -> Result<bool, DomainError> {
        use sea_orm::sea_query::Expr;

        if organization_id.is_nil() {
            return Ok(false);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let result = OrganizationInvitations::update_many()
            .col_expr(
                organization_invitations::Column::Status,
                Expr::value("Cancelled"),
            )
            .filter(organization_invitations::Column::Id.eq(*id))
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
            .filter(organization_invitations::Column::Status.eq("Pending"))
            .exec(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let result = super::organization_repository::finish_org_txn(scoped, result).await?;
        Ok(result.rows_affected == 1)
    }
}

#[async_trait]
impl OrganizationInvitationWriteRepository for OrganizationInvitationWriteRepositoryImpl {
    async fn save(
        &self,
        invitation: &OrganizationInvitation,
    ) -> Result<OrganizationInvitation, DomainError> {
        self.save_scoped(invitation).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        debug!("Deleting organization invitation by ID: {}", id);

        let result = OrganizationInvitations::delete_by_id(*id)
            .exec(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        if result.rows_affected == 0 {
            return Err(DomainError::entity_not_found(
                "OrganizationInvitation",
                &id.to_string(),
            ));
        }

        Ok(())
    }

    async fn cancel_pending(&self, organization_id: &Uuid, id: &Uuid) -> Result<bool, DomainError> {
        self.cancel_pending_scoped(organization_id, id).await
    }
}

/// Combined delegator
#[derive(Clone)]
pub struct OrganizationInvitationRepositoryImpl {
    read_repo: Arc<dyn OrganizationInvitationReadRepository>,
    write_repo: Arc<dyn OrganizationInvitationWriteRepository>,
}

impl OrganizationInvitationRepositoryImpl {
    pub fn new(
        read_repo: Arc<dyn OrganizationInvitationReadRepository>,
        write_repo: Arc<dyn OrganizationInvitationWriteRepository>,
    ) -> Self {
        Self {
            read_repo,
            write_repo,
        }
    }
}

#[async_trait]
impl OrganizationInvitationReadRepository for OrganizationInvitationRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<OrganizationInvitation>, DomainError> {
        self.read_repo.find_by_id(id).await
    }

    async fn find_by_token(
        &self,
        token: &str,
    ) -> Result<Option<OrganizationInvitation>, DomainError> {
        self.read_repo.find_by_token(token).await
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        self.read_repo.find_by_organization(organization_id).await
    }

    async fn find_by_aggregate_id(
        &self,
        aggregate_id: &str,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        self.read_repo.find_by_aggregate_id(aggregate_id).await
    }

    async fn find_by_organization_and_aggregate_id_status(
        &self,
        organization_id: &Uuid,
        aggregate_id: &str,
        status: &InvitationStatus,
    ) -> Result<Option<OrganizationInvitation>, DomainError> {
        self.read_repo
            .find_by_organization_and_aggregate_id_status(organization_id, aggregate_id, status)
            .await
    }

    async fn find_by_status(
        &self,
        status: &InvitationStatus,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        self.read_repo.find_by_status(status).await
    }

    async fn find_expired(&self) -> Result<Vec<OrganizationInvitation>, DomainError> {
        self.read_repo.find_expired().await
    }

    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError> {
        self.read_repo.count_by_organization(organization_id).await
    }

    async fn count_pending_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        self.read_repo
            .count_pending_by_organization(organization_id)
            .await
    }
}

#[async_trait]
impl OrganizationInvitationWriteRepository for OrganizationInvitationRepositoryImpl {
    async fn save(
        &self,
        invitation: &OrganizationInvitation,
    ) -> Result<OrganizationInvitation, DomainError> {
        self.write_repo.save(invitation).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        self.write_repo.delete_by_id(id).await
    }

    async fn cancel_pending(&self, organization_id: &Uuid, id: &Uuid) -> Result<bool, DomainError> {
        self.write_repo.cancel_pending(organization_id, id).await
    }
}

impl OrganizationInvitationRepository for OrganizationInvitationRepositoryImpl {}

#[cfg(test)]
mod scoped_rls_tests {
    use super::{
        organization_invitations, OrganizationInvitationReadRepositoryImpl,
        OrganizationInvitationWriteRepositoryImpl,
    };
    use chrono::{Duration, Utc};
    use hive_domain::entity::{InvitationStatus, OrganizationInvitation};
    use hive_domain::port::repository::{
        OrganizationInvitationReadRepository, OrganizationInvitationWriteRepository,
    };
    use sea_orm::{DbBackend, MockDatabase, MockExecResult};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    fn tenant_row(org: Uuid) -> Vec<BTreeMap<String, sea_orm::Value>> {
        vec![BTreeMap::from([(
            "tenant_scope".to_owned(),
            sea_orm::Value::from(org.to_string()),
        )])]
    }

    #[tokio::test]
    async fn invitation_repos_scope_token_and_org_queries() -> Result<(), Box<dyn std::error::Error>>
    {
        let org = Uuid::new_v4();
        let inv_id = Uuid::new_v4();
        let inviter = Uuid::new_v4();
        let token = "raw-invite-token";
        let digest = OrganizationInvitation::digest(token);
        let now = Utc::now();
        let inv_row = organization_invitations::Model {
            id: inv_id,
            organization_id: org,
            aggregate_id: "user@example.test".into(),
            role_permissions: serde_json::json!([]),
            token_digest: digest.clone(),
            status: "Pending".into(),
            invited_by_user_id: inviter,
            expires_at: now + Duration::hours(1),
            accepted_at: None,
            created_at: now,
            message: None,
        };
        let cnt = vec![BTreeMap::from([(
            "num_items".to_owned(),
            sea_orm::Value::from(1_i64),
        )])];
        let read_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(digest),
            )])]])
            .append_query_results([vec![inv_row.clone()]])
            .append_query_results([tenant_row(org)])
            .append_query_results([vec![inv_row.clone()]])
            .append_query_results([tenant_row(org)])
            .append_query_results([vec![inv_row.clone()]])
            .append_query_results([tenant_row(org)])
            .append_query_results([cnt.clone()])
            .append_query_results([tenant_row(org)])
            .append_query_results([cnt])
            .into_connection();
        let r = OrganizationInvitationReadRepositoryImpl::new(Arc::new(read_db));
        assert_eq!(r.find_by_token(token).await?.map(|i| i.id), Some(inv_id));
        assert!(matches!(
            r.find_by_organization(&Uuid::nil()).await?.as_slice(),
            []
        ));
        assert_eq!(r.find_by_organization(&org).await?.len(), 1);
        assert!(r
            .find_by_organization_and_aggregate_id_status(
                &Uuid::nil(),
                "a@b.test",
                &InvitationStatus::Pending
            )
            .await?
            .is_none());
        assert_eq!(
            r.find_by_organization_and_aggregate_id_status(
                &org,
                "user@example.test",
                &InvitationStatus::Pending
            )
            .await?
            .map(|i| i.id),
            Some(inv_id)
        );
        assert_eq!(r.count_by_organization(&Uuid::nil()).await?, 0);
        assert_eq!(r.count_by_organization(&org).await?, 1);
        assert_eq!(r.count_pending_by_organization(&Uuid::nil()).await?, 0);
        assert_eq!(r.count_pending_by_organization(&org).await?, 1);

        let domain = super::OrganizationInvitationMapper::to_domain(inv_row.clone())?;
        let write_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([tenant_row(org)])
            .append_query_results([Vec::<organization_invitations::Model>::new()])
            .append_query_results([vec![inv_row]])
            .append_query_results([tenant_row(org)])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .into_connection();
        let w = OrganizationInvitationWriteRepositoryImpl::new(Arc::new(write_db));
        assert_eq!(w.save(&domain).await?.id, inv_id);
        assert!(!w.cancel_pending(&Uuid::nil(), &inv_id).await?);
        assert!(w.cancel_pending(&org, &inv_id).await?);
        Ok(())
    }
}
