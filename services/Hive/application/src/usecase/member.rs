use async_trait::async_trait;
use chrono::Utc;
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

use hive_domain::{
    entity::RolePermission,
    service::{MemberService, OrganizationService},
    Organization, OrganizationMember,
};
use hive_events::{
    HiveDomainEvent, MemberJoinedEvent, MemberRemovedEvent, MemberRolesUpdatedEvent, Role,
};
use rustycog::core::error::DomainError;
use rustycog::events::{DomainEvent, EventPublisher};

use crate::{
    dto::{
        AddMemberRequest, MemberListResponse, MemberResponse, PaginationRequest,
        UpdateMemberRolesRequest,
    },
    ApplicationError, HiveOutboxUnitOfWork,
};

/// Use case trait for member operations
#[async_trait]
pub trait MemberUseCase: Send + Sync {
    /// Add a member to an organization
    async fn add_member(
        &self,
        organization_id: Uuid,
        request: &AddMemberRequest,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<MemberResponse, ApplicationError>;

    /// Remove a member from an organization
    async fn remove_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
        removed_by_user_id: Uuid,
        removed_by_issuer: &str,
    ) -> Result<(), ApplicationError>;

    /// Update a member's role
    async fn update_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        request: &UpdateMemberRolesRequest,
        requester_id: Uuid,
        issuer: &str,
    ) -> Result<MemberResponse, ApplicationError>;

    /// List organization members
    async fn list_members(
        &self,
        organization_id: Uuid,
        pagination: &PaginationRequest,
        requester_id: Uuid,
        issuer: &str,
    ) -> Result<MemberListResponse, ApplicationError>;

    /// Get a specific member
    async fn get_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        requester_id: Uuid,
        issuer: &str,
        target_issuer: &str,
    ) -> Result<MemberResponse, ApplicationError>;
}

/// Implementation of member use case
pub struct MemberUseCaseImpl {
    member_service: Arc<dyn MemberService>,
    organization_service: Arc<dyn OrganizationService>,
    event_publisher: Arc<dyn EventPublisher<DomainError>>,
    outbox_unit_of_work: Option<Arc<dyn HiveOutboxUnitOfWork>>,
}

impl MemberUseCaseImpl {
    /// Create a new member use case instance
    pub fn new(
        member_service: Arc<dyn MemberService>,
        organization_service: Arc<dyn OrganizationService>,
        event_publisher: Arc<dyn EventPublisher<DomainError>>,
    ) -> Self {
        Self {
            member_service,
            organization_service,
            event_publisher,
            outbox_unit_of_work: None,
        }
    }

