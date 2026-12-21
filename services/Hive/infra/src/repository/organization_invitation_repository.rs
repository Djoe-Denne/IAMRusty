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
    Order, PaginatorTrait, QueryFilter, QueryOrder,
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
        debug!("Finding organization invitation by token");

        let invitation = OrganizationInvitations::find()
            .filter(
                organization_invitations::Column::TokenDigest
                    .eq(OrganizationInvitation::digest(token)),
            )
            .one(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        match invitation {
            Some(model) => Ok(Some(OrganizationInvitationMapper::to_domain(model)?)),
            None => Ok(None),
        }
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        debug!(
            "Finding organization invitations by organization: {}",
            organization_id
        );

        let invitations = OrganizationInvitations::find()
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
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
        debug!(%organization_id, ?status, "Finding invitation by organization and target");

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
        let invitation = query
            .one(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        match invitation {
            Some(model) => Ok(Some(OrganizationInvitationMapper::to_domain(model)?)),
            None => Ok(None),
        }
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
        debug!("Counting invitations in organization: {}", organization_id);

        let count = OrganizationInvitations::find()
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
            .count(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        i64::try_from(count).map_err(|e| DomainError::internal_error(&e.to_string()))
    }

    async fn count_pending_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        debug!(
            "Counting pending invitations in organization: {}",
            organization_id
        );

        let count = OrganizationInvitations::find()
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
            .filter(organization_invitations::Column::Status.eq("Pending"))
            .count(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        i64::try_from(count).map_err(|e| DomainError::internal_error(&e.to_string()))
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
}

#[async_trait]
impl OrganizationInvitationWriteRepository for OrganizationInvitationWriteRepositoryImpl {
    async fn save(
        &self,
        invitation: &OrganizationInvitation,
    ) -> Result<OrganizationInvitation, DomainError> {
        debug!("Saving organization invitation with ID: {}", invitation.id);
        Self::save_with_connection(self.db.as_ref(), invitation).await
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
        use sea_orm::sea_query::Expr;

        let result = OrganizationInvitations::update_many()
            .col_expr(
                organization_invitations::Column::Status,
                Expr::value("Cancelled"),
            )
            .filter(organization_invitations::Column::Id.eq(*id))
            .filter(organization_invitations::Column::OrganizationId.eq(*organization_id))
            .filter(organization_invitations::Column::Status.eq("Pending"))
            .exec(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        Ok(result.rows_affected == 1)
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
