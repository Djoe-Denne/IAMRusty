use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;
use validator::Validate;

use hive_domain::{
    service::{MemberService, OrganizationService},
    Organization,
};
use hive_events::{
    HiveDomainEvent, OrganizationCreatedEvent, OrganizationDeletedEvent, OrganizationUpdatedEvent,
};
use rustycog::core::error::DomainError;
use rustycog::events::{DomainEvent, EventPublisher};

use crate::{
    dto::{
        CreateOrganizationRequest, OrganizationListResponse, OrganizationResponse,
        OrganizationSearchRequest, PaginationRequest, PaginationResponse,
        UpdateOrganizationRequest,
    },
    ApplicationError, HiveOutboxUnitOfWork,
};

#[async_trait::async_trait]
pub trait OrganizationUseCase: Send + Sync {
    /**
     * Create a new organization
     *
     * @param request - The request to create the organization
     * @param `user_id` - The ID of the user creating the organization
     */
    async fn create_organization(
        &self,
        request: &CreateOrganizationRequest,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<OrganizationResponse, ApplicationError>;

    /**
     * Get an organization
     *
     * @param `organization_id` - The ID of the organization
     * @param `user_id` - The ID of the user requesting the organization
     */
    async fn get_organization(
        &self,
        organization_id: Uuid,
        user_id: Option<Uuid>,
    ) -> Result<OrganizationResponse, ApplicationError>;

    /**
     * Update an organization
     *
     * @param `organization_id` - The ID of the organization
     * @param request - The request to update the organization
     * @param `user_id` - The ID of the user updating the organization
     */
    async fn update_organization(
        &self,
        organization_id: Uuid,
        request: &UpdateOrganizationRequest,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<OrganizationResponse, ApplicationError>;

    /**
     * Delete an organization
     *
     * @param `organization_id` - The ID of the organization
     * @param `user_id` - The ID of the user deleting the organization
     */
    async fn delete_organization(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ApplicationError>;

    /**
     * List organizations
     *
     * @param `user_id` - The ID of the user listing the organizations
     * @param pagination - The pagination request
     */
    async fn list_organizations(
        &self,
        user_id: Uuid,
        issuer: &str,
        pagination: &PaginationRequest,
    ) -> Result<OrganizationListResponse, ApplicationError>;

    /**
     * Search organizations
     *
     * @param request - The request to search the organizations
     * @param `user_id` - The ID of the user searching the organizations
     */
    async fn search_organizations(
        &self,
        request: &OrganizationSearchRequest,
        principal: Option<rustycog::permission::PrincipalRef>,
    ) -> Result<OrganizationListResponse, ApplicationError>;
}

pub struct OrganizationUseCaseImpl {
    directory: Option<Arc<dyn hive_domain::port::directory::DirectoryAdmission>>,
    organization_service: Arc<dyn OrganizationService>,
    // Retain the existing constructor/lifetime contract. Deletion now reads
    // authoritative membership through the writer UoW, never this read service.
    _member_service: Arc<dyn MemberService>,
    event_publisher: Arc<dyn EventPublisher<DomainError>>,
    outbox_unit_of_work: Option<Arc<dyn HiveOutboxUnitOfWork>>,
}

const MAX_ORGANIZATION_PAGE: u32 = 100;
const ORGANIZATION_PAGE_BATCH: u32 = 100;

fn validate_organization_page(page: u32, size: u32) -> Result<(), ApplicationError> {
    if !(1..=ORGANIZATION_PAGE_BATCH).contains(&size) {
        return Err(ApplicationError::single_validation_error(
            "page_size",
            "Page size must be between 1 and 100",
        ));
    }
    if page > MAX_ORGANIZATION_PAGE {
        return Err(ApplicationError::single_validation_error(
            "page",
            "Page must be at most 100",
        ));
    }
    Ok(())
}

impl OrganizationUseCaseImpl {
    /// Create a new organization use case instance
    pub fn new(
        organization_service: Arc<dyn OrganizationService>,
        member_service: Arc<dyn MemberService>,
        event_publisher: Arc<dyn EventPublisher<DomainError>>,
    ) -> Self {
        Self {
            directory: None,
            organization_service,
            _member_service: member_service,
            event_publisher,
            outbox_unit_of_work: None,
        }
    }

    pub fn new_with_outbox_unit_of_work(
        organization_service: Arc<dyn OrganizationService>,
        member_service: Arc<dyn MemberService>,
        event_publisher: Arc<dyn EventPublisher<DomainError>>,
        outbox_unit_of_work: Arc<dyn HiveOutboxUnitOfWork>,
    ) -> Self {
        Self {
            directory: None,
            organization_service,
            _member_service: member_service,
            event_publisher,
            outbox_unit_of_work: Some(outbox_unit_of_work),
        }
    }

    /// Apply current withdrawal evidence after reading a membership projection.
    #[must_use]
    pub fn with_directory(
        mut self,
        directory: Arc<dyn hive_domain::port::directory::DirectoryAdmission>,
    ) -> Self {
        self.directory = Some(directory);
        self
    }

    // Both endpoints are zero-based. Count only admitted rows, stopping at
    // the first actual continuation. Never expose a raw membership count.
    async fn visible_page(
        &self,
        principal: Option<&rustycog::permission::PrincipalRef>,
        search: Option<&str>,
        page: u32,
        size: u32,
    ) -> Result<OrganizationListResponse, ApplicationError> {
        const BATCH: u32 = ORGANIZATION_PAGE_BATCH;
        validate_organization_page(page, size)?;
        let offset = u64::from(page) * u64::from(size);
        let mut seen = 0_u64;
        let mut organizations = Vec::new();
        let mut batch = 0_u32;
        let more = 'pages: loop {
            let rows = match (search, principal) {
                (Some(query), actor) => {
                    self.organization_service
                        .search_organizations(query, actor.cloned(), batch, BATCH)
                        .await
                }
                (None, Some(actor)) => {
                    self.organization_service
                        .list_user_organizations(&actor.subject, &actor.issuer, batch, BATCH)
                        .await
                }
                (None, None) => {
                    return Err(ApplicationError::Domain(DomainError::invalid_input(
                        "PRINCIPAL_REQUIRED",
                    )))
                }
            }
            .map_err(ApplicationError::Domain)?;
            let last = rows.len() < BATCH as usize;
            for org in rows {
                if let (Some(directory), Some(actor)) = (&self.directory, principal) {
                    if !directory.admitted(org.id, actor).await {
                        continue;
                    }
                }
                if seen >= offset {
                    if organizations.len() == size as usize {
                        break 'pages true;
                    }
                    organizations.push(Self::organization_to_response(&org));
                }
                seen += 1;
            }
            if last {
                break false;
            }
            batch = batch
                .checked_add(1)
                .ok_or_else(|| ApplicationError::internal_error("Organization page overflow"))?;
        };
        let total = (!more).then(|| i64::try_from(seen).unwrap_or(i64::MAX));
        let mut pagination = PaginationResponse::new(page, size, total);
        pagination.has_next = more && page < MAX_ORGANIZATION_PAGE;
        pagination.has_previous = page > 0 && seen > 0;
        pagination.next_cursor = pagination.has_next.then(|| (page + 1).to_string());
        pagination.previous_cursor = pagination.has_previous.then(|| (page - 1).to_string());
        Ok(OrganizationListResponse {
            organizations,
            pagination,
        })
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

    /// Convert domain Organization to response DTO
    fn organization_to_response(org: &Organization) -> OrganizationResponse {
        OrganizationResponse {
            id: org.id,
            name: org.name.clone(),
            slug: org.slug.clone(),
            description: org.description.clone(),
            avatar_url: org.avatar_url.clone(),
            owner_user_id: org.owner_user_id,
            settings: org.settings.clone(),
            created_at: org.created_at,
            updated_at: org.updated_at,
            archived: org.is_archived(),
            archived_at: org.archived_at,
            member_count: Some(0),
            role_count: Some(0),
            is_owner: Some(false),
            user_role: None,
        }
    }

    fn organization_updated_event(
        organization: &Organization,
        request: &UpdateOrganizationRequest,
        user_id: Uuid,
        issuer: &str,
    ) -> HiveDomainEvent {
        let updated_fields = vec![
            if request.name.is_some() {
                "name".to_string()
            } else {
                String::new()
            },
            if request.description.is_some() {
                "description".to_string()
            } else {
                String::new()
            },
            if request.avatar_url.is_some() {
                "avatar_url".to_string()
            } else {
                String::new()
            },
            if request.settings.is_some() {
                "settings".to_string()
            } else {
                String::new()
            },
        ]
        .into_iter()
        .filter(|field| *field != String::new())
        .collect::<Vec<String>>();

        let mut event = OrganizationUpdatedEvent::new(
            organization.id,
            organization.name.clone(),
            updated_fields,
            user_id,
            Utc::now(),
        );
        event
            .base
            .metadata
            .insert("updated_by_issuer".into(), issuer.to_owned());
        HiveDomainEvent::OrganizationUpdated(event)
    }

    /// Publish organization updated event
    async fn publish_organization_updated_event(
        &self,
        organization: &Organization,
        request: &UpdateOrganizationRequest,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ApplicationError> {
        self.record_or_publish_event(
            Self::organization_updated_event(organization, request, user_id, issuer).into(),
        )
        .await
    }
}

#[async_trait::async_trait]
impl OrganizationUseCase for OrganizationUseCaseImpl {
    async fn create_organization(
        &self,
        request: &CreateOrganizationRequest,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<OrganizationResponse, ApplicationError> {
        if request.protection.intent.is_nil()
            || request.description.is_some()
            || request.avatar_url.is_some()
        {
            return Err(ApplicationError::Domain(DomainError::invalid_input(
                "CREATION_SCOPE",
            )));
        }
        let outbox = self.outbox_unit_of_work.as_ref().ok_or_else(|| {
            ApplicationError::internal_error(
                "Protected organization creation requires a writer transaction",
            )
        })?;
        let mut organization =
            Organization::new(request.name.clone(), request.slug.clone(), None, user_id)
                .map_err(ApplicationError::Domain)?;
        rustycog::permission::PrincipalRef::new(issuer, user_id).map_err(|_| {
            ApplicationError::Domain(DomainError::invalid_input("PRINCIPAL_INVALID"))
        })?;
        organization.owner_issuer = Some(issuer.to_owned());
        let mut event = OrganizationCreatedEvent::new(
            organization.id,
            organization.name.clone(),
            organization.slug.clone(),
            organization.owner_user_id,
            organization.created_at,
        );
        event.owner_issuer.clone_from(&organization.owner_issuer);
        let saved_org = outbox
            .create_organization(
                organization,
                issuer.to_string(),
                request.protection,
                HiveDomainEvent::OrganizationCreated(event).into(),
            )
            .await?;

        let mut response = Self::organization_to_response(&saved_org);
        response.is_owner = Some(true);
        Ok(response)
    }

    async fn get_organization(
        &self,
        organization_id: Uuid,
        _user_id: Option<Uuid>,
    ) -> Result<OrganizationResponse, ApplicationError> {
        let organization = self
            .organization_service
            .get_organization(&organization_id)
            .await
            .map_err(ApplicationError::Domain)?;

        Ok(Self::organization_to_response(&organization))
    }

    async fn update_organization(
        &self,
        organization_id: Uuid,
        request: &UpdateOrganizationRequest,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<OrganizationResponse, ApplicationError> {
        rustycog::permission::PrincipalRef::new(issuer, user_id).map_err(|_| {
            ApplicationError::Domain(DomainError::invalid_input("PRINCIPAL_INVALID"))
        })?;
        if request.description.is_some()
            || request.avatar_url.is_some()
            || request.settings.is_some()
        {
            return Err(ApplicationError::Domain(DomainError::invalid_input(
                "PROTECTED_FIELDS",
            )));
        }
        let updated_organization = if let Some(outbox_unit_of_work) = &self.outbox_unit_of_work {
            let mut organization = self
                .organization_service
                .get_organization(&organization_id)
                .await
                .map_err(ApplicationError::Domain)?;
            if let Some(new_name) = request.name.clone() {
                organization.update_name(new_name)?;
            }
            let event = Self::organization_updated_event(&organization, request, user_id, issuer);
            outbox_unit_of_work
                .update_organization(organization, event.into())
                .await?
        } else {
            let updated_organization = self
                .organization_service
                .update_organization(organization_id, request.name.clone(), None, None, None)
                .await
                .map_err(ApplicationError::Domain)?;
            self.publish_organization_updated_event(
                &updated_organization,
                request,
                user_id,
                issuer,
            )
            .await?;
            updated_organization
        };

        Ok(Self::organization_to_response(&updated_organization))
    }

    async fn delete_organization(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ApplicationError> {
        rustycog::permission::PrincipalRef::new(issuer, user_id).map_err(|_| {
            ApplicationError::Domain(DomainError::invalid_input("PRINCIPAL_INVALID"))
        })?;
        let outbox_unit_of_work = self.outbox_unit_of_work.as_ref().ok_or_else(|| {
            ApplicationError::internal_error(
                "Authoritative membership writer required for organization deletion",
            )
        })?;
        // Get organization for event
        let organization = self
            .organization_service
            .get_organization(&organization_id)
            .await
            .map_err(ApplicationError::Domain)?;

        let mut event = OrganizationDeletedEvent::new(
            organization.id,
            organization.name.clone(),
            organization.owner_user_id,
            Vec::new(),
            user_id,
            Utc::now(),
        );
        event
            .base
            .metadata
            .insert("deleted_by_issuer".into(), issuer.to_owned());
        outbox_unit_of_work
            .delete_organization_as_actor(organization_id, (user_id, issuer), event)
            .await?;

        Ok(())
    }

    async fn list_organizations(
        &self,
        user_id: Uuid,
        issuer: &str,
        pagination: &PaginationRequest,
    ) -> Result<OrganizationListResponse, ApplicationError> {
        let actor = rustycog::permission::PrincipalRef::new(issuer, user_id).map_err(|_| {
            ApplicationError::Domain(DomainError::invalid_input("PRINCIPAL_INVALID"))
        })?;
        self.visible_page(
            Some(&actor),
            None,
            pagination.page.unwrap_or(0),
            pagination.page_size(),
        )
        .await
    }

    async fn search_organizations(
        &self,
        request: &OrganizationSearchRequest,
        principal: Option<rustycog::permission::PrincipalRef>,
    ) -> Result<OrganizationListResponse, ApplicationError> {
        request.validate().map_err(|_| {
            ApplicationError::single_validation_error("search", "Invalid search term or page size")
        })?;
        self.visible_page(
            principal.as_ref(),
            Some(&request.query),
            request.page.unwrap_or(0),
            request.page_size.unwrap_or(10),
        )
        .await
    }
}

#[cfg(test)]
mod pagination_guard_tests {
    use super::validate_organization_page;

    #[test]
    fn visible_page_bounds_accept_valid_pages_and_reject_deep_or_invalid_sizes() {
        assert!(validate_organization_page(0, 1).is_ok());
        assert!(validate_organization_page(100, 100).is_ok());
        assert!(validate_organization_page(101, 20).is_err());
        assert!(validate_organization_page(0, 0).is_err());
        assert!(validate_organization_page(0, 101).is_err());
    }
}