    pub fn new_with_outbox_unit_of_work(
        member_service: Arc<dyn MemberService>,
        organization_service: Arc<dyn OrganizationService>,
        event_publisher: Arc<dyn EventPublisher<DomainError>>,
        outbox_unit_of_work: Arc<dyn HiveOutboxUnitOfWork>,
    ) -> Self {
        Self {
            member_service,
            organization_service,
            event_publisher,
            outbox_unit_of_work: Some(outbox_unit_of_work),
        }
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

    async fn require_org_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<OrganizationMember, ApplicationError> {
        self.member_service
            .get_member(organization_id, user_id, issuer)
            .await
            .map_err(ApplicationError::Domain)
    }

    /// Convert domain `OrganizationMember` to response DTO
    fn member_to_response(member: &OrganizationMember) -> Result<MemberResponse, ApplicationError> {
        Ok(MemberResponse {
            id: member
                .id
                .ok_or_else(|| DomainError::internal_error("member missing id after persist"))?,
            organization_id: member.organization_id,
            user_id: member.user_id,
            issuer: member.issuer.clone(),
            status: member.status.clone().into(),
            joined_at: member.joined_at,
            invited_by_user_id: member.invited_by_user_id,
            invited_at: member.invited_at,
            created_at: member.created_at,
            updated_at: member.updated_at,
        })
    }

    /// Publish member joined event
    async fn publish_member_joined_event(
        &self,
        member: &OrganizationMember,
        organization_name: &str,
        roles: &[RolePermission],
    ) -> Result<(), ApplicationError> {
        let roles = roles
            .iter()
            .map(|role| {
                Role::new(
                    role.permission.level.to_str().to_string(),
                    role.resource.name.clone(),
                )
            })
            .collect();
        let event = HiveDomainEvent::MemberJoined({
            let mut e = MemberJoinedEvent::new(
                member.organization_id,
                organization_name.to_string(),
                member.user_id,
                roles,
                member.joined_at.unwrap_or_else(Utc::now),
            );
            e.issuer = Some(member.issuer.clone());
            e
        });

        self.record_or_publish_event(event.into()).await
    }

    /// Publish member removed event
    async fn publish_member_removed_event(
        &self,
        organization: &Organization,
        user_id: Uuid,
        user_email: &str,
        removed_by_user_id: Uuid,
        issuer: &str,
        removed_by_issuer: &str,
    ) -> Result<(), ApplicationError> {
        let event = HiveDomainEvent::MemberRemoved({
            let mut e = MemberRemovedEvent::new(
                organization.id,
                organization.name.clone(),
                user_id,
                user_email.to_string(),
                removed_by_user_id,
                Utc::now(),
            );
            e.issuer = Some(issuer.to_string());
            e.removed_by_issuer = Some(removed_by_issuer.to_owned());
            e
        });

        self.record_or_publish_event(event.into()).await
    }

    /// Build the replacement intent without publishing outside its writer transaction.
    fn member_roles_updated_event(
        member: &OrganizationMember,
        organization_name: &str,
        roles: &[RolePermission],
    ) -> HiveDomainEvent {
        let roles = roles
            .iter()
            .map(|role| {
                Role::new(
                    role.permission.level.to_str().to_string(),
                    role.resource.name.clone(),
                )
            })
            .collect();
        HiveDomainEvent::MemberRolesUpdated({
            let mut e = MemberRolesUpdatedEvent::new(
                member.organization_id,
                organization_name.to_string(),
                member.user_id,
                roles,
                Utc::now(),
            );
            e.issuer = Some(member.issuer.clone());
            e
        })
    }

    fn parse_scoped_roles(
        organization_id: Uuid,
        roles: &[crate::dto::role::MemberRole],
    ) -> Result<Vec<RolePermission>, ApplicationError> {
        let parsed: Vec<RolePermission> = roles
            .iter()
            .map(RolePermission::try_from)
            .collect::<Result<_, _>>()
            .map_err(ApplicationError::Domain)?;
        for role in &parsed {
            if role.organization_id != organization_id {
                return Err(ApplicationError::Domain(DomainError::invalid_input(
                    "ROLE_ORGANIZATION_MISMATCH",
                )));
            }
        }
        Ok(parsed
            .into_iter()
            .map(|role| {
                (
                    (
                        role.organization_id,
                        role.resource.name.clone(),
                        role.permission.level.to_str().to_string(),
                    ),
                    role,
                )
            })
            .collect::<BTreeMap<_, _>>()
            .into_values()
            .collect())
    }
}

#[async_trait]
impl MemberUseCase for MemberUseCaseImpl {
    async fn add_member(
        &self,
        organization_id: Uuid,
        request: &AddMemberRequest,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<MemberResponse, ApplicationError> {
        let target_issuer = request.issuer.as_deref().unwrap_or(issuer);
        rustycog::permission::PrincipalRef::new(target_issuer, request.user_id).map_err(|_| {
            ApplicationError::Domain(DomainError::invalid_input("PRINCIPAL_INVALID"))
        })?;
        // Get organization for validation and events
        let organization = self
            .organization_service
            .get_organization(&organization_id)
            .await
            .map_err(ApplicationError::Domain)?;

        let role_permissions = Self::parse_scoped_roles(organization_id, &request.roles)?;

        super::rbac::require_can_assign_roles(
            self.member_service.as_ref(),
            &organization,
            user_id,
            issuer,
            &role_permissions,
        )
        .await?;

        let member = if let Some(outbox_unit_of_work) = &self.outbox_unit_of_work {
            let roles = role_permissions
                .iter()
                .map(|role| {
                    Role::new(
                        role.permission.level.to_str().to_string(),
                        role.resource.name.clone(),
                    )
                })
                .collect();
            let event = HiveDomainEvent::MemberJoined({
                let mut e = MemberJoinedEvent::new(
                    organization_id,
                    organization.name.clone(),
                    request.user_id,
                    roles,
                    Utc::now(),
                );
                e.issuer = Some(target_issuer.to_string());
                e
            });
            outbox_unit_of_work
                .add_member(
                    organization_id,
                    request.user_id,
                    target_issuer.to_string(),
                    role_permissions.clone(),
                    Some(user_id),
                    event.into(),
                )
                .await?
        } else {
            let member = self
                .member_service
                .add_member(
                    organization_id,
                    request.user_id,
                    target_issuer,
                    role_permissions.clone(),
                    Some(user_id),
                )
                .await
                .map_err(ApplicationError::Domain)?;
            self.publish_member_joined_event(&member, &organization.name, &role_permissions)
                .await?;
            member
        };

        Self::member_to_response(&member)
    }

    async fn remove_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
        removed_by_user_id: Uuid,
        removed_by_issuer: &str,
    ) -> Result<(), ApplicationError> {
        // Get organization and target member for validation, RBAC hierarchy and events
        let organization = self
            .organization_service
            .get_organization(&organization_id)
            .await
            .map_err(ApplicationError::Domain)?;
        let target = self
            .member_service
            .get_member(organization_id, user_id, issuer)
            .await
            .map_err(ApplicationError::Domain)?;
        super::rbac::require_can_modify_or_remove_target(
            self.member_service.as_ref(),
            &organization,
            removed_by_user_id,
            removed_by_issuer,
            &target,
            None,
        )
        .await?;

        if let Some(outbox_unit_of_work) = &self.outbox_unit_of_work {
            let event = HiveDomainEvent::MemberRemoved({
                let mut e = MemberRemovedEvent::new(
                    organization_id,
                    organization.name.clone(),
                    user_id,
                    "user@example.com".to_string(),
                    removed_by_user_id,
                    Utc::now(),
                );
                e.issuer = Some(issuer.to_string());
                e.removed_by_issuer = Some(removed_by_issuer.to_owned());
                e
            });
            outbox_unit_of_work
                .remove_member_as_actor(
                    organization_id,
                    user_id,
                    issuer.to_string(),
                    (removed_by_user_id, removed_by_issuer),
                    event.into(),
                )
                .await?;
        } else {
            self.member_service
                .remove_member(organization_id, user_id, issuer)
                .await
                .map_err(ApplicationError::Domain)?;
            self.publish_member_removed_event(
                &organization,
                user_id,
                "user@example.com",
                removed_by_user_id,
                issuer,
                removed_by_issuer,
            )
            .await?;
        }

        Ok(())
    }

