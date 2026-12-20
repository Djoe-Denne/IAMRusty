use async_trait::async_trait;
use std::sync::Arc;
use uuid::Uuid;

use chrono::Utc;
use hive_domain::{
    entity::{OrganizationInvitation, RolePermission},
    port::directory::DirectoryAdmission,
    service::{invitation_service::InvitationService, MemberService, OrganizationService},
};
use hive_events::{
    HiveDomainEvent, InvitationAcceptedEvent, InvitationCreatedEvent, InvitationCreatedEventData,
    MemberJoinedEvent, Role,
};
use rustycog::core::error::DomainError;
use rustycog::events::{DomainEvent, EventPublisher};

use crate::{
    dto::{CreateInvitationRequest, InvitationResponse},
    ApplicationError, HiveOutboxUnitOfWork,
};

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
    event_publisher: Arc<dyn EventPublisher<DomainError>>,
    outbox_unit_of_work: Option<Arc<dyn HiveOutboxUnitOfWork>>,
    membership_guard: Option<(Arc<dyn MemberService>, Arc<dyn OrganizationService>)>,
    directory: Option<Arc<dyn DirectoryAdmission>>,
}

impl InvitationUseCaseImpl {
    pub fn new(
        invitation_service: Arc<dyn InvitationService>,
        event_publisher: Arc<dyn EventPublisher<DomainError>>,
    ) -> Self {
        Self {
            invitation_service,
            event_publisher,
            outbox_unit_of_work: None,
            membership_guard: None,
            directory: None,
        }
    }

    pub fn new_with_outbox_unit_of_work(
        invitation_service: Arc<dyn InvitationService>,
        event_publisher: Arc<dyn EventPublisher<DomainError>>,
        outbox_unit_of_work: Arc<dyn HiveOutboxUnitOfWork>,
    ) -> Self {
        Self {
            invitation_service,
            event_publisher,
            outbox_unit_of_work: Some(outbox_unit_of_work),
            membership_guard: None,
            directory: None,
        }
    }

    #[must_use]
    pub fn with_membership_guard(
        mut self,
        member_service: Arc<dyn MemberService>,
        organization_service: Arc<dyn OrganizationService>,
    ) -> Self {
        self.membership_guard = Some((member_service, organization_service));
        self
    }

    #[must_use]
    pub fn with_directory(mut self, directory: Arc<dyn DirectoryAdmission>) -> Self {
        self.directory = Some(directory);
        self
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
        let Some((member_service, organization_service)) = &self.membership_guard else {
            return Err(ApplicationError::Domain(DomainError::permission_denied(
                "Privileged invitation roles require membership authority verification",
            )));
        };
        let organization = organization_service
            .get_organization(&organization_id)
            .await
            .map_err(ApplicationError::Domain)?;
        super::rbac::require_can_assign_roles(
            member_service.as_ref(),
            &organization,
            actor_id,
            actor_issuer,
            roles,
        )
        .await
    }

    async fn record_or_publish_event(
        &self,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<(), ApplicationError> {
        if let Some(outbox_unit_of_work) = &self.outbox_unit_of_work {
            outbox_unit_of_work.record_event(event).await
        } else {
            self.event_publisher
                .publish(event.as_ref())
                .await
                .map_err(ApplicationError::Domain)
        }
    }

    fn invitation_to_response(
        invitation: &OrganizationInvitation,
        include_token: bool,
    ) -> InvitationResponse {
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
            token: include_token.then(|| invitation.token.clone()),
            accepted_at: invitation.accepted_at,
        }
    }
    /// Publish invitation created event
    async fn publish_invitation_created_event(
        &self,
        params: InvitationCreatedParams<'_>,
    ) -> Result<(), ApplicationError> {
        let event = HiveDomainEvent::InvitationCreated(InvitationCreatedEvent::new(
            InvitationCreatedEventData {
                organization_id: params.organization_id,
                organization_name: params.organization_name.to_string(),
                invitation_id: params.invitation_id,
                email: params.email.to_string(),
                roles: params
                    .role_permissions
                    .iter()
                    .map(|role| {
                        Role::new(
                            role.permission.level.to_str().to_string(),
                            role.resource.name.clone(),
                        )
                    })
                    .collect(),
                invited_by_user_id: params.invited_by_user_id,
                invitation_token: params.invitation_token.to_string(),
                expires_at: params.expires_at,
            },
        ));

        self.record_or_publish_event(event.into()).await
    }

