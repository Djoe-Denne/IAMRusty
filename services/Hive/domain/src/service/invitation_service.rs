use std::sync::Arc;
use uuid::Uuid;

use crate::{
    entity::{InvitationStatus, OrganizationInvitation, RolePermission},
    port::{invitation::InvitationIssuer, OrganizationInvitationRepository},
    OrganizationService,
};
use rustycog::core::error::DomainError;

/// Domain service for organization invitation management
pub struct InvitationServiceImpl<IR, OS>
where
    IR: OrganizationInvitationRepository,
    OS: OrganizationService,
{
    invitation_repo: Arc<IR>,
    organization_service: Arc<OS>,
    issuer: Arc<dyn InvitationIssuer>,
}

#[async_trait::async_trait]
pub trait InvitationService: Send + Sync {
    /// Create an invitation to join an organization by email for a user that does not exist yet.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the organization is missing, the invitation is invalid, or persistence fails.
    async fn create_invitation_by_email(
        &self,
        organization_id: Uuid,
        email: String,
        role_permissions: Vec<RolePermission>,
        invited_by_user_id: Uuid,
        message: Option<String>,
        expires_in_days: Option<i64>,
    ) -> Result<OrganizationInvitation, DomainError>;

    /// Cancel an invitation.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the invitation is missing, not pending, or persistence fails.
    async fn cancel_invitation(
        &self,
        organization_id: Uuid,
        invitation_id: Uuid,
    ) -> Result<(), DomainError>;

    /// Get an invitation by ID.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the invitation is missing or persistence fails.
    async fn get_invitation(
        &self,
        invitation_id: Uuid,
    ) -> Result<OrganizationInvitation, DomainError>;

    /// Get a pending invitation by organization and invited aggregate id.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the invitation is missing or persistence fails.
    async fn get_invitation_by_organization_invited_aggregate_id(
        &self,
        organization_id: Uuid,
        invited_aggregate_id: &str,
    ) -> Result<OrganizationInvitation, DomainError>;

    /// List invitations for an organization.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if persistence fails.
    async fn list_invitations(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<OrganizationInvitation>, DomainError>;

    /// Count expired invitations that can be cleaned up.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if persistence fails.
    async fn cleanup_expired_invitations(&self) -> Result<u32, DomainError>;
}

impl<IR, OS> InvitationServiceImpl<IR, OS>
where
    IR: OrganizationInvitationRepository,
    OS: OrganizationService,
{
    /// Create a new invitation service
    pub const fn new(
        invitation_repo: Arc<IR>,
        organization_service: Arc<OS>,
        issuer: Arc<dyn InvitationIssuer>,
    ) -> Self {
        Self {
            invitation_repo,
            organization_service,
            issuer,
        }
    }
}

#[async_trait::async_trait]
impl<IR, OS> InvitationService for InvitationServiceImpl<IR, OS>
where
    IR: OrganizationInvitationRepository,
    OS: OrganizationService,
{
    /// Create an invitation to join an organization
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the organization is missing or the invitation data is invalid.
    async fn create_invitation_by_email(
        &self,
        organization_id: Uuid,
        email: String,
        role_permissions: Vec<RolePermission>,
        invited_by_user_id: Uuid,
        message: Option<String>,
        _expires_in_days: Option<i64>,
    ) -> Result<OrganizationInvitation, DomainError> {
        let organization = self
            .organization_service
            .get_organization(&organization_id)
            .await
            .map_err(|e| DomainError::Internal {
                message: e.to_string(),
            })?;
        let (mut invitation, proof) = OrganizationInvitation::issue(
            organization_id,
            email,
            role_permissions,
            invited_by_user_id,
            message,
        )?;
        invitation.update_organization_name(&organization.name);
        self.issuer.issue(invitation, proof).await
    }

    /// Cancel an invitation
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the invitation is missing, not pending, or persistence fails.
    async fn cancel_invitation(
        &self,
        organization_id: Uuid,
        invitation_id: Uuid,
    ) -> Result<(), DomainError> {
        if self
            .invitation_repo
            .cancel_pending(&organization_id, &invitation_id)
            .await?
        {
            return Ok(());
        }
        let existing = self
            .invitation_repo
            .find_by_id(&invitation_id)
            .await
            .map_err(|e| DomainError::Internal {
                message: e.to_string(),
            })?
            .filter(|invitation| invitation.organization_id == organization_id)
            .ok_or_else(|| {
                DomainError::entity_not_found("organization_invitation", &invitation_id.to_string())
            })?;

        Err(DomainError::business_rule_violation(
            format!("Invitation is not pending, but {:?}", existing.status).as_str(),
        ))
    }

    /// Get invitation by ID
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the invitation is missing or persistence fails.
    async fn get_invitation(
        &self,
        invitation_id: Uuid,
    ) -> Result<OrganizationInvitation, DomainError> {
        let invitation = self
            .invitation_repo
            .find_by_id(&invitation_id)
            .await
            .map_err(|e| DomainError::Internal {
                message: e.to_string(),
            })?;

        let mut invitation = invitation.ok_or_else(|| {
            DomainError::entity_not_found("organization_invitation", &invitation_id.to_string())
        })?;

        let organization = self
            .organization_service
            .get_organization(&invitation.organization_id)
            .await
            .map_err(|e| DomainError::Internal {
                message: e.to_string(),
            })?;
        invitation.update_organization_name(&organization.name);
        Ok(invitation)
    }

    /// Get invitation by organization and invited aggregate id
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the invitation is missing or persistence fails.
    async fn get_invitation_by_organization_invited_aggregate_id(
        &self,
        organization_id: Uuid,
        invited_aggregate_id: &str,
    ) -> Result<OrganizationInvitation, DomainError> {
        let invitation = self
            .invitation_repo
            .find_by_organization_and_aggregate_id_status(
                &organization_id,
                invited_aggregate_id,
                &InvitationStatus::Pending,
            )
            .await
            .map_err(|e| DomainError::Internal {
                message: e.to_string(),
            })?;

        invitation.ok_or_else(|| {
            DomainError::entity_not_found("organization_invitation", &organization_id.to_string())
        })
    }

    /// List invitations for an organization
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if persistence fails.
    async fn list_invitations(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<OrganizationInvitation>, DomainError> {
        let invitations = self
            .invitation_repo
            .find_by_organization(&organization_id)
            .await
            .map_err(|e| DomainError::Internal {
                message: e.to_string(),
            })?;

        Ok(invitations)
    }

    /// Clean up expired invitations
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if persistence fails.
    async fn cleanup_expired_invitations(&self) -> Result<u32, DomainError> {
        let expired_invitations =
            self.invitation_repo
                .find_expired()
                .await
                .map_err(|e| DomainError::Internal {
                    message: e.to_string(),
                })?;

        let count = u32::try_from(expired_invitations.len()).unwrap_or(u32::MAX);
        Ok(count)
    }
}