    async fn list_members(
        &self,
        organization_id: Uuid,
        pagination: &PaginationRequest,
        requester_id: Uuid,
        issuer: &str,
    ) -> Result<MemberListResponse, ApplicationError> {
        self.require_org_member(organization_id, requester_id, issuer)
            .await?;

        let members = self
            .member_service
            .list_members(
                organization_id,
                pagination.page().saturating_sub(1),
                pagination.page_size(),
            )
            .await
            .map_err(ApplicationError::Domain)?;

        let members: Vec<MemberResponse> = members
            .iter()
            .map(Self::member_to_response)
            .collect::<Result<_, _>>()?;

        let total_count = self
            .member_service
            .count_members(organization_id)
            .await
            .map_err(ApplicationError::Domain)?;
        let page_size = u64::from(pagination.page_size());
        let total_pages = if page_size == 0 {
            0
        } else {
            let tc = u64::try_from(total_count).unwrap_or(u64::MAX);
            u32::try_from(tc.div_ceil(page_size)).unwrap_or(u32::MAX)
        };
        let has_next = pagination.page() < total_pages;

        Ok(MemberListResponse {
            members,
            pagination: crate::dto::PaginationResponse {
                current_page: pagination.page(),
                total_items: Some(total_count),
                has_next,
                has_previous: pagination.page() > 1,
                next_cursor: if has_next {
                    Some((pagination.page() + 1).to_string())
                } else {
                    None
                },
                previous_cursor: if pagination.page() > 1 {
                    Some((pagination.page() - 1).to_string())
                } else {
                    None
                },
                page_size: pagination.page_size(),
                total_pages: Some(total_pages),
            },
        })
    }

    async fn get_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        requester_id: Uuid,
        issuer: &str,
        target_issuer: &str,
    ) -> Result<MemberResponse, ApplicationError> {
        self.require_org_member(organization_id, requester_id, issuer)
            .await?;

        let member = self
            .member_service
            .get_member(organization_id, user_id, target_issuer)
            .await
            .map_err(ApplicationError::Domain)?;

        Self::member_to_response(&member)
    }

    async fn update_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        request: &UpdateMemberRolesRequest,
        requester_id: Uuid,
        issuer: &str,
    ) -> Result<MemberResponse, ApplicationError> {
        let target_issuer = request.issuer.as_deref().unwrap_or(issuer);
        rustycog::permission::PrincipalRef::new(target_issuer, user_id).map_err(|_| {
            ApplicationError::Domain(DomainError::invalid_input("PRINCIPAL_INVALID"))
        })?;
        let organization = self
            .organization_service
            .get_organization(&organization_id)
            .await
            .map_err(ApplicationError::Domain)?;

        let role_permissions = Self::parse_scoped_roles(organization_id, &request.roles)?;
        let outbox_unit_of_work = self.outbox_unit_of_work.as_ref().ok_or_else(|| {
            ApplicationError::internal_error(
                "Member role replacement requires an outbox unit of work",
            )
        })?;
        let target = self
            .member_service
            .get_member(organization_id, user_id, target_issuer)
            .await
            .map_err(ApplicationError::Domain)?;
        super::rbac::require_can_modify_or_remove_target(
            self.member_service.as_ref(),
            &organization,
            requester_id,
            issuer,
            &target,
            Some(&role_permissions),
        )
        .await?;
        let event =
            Self::member_roles_updated_event(&target, &organization.name, &role_permissions);
        let member = outbox_unit_of_work
            .replace_member_roles_as_actor(
                organization_id,
                user_id,
                target.issuer,
                role_permissions,
                (requester_id, issuer),
                event.into(),
            )
            .await?;

        Self::member_to_response(&member)
    }
}