    async fn persist_created_invitation(
        &self,
        organization_id: Uuid,
        request: &CreateInvitationRequest,
        role_permissions: Vec<RolePermission>,
        invited_by_user_id: Uuid,
    ) -> Result<OrganizationInvitation, ApplicationError> {
        if let Some(outbox_unit_of_work) = &self.outbox_unit_of_work {
            let invitation = self
                .invitation_service
                .prepare_invitation_by_email(
                    organization_id,
                    request.email.clone(),
                    role_permissions,
                    invited_by_user_id,
                    request.message.clone(),
                    None,
                )
                .await
                .map_err(ApplicationError::Domain)?;
            let event = HiveDomainEvent::InvitationCreated(InvitationCreatedEvent::new(
                InvitationCreatedEventData {
                    organization_id,
                    organization_name: invitation.organization_name.clone().unwrap_or_default(),
                    invitation_id: invitation.id,
                    email: invitation.aggregate_id.clone(),
                    roles: invitation
                        .role_permissions
                        .iter()
                        .map(|role| {
                            Role::new(
                                role.permission.level.to_str().to_string(),
                                role.resource.name.clone(),
                            )
                        })
                        .collect(),
                    invited_by_user_id,
                    invitation_token: invitation.token.clone(),
                    expires_at: invitation.expires_at,
                },
            ));
            outbox_unit_of_work
                .save_invitation(invitation, event.into())
                .await
        } else {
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
                .await
                .map_err(ApplicationError::Domain)?;
            let organization_name = invitation.organization_name.clone().unwrap_or_default();
            self.publish_invitation_created_event(InvitationCreatedParams {
                organization_id,
                organization_name: &organization_name,
                invitation_id: invitation.id,
                email: &invitation.aggregate_id,
                role_permissions: &invitation.role_permissions,
                invited_by_user_id,
                invitation_token: &invitation.token,
                expires_at: invitation.expires_at,
            })
            .await?;
            Ok(invitation)
        }
    }
}

struct InvitationCreatedParams<'a> {
    organization_id: Uuid,
    organization_name: &'a str,
    invitation_id: Uuid,
    email: &'a str,
    role_permissions: &'a [RolePermission],
    invited_by_user_id: Uuid,
    invitation_token: &'a str,
    expires_at: chrono::DateTime<chrono::Utc>,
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
            .persist_created_invitation(
                organization_id,
                request,
                role_permissions,
                invited_by_user_id,
            )
            .await?;

        Ok(Self::invitation_to_response(&invitation, true))
    }

    async fn accept_invitation(
        &self,
        token: String,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ApplicationError> {
        if let Some(outbox_unit_of_work) = &self.outbox_unit_of_work {
            outbox_unit_of_work
                .accept_invitation(&token, user_id, issuer, self.directory.as_deref())
                .await?;
            return Ok(());
        }
        let member = self
            .invitation_service
            .accept_invitation(token, user_id, issuer)
            .await
            .map_err(ApplicationError::Domain)?;
        let org_name = match &self.membership_guard {
            Some((_, org_service)) => org_service
                .get_organization(&member.organization_id)
                .await
                .map_or_else(|_| String::new(), |org| org.name),
            None => String::new(),
        };
        let roles = member
            .roles
            .iter()
            .map(|grant| {
                Role::new(
                    grant.role_permission.permission.level.to_str().to_string(),
                    grant.role_permission.resource.name.clone(),
                )
            })
            .collect();
        let accepted_at = member.joined_at.unwrap_or_else(Utc::now);
        let mut joined = MemberJoinedEvent::new(
            member.organization_id,
            org_name.clone(),
            member.user_id,
            roles,
            accepted_at,
        );
        joined.issuer = Some(member.issuer);
        self.record_or_publish_event(HiveDomainEvent::MemberJoined(joined).into())
            .await?;
        let accepted = InvitationAcceptedEvent::new(
            member.organization_id,
            org_name,
            member.id.unwrap_or_else(Uuid::new_v4),
            member.user_id,
            accepted_at,
        );
        self.record_or_publish_event(HiveDomainEvent::InvitationAccepted(accepted).into())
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

        Ok(Self::invitation_to_response(&invitation, false))
    }
}
