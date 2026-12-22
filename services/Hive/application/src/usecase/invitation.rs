use async_trait::async_trait;
use std::sync::Arc;
use uuid::Uuid;

use hive_domain::{
    entity::{OrganizationInvitation, RolePermission},
    port::{directory::DirectoryAdmission, invitation::VerifiedAddress},
    service::{invitation_service::InvitationService, MemberService, OrganizationService},
};
use rustycog::core::error::DomainError;

use crate::{
    dto::{CreateInvitationRequest, InvitationResponse},
    ApplicationError, HiveOutboxUnitOfWork, ValidationError,
};

pub const EMAIL_MISMATCH: &str = "email_mismatch_requires_linking";

/// Never return the invited address, domain, account existence or verification state.
#[must_use]
pub fn email_mismatch() -> ApplicationError {
    ApplicationError::validation_error(vec![ValidationError::new(
        "invitation".into(),
        "Verify the invited address or switch accounts".into(),
        Some(EMAIL_MISMATCH.into()),
    )])
}

#[async_trait]
pub trait InvitationUseCase: Send + Sync {
    async fn create_invitation(
        &self,
        organization_id: Uuid,
        request: &CreateInvitationRequest,
        invited_by_user_id: Uuid,
        invited_by_issuer: &str,
    ) -> Result<InvitationResponse, ApplicationError>;

    async fn accept_invitation(
        &self,
        token: String,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ApplicationError>;

    async fn cancel_invitation(
        &self,
        organization_id: Uuid,
        invitation_id: Uuid,
        cancelled_by_user_id: Option<Uuid>,
        cancelled_by_issuer: &str,
    ) -> Result<(), ApplicationError>;

    async fn get_invitation(
        &self,
        invitation_id: Uuid,
    ) -> Result<InvitationResponse, ApplicationError>;
}

pub struct InvitationUseCaseImpl {
    invitation_service: Arc<dyn InvitationService>,
    outbox_unit_of_work: Arc<dyn HiveOutboxUnitOfWork>,
    members: Arc<dyn MemberService>,
    organizations: Arc<dyn OrganizationService>,
    directory: Arc<dyn DirectoryAdmission>,
    addresses: Option<Arc<dyn VerifiedAddress>>,
}

impl InvitationUseCaseImpl {
    pub fn new(
        invitation_service: Arc<dyn InvitationService>,
        outbox_unit_of_work: Arc<dyn HiveOutboxUnitOfWork>,
        members: Arc<dyn MemberService>,
        organizations: Arc<dyn OrganizationService>,
        directory: Arc<dyn DirectoryAdmission>,
        addresses: Option<Arc<dyn VerifiedAddress>>,
    ) -> Self {
        Self {
            invitation_service,
            outbox_unit_of_work,
            members,
            organizations,
            directory,
            addresses,
        }
    }

    async fn enforce_role_authority(
        &self,
        organization_id: Uuid,
        actor_id: Uuid,
        actor_issuer: &str,
        roles: &[RolePermission],
    ) -> Result<(), ApplicationError> {
        if super::rbac::roles_tier(roles) == super::rbac::RoleTier::Standard {
            return Ok(());
        }
        let organization = self
            .organizations
            .get_organization(&organization_id)
            .await
            .map_err(ApplicationError::Domain)?;
        super::rbac::require_can_assign_roles(
            self.members.as_ref(),
            &organization,
            actor_id,
            actor_issuer,
            roles,
        )
        .await
    }

    fn invitation_to_response(invitation: &OrganizationInvitation) -> InvitationResponse {
        InvitationResponse {
            id: invitation.id,
            organization_id: invitation.organization_id,
            organization_name: invitation.organization_name.clone().unwrap_or_default(),
            email: invitation.aggregate_id.clone(),
            roles: invitation
                .role_permissions
                .iter()
                .map(|role| role.clone().into())
                .collect(),
            expires_at: invitation.expires_at,
            created_at: invitation.created_at,
            status: invitation.status.as_str().to_string(),
            message: invitation.message.clone(),
            invited_by_user_id: invitation.invited_by_user_id,
            accepted_at: invitation.accepted_at,
        }
    }
}

#[async_trait]
impl InvitationUseCase for InvitationUseCaseImpl {
    async fn create_invitation(
        &self,
        organization_id: Uuid,
        request: &CreateInvitationRequest,
        invited_by_user_id: Uuid,
        invited_by_issuer: &str,
    ) -> Result<InvitationResponse, ApplicationError> {
        let role_permissions: Vec<RolePermission> = request
            .roles
            .iter()
            .map(RolePermission::try_from)
            .collect::<Result<_, _>>()
            .map_err(ApplicationError::Domain)?;
        self.enforce_role_authority(
            organization_id,
            invited_by_user_id,
            invited_by_issuer,
            &role_permissions,
        )
        .await?;
        let invitation = self
            .invitation_service
            .create_invitation_by_email(
                organization_id,
                request.email.clone(),
                role_permissions,
                invited_by_user_id,
                request.message.clone(),
                None,
            )
            .await?;

        Ok(Self::invitation_to_response(&invitation))
    }

    async fn accept_invitation(
        &self,
        token: String,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ApplicationError> {
        let addresses = self.addresses.as_deref().ok_or_else(|| {
            ApplicationError::external_service_error("IAM", "Address verification unavailable")
        })?;
        // Only the writer unit of work can bind admission to the same owner
        // it subsequently checks under lock.
        self.outbox_unit_of_work
            .accept_invitation(&token, user_id, issuer, self.directory.as_ref(), addresses)
            .await?;
        Ok(())
    }

    async fn cancel_invitation(
        &self,
        organization_id: Uuid,
        invitation_id: Uuid,
        cancelled_by_user_id: Option<Uuid>,
        cancelled_by_issuer: &str,
    ) -> Result<(), ApplicationError> {
        let existing = self
            .invitation_service
            .get_invitation(invitation_id)
            .await
            .map_err(ApplicationError::Domain)?;
        if existing.organization_id != organization_id {
            return Err(ApplicationError::Domain(DomainError::entity_not_found(
                "organization_invitation",
                &invitation_id.to_string(),
            )));
        }
        if super::rbac::roles_tier(&existing.role_permissions) != super::rbac::RoleTier::Standard {
            let actor_id = cancelled_by_user_id.ok_or_else(|| {
                ApplicationError::Domain(DomainError::permission_denied(
                    "Authenticated actor is required to cancel privileged invitations",
                ))
            })?;
            self.enforce_role_authority(
                organization_id,
                actor_id,
                cancelled_by_issuer,
                &existing.role_permissions,
            )
            .await?;
        }
        self.invitation_service
            .cancel_invitation(organization_id, invitation_id)
            .await
            .map_err(ApplicationError::Domain)?;

        Ok(())
    }

    async fn get_invitation(
        &self,
        invitation_id: Uuid,
    ) -> Result<InvitationResponse, ApplicationError> {
        let invitation = self
            .invitation_service
            .get_invitation(invitation_id)
            .await
            .map_err(ApplicationError::Domain)?;

        Ok(Self::invitation_to_response(&invitation))
    }
}
