use async_trait::async_trait;
mod materials;
mod protection;
use chrono::Utc;
use manifesto_configuration::BusinessConfig;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

use manifesto_domain::{
    entity::{Project, ProjectComponent},
    port::{DirectoryVerdict, OrganizationDirectory, ProjectListFilters},
    service::{ComponentService, MemberService, PermissionService, ProjectService},
    value_objects::{FieldUpdate, MemberSource, OwnerType, ProjectStatus, Visibility},
    ProjectMember,
};
use manifesto_events::{
    ManifestoDomainEvent, ProjectArchivedEvent, ProjectCreatedEvent, ProjectDeletedAuthz,
    ProjectDeletedEvent, ProjectPublishedEvent, ProjectResumedEvent, ProjectSuspendedEvent,
    ProjectUpdatedEvent, ProjectVisibilityChangedEvent,
};
use rustycog::core::error::DomainError;
use rustycog::events::{DomainEvent, EventPublisher};
use rustycog::permission::{
    Permission, PermissionChecker, PrincipalPolicy, PrincipalRef, ResourceRef, Subject,
};

use crate::{
    dto::{
        ComponentResponse, CreateProjectRequest, PaginationRequest, PaginationResponse,
        ProjectDetailResponse, ProjectListResponse, ProjectResponse, UpdateProjectRequest,
    },
    usecase::org_scope::{NoopOrgScopeLookup, OrgScopeLookup},
    usecase::world_read::{
        caller_can_read_component, enforce_world_read_or_principal, require_project_mutation_actor,
    },
    ApplicationError,
};

/// Pin catalogue écrit dans `apparatus_bindings` à l'attache (ADR-0605).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManagedBindingAttach {
    /// Digest descripteur 0002, ou `None` pour les types non Apparatus.
    pub digest: Option<String>,
    /// Capacités déclarées du manifeste de type (`[]` si absentes du catalogue).
    pub declared_capabilities: Vec<String>,
}

/// Persists a project and its owner membership in one unit of work.
#[async_trait]
pub trait ProjectAuthorizationUnitOfWork: Send + Sync {
    /// Create a project together with owner permissions.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn create_project_with_owner_permissions(
        &self,
        project: Project,
        owner_member: ProjectMember,
        owner_resource_names: &[&str],
        event: Box<dyn DomainEvent>,
    ) -> Result<(Project, ProjectMember), ApplicationError>;

    /// Persist a project and record AuthZ-relevant events in the same transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn save_project_with_events(
        &self,
        project: Project,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<Project, ApplicationError>;

    /// Persist a member, grant one permission, and record `MemberAdded` in the same transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn save_member_with_permission_and_event(
        &self,
        member: ProjectMember,
        resource_name: &str,
        permission: &str,
        member_limit: u32,
        event: Box<dyn DomainEvent>,
    ) -> Result<ProjectMember, ApplicationError>;

    /// Restore a membership in grace or insert a new one, then grant only
    /// the requested permission and record `MemberAdded` with the persisted id.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn restore_or_insert_member_with_permission_and_event(
        &self,
        member: ProjectMember,
        resource_name: &str,
        permission: &str,
        member_limit: u32,
        added_by: Uuid,
    ) -> Result<ProjectMember, ApplicationError>;

    /// Persist a project deletion and its `AuthZ` events in one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn delete_project_with_events(
        &self,
        project: Project,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(), ApplicationError>;

    /// Replace a member's grants and record events in one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn replace_member_permissions_with_events(
        &self,
        member: ProjectMember,
        grants: &[(String, String)],
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<ProjectMember, ApplicationError>;

    /// Soft-delete a member and record events in one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn remove_member_with_events(
        &self,
        member: ProjectMember,
        grace_period_days: i64,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(), ApplicationError>;

    /// Grant one permission and record events in one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn grant_permission_with_events(
        &self,
        member: ProjectMember,
        resource_name: &str,
        permission: &str,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<ProjectMember, ApplicationError>;

    /// Revoke one permission and record events in one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn revoke_permission_with_events(
        &self,
        member: ProjectMember,
        role_permission_id: uuid::Uuid,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(), ApplicationError>;

    /// Transfer ownership, persist project `owner_id`, and record events.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn transfer_ownership_with_events(
        &self,
        project: Project,
        current_owner: ProjectMember,
        new_owner: ProjectMember,
        personal_project_limit: u32,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(Project, ProjectMember, ProjectMember), ApplicationError>;

    /// Persist a component and record events while holding the project lock.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn save_component_with_events(
        &self,
        project_id: uuid::Uuid,
        component: ProjectComponent,
        create_acl: bool,
        attach: ManagedBindingAttach,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<ProjectComponent, ApplicationError>;

    /// Delete a component, its ACL resource, and record events.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if persistence or event recording fails.
    async fn delete_component_with_events(
        &self,
        project_id: uuid::Uuid,
        component_id: uuid::Uuid,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(), ApplicationError>;
}

/// Application use cases for projects.
#[async_trait]
pub trait ProjectUseCase: Send + Sync {
    /// Use the authenticated project editor's current organization protection.
    ///
    /// # Errors
    /// Returns an error when access, the source record or current custody cannot be verified.
    async fn private_content(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
        action: &crate::MaterialAction,
    ) -> Result<crate::MaterialResponse, ApplicationError>;

    /// Create a project.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if validation or persistence fails.
    async fn create_project(
        &self,
        request: &CreateProjectRequest,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError>;

    /// Get a project summary.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the project is missing.
    async fn get_project(
        &self,
        project_id: Uuid,
        actor: Option<&PrincipalRef>,
    ) -> Result<ProjectResponse, ApplicationError>;

    /// Get a project with components.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the project is missing.
    async fn get_project_detail(
        &self,
        project_id: Uuid,
        actor: Option<&PrincipalRef>,
    ) -> Result<ProjectDetailResponse, ApplicationError>;

    /// Update project metadata.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the update is forbidden or persistence fails.
    async fn update_project(
        &self,
        project_id: Uuid,
        request: &UpdateProjectRequest,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError>;

    /// Delete a project.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the delete is forbidden or persistence fails.
    async fn delete_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<(), ApplicationError>;

    /// List projects matching the given filters.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the listing fails.
    async fn list_projects(
        &self,
        owner_type: Option<OwnerType>,
        owner_id: Option<Uuid>,
        status: Option<ProjectStatus>,
        search: Option<String>,
        actor: Option<&PrincipalRef>,
        pagination: &PaginationRequest,
    ) -> Result<ProjectListResponse, ApplicationError>;

    /// Publish a project.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the transition is forbidden or persistence fails.
    async fn publish_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError>;

    /// Archive a project.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the transition is forbidden or persistence fails.
    async fn archive_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError>;

    /// Suspend an active project.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the transition is forbidden or persistence fails.
    async fn suspend_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError>;

    /// Resume a suspended project.
    ///
    /// # Errors
    ///
    /// Returns [`ApplicationError`] if the transition is forbidden or persistence fails.
    async fn resume_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError>;
}

/// Project memberships, permissions and organization lists share the
/// HTTP verifier's exact issuer policy.
pub struct ProjectAccess {
    pub policy: Arc<PrincipalPolicy>,
    pub checker: Arc<dyn PermissionChecker>,
}

impl ProjectAccess {
    fn subject(&self, actor: &PrincipalRef) -> Result<Subject, ApplicationError> {
        // Local memberships and owner columns have platform UUID semantics.
        // Reject an incompatible authority before either lookup or projection.
        let denied = |_| ProjectUseCaseImpl::permission_denied("Platform membership required");
        self.policy.platform_user_id(actor).map_err(denied)?;
        Subject::from_principal(actor.clone(), &self.policy).map_err(denied)
    }
}

/// Default [`ProjectUseCase`] implementation.
pub struct ProjectUseCaseImpl {
    organization_budget: Option<crate::organization_budget::SharedBudget>,
    project_service: Arc<dyn ProjectService>,
    component_service: Arc<dyn ComponentService>,
    member_service: Arc<dyn MemberService>,
    permission_service: Arc<dyn PermissionService>,
    event_publisher: Arc<dyn EventPublisher<DomainError>>,
    business_config: BusinessConfig,
    project_authorization_uow: Option<Arc<dyn ProjectAuthorizationUnitOfWork>>,
    access: ProjectAccess,
    org_scope: Arc<dyn OrgScopeLookup>,
    directory: Option<Arc<dyn OrganizationDirectory>>,
    custody: Option<Arc<dyn manifesto_domain::ProjectCustody>>,
    publications: Option<super::ProjectPublications>,
    lifecycle_repo: Option<
        Arc<dyn manifesto_domain::port::repository::account_lifecycle::ProjectLifecycleRepository>,
    >,
}

impl ProjectUseCaseImpl {
    /// Create a project use case without a dedicated creation unit of work.
    pub fn new(
        project_service: Arc<dyn ProjectService>,
        component_service: Arc<dyn ComponentService>,
        member_service: Arc<dyn MemberService>,
        permission_service: Arc<dyn PermissionService>,
        event_publisher: Arc<dyn EventPublisher<DomainError>>,
        business_config: BusinessConfig,
        access: ProjectAccess,
    ) -> Self {
        Self {
            organization_budget: None,
            project_service,
            component_service,
            member_service,
            permission_service,
            event_publisher,
            business_config,
            project_authorization_uow: None,
            access,
            org_scope: Arc::new(NoopOrgScopeLookup),
            directory: None,
            custody: None,
            publications: None,
            lifecycle_repo: None,
        }
    }

    /// Attach lifecycle repository for STORY-016 private-material author tracking and erasure placeholders.
    #[must_use]
    pub fn with_lifecycle_repo(
        mut self,
        repo: Arc<
            dyn manifesto_domain::port::repository::account_lifecycle::ProjectLifecycleRepository,
        >,
    ) -> Self {
        self.lifecycle_repo = Some(repo);
        self
    }

    /// Require shared budget after resolving an authorized organization owner.
    #[must_use]
    pub fn with_organization_budget(
        mut self,
        budget: crate::organization_budget::SharedBudget,
    ) -> Self {
        self.organization_budget = Some(budget);
        self
    }

    /// Resolve organization withdrawal and mapped permissions on the current scope.
    #[must_use]
    pub fn with_directory(mut self, directory: Option<Arc<dyn OrganizationDirectory>>) -> Self {
        self.directory = directory;
        self
    }

    async fn scope_listing(
        &self,
        filters: &mut ProjectListFilters,
        actor: Option<&PrincipalRef>,
    ) -> Result<(), ApplicationError> {
        let (Some(directory), Some(actor)) = (&self.directory, actor) else {
            return Ok(());
        };
        if filters.owner_type == Some(OwnerType::Personal) {
            return Ok(());
        }
        let filters_ref: &ProjectListFilters = filters;
        let scope = resolve_directory_scope(
            filters_ref.owner_id,
            directory.as_ref(),
            actor,
            |after| async move {
                self.project_service
                    .organization_owners(filters_ref, after)
                    .await
                    .map_err(ApplicationError::from)
            },
        )
        .await?;
        filters.directory = Some(Arc::new(scope));
        Ok(())
    }

    async fn decision(
        &self,
        project: &Project,
        actor: Option<&PrincipalRef>,
        action: Permission,
    ) -> Result<DirectoryVerdict, ApplicationError> {
        let (Some(directory), Some(actor)) = (&self.directory, actor) else {
            return Ok(DirectoryVerdict::Independent);
        };
        if project.owner_type != OwnerType::Organization {
            return Ok(DirectoryVerdict::Independent);
        }
        let verdict = directory
            .decision(project.owner_id, actor, Some(project.id), action)
            .await?;
        if verdict == DirectoryVerdict::Mapped && project.status == ProjectStatus::Suspended {
            return Ok(DirectoryVerdict::Independent);
        }
        Ok(verdict)
    }

    async fn read_project(
        &self,
        project: &Project,
        actor: Option<&PrincipalRef>,
    ) -> Result<(), ApplicationError> {
        let subject = actor.map(|p| self.access.subject(p)).transpose()?;
        match self.decision(project, actor, Permission::Read).await? {
            DirectoryVerdict::Denied => {
                Err(Self::permission_denied("Organization access withdrawn"))
            }
            DirectoryVerdict::Mapped => Ok(()),
            DirectoryVerdict::Independent => {
                enforce_world_read_or_principal(
                    project,
                    subject.as_ref(),
                    &self.member_service,
                    &self.access.checker,
                )
                .await
            }
        }
    }

    /// Persist project creation through a dedicated unit of work.
    #[must_use]
    pub fn with_project_authorization_uow(
        mut self,
        project_authorization_uow: Arc<dyn ProjectAuthorizationUnitOfWork>,
    ) -> Self {
        self.project_authorization_uow = Some(project_authorization_uow);
        self
    }

    /// Resolve org list scopes from stored `OpenFGA` tuples.
    #[must_use]
    pub fn with_org_scope(mut self, org_scope: Arc<dyn OrgScopeLookup>) -> Self {
        self.org_scope = org_scope;
        self
    }

    async fn persist_project_with_authz_events(
        &self,
        project: Project,
        authz_events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<Project, ApplicationError> {
        if let Some(uow) = &self.project_authorization_uow {
            return uow.save_project_with_events(project, authz_events).await;
        }
        let updated = self.project_service.update_project(project).await?;
        for event in authz_events {
            self.event_publisher.publish(event.as_ref()).await?;
        }
        Ok(updated)
    }

    fn project_to_response(project: &Project) -> ProjectResponse {
        ProjectResponse {
            id: project.id,
            name: project.name.clone(),
            description: project.description.clone(),
            status: project.status.as_str().to_string(),
            owner_type: project.owner_type.as_str().to_string(),
            owner_id: project.owner_id,
            created_by: project.created_by,
            visibility: project.visibility.as_str().to_string(),
            archive_reason: project.archive_reason.clone(),
            created_by_label: project.created_by_erased.then(|| {
                manifesto_domain::port::repository::account_lifecycle::DELETED_ACCOUNT_LABEL
                    .to_owned()
            }),
            created_at: project.created_at,
            updated_at: project.updated_at,
            published_at: project.published_at,
        }
    }

    fn configured_page_size(&self, pagination: &PaginationRequest) -> u32 {
        pagination.page_size_with_defaults(
            self.business_config.default_page_size,
            self.business_config.max_page_size,
        )
    }

    fn validate_project_lengths(
        &self,
        name: Option<&str>,
        description: &FieldUpdate<Option<String>>,
    ) -> Result<(), ApplicationError> {
        if let Some(name) = name {
            if name.len() > self.business_config.project_name_max_length {
                return Err(ApplicationError::Validation(format!(
                    "Project name cannot exceed {} characters",
                    self.business_config.project_name_max_length
                )));
            }
        }
        if let FieldUpdate::Set(Some(description)) = description {
            if description.len() > self.business_config.project_description_max_length {
                return Err(ApplicationError::Validation(format!(
                    "Project description cannot exceed {} characters",
                    self.business_config.project_description_max_length
                )));
            }
        }

        Ok(())
    }

    async fn enforce_project_quota(
        &self,
        owner_type: OwnerType,
        owner_id: Uuid,
    ) -> Result<(), ApplicationError> {
        let current_count = self
            .project_service
            .count_projects_by_owner(owner_type, owner_id)
            .await?;

        let limit = match owner_type {
            OwnerType::Personal => self.business_config.max_projects_per_user,
            OwnerType::Organization => self.business_config.max_projects_per_org,
        };

        if current_count >= i64::from(limit) {
            return Err(ApplicationError::Validation(format!(
                "Project quota exceeded for {} owner {}",
                owner_type.as_str(),
                owner_id
            )));
        }

        Ok(())
    }

    fn permission_denied(message: &str) -> ApplicationError {
        ApplicationError::from(DomainError::permission_denied(message))
    }

    fn reject_already_in_status(
        project: &Project,
        target: ProjectStatus,
    ) -> Result<(), ApplicationError> {
        if project.status == target {
            return Err(ApplicationError::Validation(format!(
                "Project is already {}",
                target.as_str()
            )));
        }
        Ok(())
    }

    async fn require_edit(
        &self,
        project: &Project,
        actor: &PrincipalRef,
    ) -> Result<(), ApplicationError> {
        let subject = self.access.subject(actor)?;
        match self
            .decision(project, Some(actor), Permission::Write)
            .await?
        {
            DirectoryVerdict::Denied => {
                Err(Self::permission_denied("Organization access withdrawn"))
            }
            DirectoryVerdict::Mapped => Ok(()),
            DirectoryVerdict::Independent => {
                require_project_mutation_actor(
                    project,
                    &subject,
                    &self.member_service,
                    &self.access.checker,
                )
                .await
            }
        }
    }

    async fn owner_for_create(
        &self,
        actor: &PrincipalRef,
        request: &CreateProjectRequest,
    ) -> Result<(OwnerType, Uuid), ApplicationError> {
        let subject = self.access.subject(actor)?;
        let kind = OwnerType::from_str(&request.owner_type)?;
        if kind == OwnerType::Personal {
            return Ok((kind, actor.subject));
        }
        let owner = request.owner_id.ok_or_else(|| {
            ApplicationError::Validation("owner_id required for organization projects".into())
        })?;
        if !self.organization_write(actor, subject, owner).await? {
            return Err(Self::permission_denied(
                "Not a writer on the target organization",
            ));
        }
        crate::organization_budget::admit_owner_write(
            self.organization_budget.as_ref(),
            kind,
            owner,
        )
        .await?;
        Ok((kind, owner))
    }

    async fn organization_write(
        &self,
        actor: &PrincipalRef,
        subject: Subject,
        org: Uuid,
    ) -> Result<bool, ApplicationError> {
        if let Some(directory) = &self.directory {
            match directory
                .decision(org, actor, None, Permission::Write)
                .await?
            {
                DirectoryVerdict::Denied => return Ok(false),
                DirectoryVerdict::Mapped => return Ok(true),
                DirectoryVerdict::Independent => (),
            }
        }
        self.access
            .checker
            .check(
                subject,
                Permission::Write,
                ResourceRef::new("organization", org),
            )
            .await
            .map_err(ApplicationError::from)
    }

    async fn require_admin_on_project(
        &self,
        actor: &PrincipalRef,
        project_id: Uuid,
    ) -> Result<(), ApplicationError> {
        let allowed = self
            .access
            .checker
            .check(
                self.access.subject(actor)?,
                Permission::Admin,
                ResourceRef::new("project", project_id),
            )
            .await
            .map_err(ApplicationError::from)?;
        if !allowed {
            return Err(Self::permission_denied(
                "Admin required to change public visibility",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl ProjectUseCase for ProjectUseCaseImpl {
    async fn private_content(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
        action: &crate::MaterialAction,
    ) -> Result<crate::MaterialResponse, ApplicationError> {
        self.materials(project_id, actor)
            .await?
            .execute(action)
            .await
    }

    async fn create_project(
        &self,
        request: &CreateProjectRequest,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError> {
        let user_id = actor.subject;
        let (owner_type, owner_id) = self.owner_for_create(actor, request).await?;

        let visibility = request
            .visibility
            .as_ref()
            .map(|v| Visibility::from_str(v))
            .transpose()
            .map_err(ApplicationError::from)?
            .unwrap_or(Visibility::Private);

        self.validate_project_lengths(
            Some(request.name.as_str()),
            &FieldUpdate::Set(request.description.clone()),
        )?;
        self.enforce_project_quota(owner_type, owner_id).await?;

        // Build project using domain entity builder
        let mut project = Project::builder()
            .name(request.name.clone())
            .description(request.description.clone())
            .owner_type(owner_type)
            .owner_id(owner_id)
            .created_by(user_id)
            .visibility(visibility)
            .build()
            .map_err(ApplicationError::from)?;
        let content = self.protect(&mut project, actor).await?;

        let mut owner_member =
            ProjectMember::new(project.id, user_id, MemberSource::Direct, Some(user_id));
        owner_member.is_owner = true;

        let project_created_event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
            project.id,
            project.name.clone(),
            project.owner_type.as_str().to_string(),
            project.owner_id,
            user_id,
            project.visibility.as_str().to_string(),
            project.created_at,
        ));

        let created_project =
            if let Some(project_authorization_uow) = &self.project_authorization_uow {
                project_authorization_uow
                    .create_project_with_owner_permissions(
                        project,
                        owner_member,
                        &["project", "component", "member"],
                        project_created_event.into(),
                    )
                    .await
                    .map(|(saved, _)| saved)
            } else {
                // Create project through service
                let created_project = self.project_service.create_project(project).await?;

                let owner_member = self.member_service.add_member(owner_member).await?;

                for resource in ["project", "component", "member"] {
                    let role_permission = self
                        .permission_service
                        .get_or_create_role_permission(created_project.id, resource, "owner")
                        .await?;
                    let role_permission_id = role_permission.id.ok_or_else(|| {
                        ApplicationError::Internal(format!(
                            "Missing role permission ID for owner resource '{resource}'"
                        ))
                    })?;

                    self.permission_service
                        .grant_permission_to_member(&owner_member.id, &role_permission_id)
                        .await?;
                }

                let domain_ev: Box<dyn DomainEvent> = project_created_event.into();
                self.event_publisher.publish(domain_ev.as_ref()).await?;

                Ok(created_project)
            };

        self.finish_protected_write(created_project, content).await
    }

    async fn get_project(
        &self,
        project_id: Uuid,
        actor: Option<&PrincipalRef>,
    ) -> Result<ProjectResponse, ApplicationError> {
        let project = self.project_service.get_project(&project_id).await?;
        self.readable(&project, actor).await
    }

    async fn get_project_detail(
        &self,
        project_id: Uuid,
        actor: Option<&PrincipalRef>,
    ) -> Result<ProjectDetailResponse, ApplicationError> {
        let project = self.project_service.get_project(&project_id).await?;
        let response = self.readable(&project, actor).await?;
        let subject = actor.map(|p| self.access.subject(p)).transpose()?;

        // Get components from component service
        let domain_components = self.component_service.list_components(&project_id).await?;
        let mut components = Vec::new();
        for c in domain_components {
            if caller_can_read_component(
                &project,
                c.id,
                subject.as_ref(),
                &self.member_service,
                &self.access.checker,
            )
            .await?
            {
                components.push(ComponentResponse {
                    id: c.id,
                    component_type: c.component_type.clone(),
                    status: c.status.as_str().to_string(),
                    added_at: c.added_at,
                    configured_at: c.configured_at,
                    activated_at: c.activated_at,
                    disabled_at: c.disabled_at,
                });
            }
        }

        // Get member count
        let member_count = self
            .member_service
            .count_active_members(&project_id)
            .await?;

        Ok(ProjectDetailResponse {
            project: response,
            components,
            member_count,
        })
    }

    async fn update_project(
        &self,
        project_id: Uuid,
        request: &UpdateProjectRequest,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError> {
        let user_id = actor.subject;
        let mut project = self.project_service.get_project(&project_id).await?;
        self.for_edit(&mut project, actor).await?;
        let old_visibility = project.visibility;

        let visibility = request
            .visibility
            .as_ref()
            .map(|v| Visibility::from_str(v))
            .transpose()
            .map_err(ApplicationError::from)?;

        if let Some(new_visibility) = visibility {
            if old_visibility != new_visibility {
                self.require_admin_on_project(actor, project_id).await?;
            }
        }

        self.validate_project_lengths(request.name.as_deref(), &request.description)?;

        // Track which fields are being updated
        let mut updated_fields = Vec::new();
        if request.name.is_some() {
            updated_fields.push("name".to_string());
        }
        if matches!(request.description, FieldUpdate::Set(_)) {
            updated_fields.push("description".to_string());
        }
        if request.visibility.is_some() {
            updated_fields.push("visibility".to_string());
        }

        project
            .update_metadata(
                request.name.clone(),
                request.description.clone(),
                visibility,
                None,
                None,
            )
            .map_err(ApplicationError::from)?;

        let content = self.protect(&mut project, actor).await?;
        let mut authz_events: Vec<Box<dyn DomainEvent>> = Vec::new();
        if let Some(new_visibility) = visibility {
            if old_visibility != new_visibility {
                let visibility_event = ManifestoDomainEvent::ProjectVisibilityChanged(
                    ProjectVisibilityChangedEvent::new(
                        project.id,
                        project.owner_type.as_str().to_string(),
                        project.owner_id,
                        old_visibility.as_str().to_string(),
                        new_visibility.as_str().to_string(),
                        user_id,
                        Utc::now(),
                    )
                    .with_visibility_revision(project.revision),
                );
                authz_events.push(visibility_event.into());
            }
        }

        authz_events.push(
            ManifestoDomainEvent::ProjectUpdated(ProjectUpdatedEvent::new(
                project.id,
                project.name.clone(),
                updated_fields,
                user_id,
                Utc::now(),
            ))
            .into(),
        );

        let updated_project = self
            .persist_project_with_authz_events(project, authz_events)
            .await;
        self.finish_protected_write(updated_project, content).await
    }

    async fn delete_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<(), ApplicationError> {
        let user_id = actor.subject;
        let project = self.project_service.get_project(&project_id).await?;
        drop(self.lifecycle_text(&project, actor).await?);
        let members = self
            .member_service
            .list_members(&project_id, None, true, 0, 10_000)
            .await?;
        let components = self.component_service.list_components(&project_id).await?;
        let event = ManifestoDomainEvent::ProjectDeleted(ProjectDeletedEvent::with_authz(
            ProjectDeletedAuthz {
                project_id,
                project_name: project.name.clone(),
                deleted_by: user_id,
                deleted_at: Utc::now(),
                member_user_ids: members.iter().map(|member| member.user_id).collect(),
                component_ids: components.iter().map(|component| component.id).collect(),
                owner_type: Some(project.owner_type.as_str().to_string()),
                owner_id: Some(project.owner_id),
            },
        ));
        if let Some(uow) = &self.project_authorization_uow {
            uow.delete_project_with_events(project, vec![event.into()])
                .await?;
        } else {
            self.project_service.delete_project(&project_id).await?;
            let domain_ev: Box<dyn DomainEvent> = event.into();
            self.event_publisher.publish(domain_ev.as_ref()).await?;
        }
        Ok(())
    }

    async fn list_projects(
        &self,
        owner_type: Option<OwnerType>,
        owner_id: Option<Uuid>,
        status: Option<ProjectStatus>,
        search: Option<String>,
        actor: Option<&PrincipalRef>,
        pagination: &PaginationRequest,
    ) -> Result<ProjectListResponse, ApplicationError> {
        let subject = actor.map(|p| self.access.subject(p)).transpose()?;
        let page = pagination.page();
        let page_size = self.configured_page_size(pagination).max(1);

        let (org_viewer_ids, org_admin_ids) = if let Some(ref subject) = subject {
            let (viewer, admin) = tokio::try_join!(
                self.org_scope.org_ids_where_viewer(subject),
                self.org_scope.org_ids_where_admin(subject),
            )?;
            (viewer, admin)
        } else {
            (Vec::new(), Vec::new())
        };

        let mut filters = ProjectListFilters {
            owner_type,
            owner_id,
            status,
            search: None,
            viewer_user_id: subject.map(|s| s.user_id),
            org_viewer_ids,
            org_admin_ids,
            directory: None,
            page,
            page_size,
        };

        let term = search.as_deref().filter(|value| !value.is_empty());
        if term.is_some_and(|s| s.len() > 255) {
            return Err(ApplicationError::Validation(
                "Search term is too long".into(),
            ));
        }
        self.scope_listing(&mut filters, actor).await?;
        self.authorized_page(filters, actor, term).await
    }

    async fn publish_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError> {
        let user_id = actor.subject;
        let mut project = self.project_service.get_project(&project_id).await?;
        let content = self.lifecycle_text(&project, actor).await?;
        self.project_service.validate_publish(&project_id).await?;
        Self::reject_already_in_status(&project, ProjectStatus::Active)?;

        project
            .transition_status(ProjectStatus::Active)
            .map_err(ApplicationError::from)?;

        let event = ManifestoDomainEvent::ProjectPublished(ProjectPublishedEvent::new(
            project.id,
            project.name.clone(),
            user_id,
            project.published_at.unwrap_or_else(Utc::now),
        ));
        let published_project = self
            .persist_project_with_authz_events(project, vec![event.into()])
            .await?;

        Ok(Self::response(&published_project, content))
    }

    async fn archive_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError> {
        let user_id = actor.subject;
        let mut project = self.project_service.get_project(&project_id).await?;
        let content = self.lifecycle_text(&project, actor).await?;
        Self::reject_already_in_status(&project, ProjectStatus::Archived)?;

        project
            .transition_status(ProjectStatus::Archived)
            .map_err(ApplicationError::from)?;
        let now = Utc::now();
        project.archive_reason = Some("independent".to_owned());
        project.archived_at = Some(now);
        project.archived_by_user_id = Some(user_id);
        project.archived_by_issuer = Some(actor.issuer.clone());

        let event = ManifestoDomainEvent::ProjectArchived(
            ProjectArchivedEvent::new(
                project.id,
                project.name.clone(),
                project.owner_type.as_str().to_string(),
                project.owner_id,
                user_id,
                now,
            )
            .with_lifecycle_revision(project.revision)
            .with_archive_reason("independent"),
        );
        let archived_project = self
            .persist_project_with_authz_events(project, vec![event.into()])
            .await?;

        Ok(Self::response(&archived_project, content))
    }

    async fn suspend_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError> {
        let user_id = actor.subject;
        let mut project = self.project_service.get_project(&project_id).await?;
        let content = self.lifecycle_text(&project, actor).await?;
        Self::reject_already_in_status(&project, ProjectStatus::Suspended)?;
        project
            .transition_status(ProjectStatus::Suspended)
            .map_err(ApplicationError::from)?;
        let event = ManifestoDomainEvent::ProjectSuspended(
            ProjectSuspendedEvent::new(
                project.id,
                project.name.clone(),
                project.owner_type.as_str().to_string(),
                project.owner_id,
                project.visibility.as_str().to_string(),
                user_id,
                Utc::now(),
            )
            .with_lifecycle_revision(project.revision),
        );
        let suspended = self
            .persist_project_with_authz_events(project, vec![event.into()])
            .await?;
        Ok(Self::response(&suspended, content))
    }

    async fn resume_project(
        &self,
        project_id: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectResponse, ApplicationError> {
        let user_id = actor.subject;
        let mut project = self.project_service.get_project(&project_id).await?;
        let content = self.lifecycle_text(&project, actor).await?;
        Self::reject_already_in_status(&project, ProjectStatus::Active)?;
        project
            .transition_status(ProjectStatus::Active)
            .map_err(ApplicationError::from)?;
        let event = ManifestoDomainEvent::ProjectResumed(
            ProjectResumedEvent::new(
                project.id,
                project.name.clone(),
                project.owner_type.as_str().to_string(),
                project.owner_id,
                project.visibility.as_str().to_string(),
                user_id,
                Utc::now(),
            )
            .with_lifecycle_revision(project.revision),
        );
        let resumed = self
            .persist_project_with_authz_events(project, vec![event.into()])
            .await?;
        Ok(Self::response(&resumed, content))
    }
}

async fn resolve_directory_scope<F, Fut>(
    targeted_owner_id: Option<Uuid>,
    directory: &dyn OrganizationDirectory,
    actor: &PrincipalRef,
    mut next_owners: F,
) -> Result<manifesto_domain::ProjectReadScope, ApplicationError>
where
    F: FnMut(Option<Uuid>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Uuid>, ApplicationError>>,
{
    let mut scope = manifesto_domain::ProjectReadScope::new();
    if let Some(owner_id) = targeted_owner_id {
        if !owner_id.is_nil() {
            if let Ok(batch_scope) = directory.project_reads_batch(&[owner_id], actor).await {
                scope.extend(batch_scope);
            }
        }
        return Ok(scope);
    }
    let mut after = None;
    loop {
        let owners = next_owners(after).await?;
        let last = owners.len() < manifesto_domain::OWNER_BATCH;
        validate_owner_batch_order(&mut after, &owners)?;
        if !owners.is_empty() {
            // Resolve the entire owner batch in one round trip. An unavailable
            // or withdrawn organization contributes neither a project nor a count.
            if let Ok(batch_scope) = directory.project_reads_batch(&owners, actor).await {
                scope.extend(batch_scope);
            }
        }
        if last {
            break;
        }
    }
    Ok(scope)
}

fn validate_owner_batch_order(
    after: &mut Option<Uuid>,
    owners: &[Uuid],
) -> Result<(), ApplicationError> {
    for &org in owners {
        if after.is_some_and(|id| id >= org) {
            return Err(DomainError::internal_error("Invalid owner order").into());
        }
        *after = Some(org);
    }
    Ok(())
}

#[cfg(test)]
mod batch_directory_tests {
    use super::validate_owner_batch_order;
    use async_trait::async_trait;
    use manifesto_domain::port::{DirectoryVerdict, OrganizationDirectory};
    use rustycog::core::error::DomainError;
    use rustycog::permission::{Permission, PrincipalRef};
    use std::collections::BTreeSet;
    use uuid::Uuid;

    struct StubDirectory {
        allowed: Uuid,
        project: Uuid,
        failing: Uuid,
    }

    #[async_trait]
    impl OrganizationDirectory for StubDirectory {
        async fn project_reads(
            &self,
            organization: Uuid,
            _actor: &PrincipalRef,
        ) -> Result<Option<BTreeSet<Uuid>>, DomainError> {
            if organization == self.allowed {
                Ok(Some(BTreeSet::from([self.project])))
            } else if organization == self.failing {
                Err(DomainError::internal_error("unavailable"))
            } else {
                Ok(None)
            }
        }

        async fn decision(
            &self,
            _organization: Uuid,
            _actor: &PrincipalRef,
            _project: Option<Uuid>,
            _action: Permission,
        ) -> Result<DirectoryVerdict, DomainError> {
            Ok(DirectoryVerdict::Independent)
        }
    }

    #[tokio::test]
    async fn default_project_reads_batch_preserves_admitted_and_skips_withdrawn_or_failing() {
        let allowed = Uuid::new_v4();
        let project = Uuid::new_v4();
        let withdrawn = Uuid::new_v4();
        let failing = Uuid::new_v4();
        let actor = PrincipalRef::new("https://iam.test", Uuid::new_v4()).expect("actor");
        let dir = StubDirectory {
            allowed,
            project,
            failing,
        };
        let scope = dir
            .project_reads_batch(&[allowed, withdrawn, failing], &actor)
            .await
            .expect("batch");
        assert_eq!(scope.len(), 1);
        assert_eq!(scope.get(&allowed), Some(&BTreeSet::from([project])));

        let mut cursor = None;
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert!(validate_owner_batch_order(&mut cursor, &[a, b]).is_ok());
        assert_eq!(cursor, Some(b));
        assert!(validate_owner_batch_order(&mut cursor, &[a]).is_err());
    }

    #[tokio::test]
    async fn targeted_owner_id_scopes_directory_directly_without_scanning_owners() {
        let allowed = Uuid::new_v4();
        let project = Uuid::new_v4();
        let actor = PrincipalRef::new("https://iam.test", Uuid::new_v4()).expect("actor");
        let dir = StubDirectory {
            allowed,
            project,
            failing: Uuid::new_v4(),
        };
        let scope = super::resolve_directory_scope(Some(allowed), &dir, &actor, |_| async {
            panic!("targeted owner_id must not scan organization_owners under SECURITY DEFINER");
        })
        .await
        .expect("targeted scope");
        assert_eq!(scope.get(&allowed), Some(&BTreeSet::from([project])));

        let empty = super::resolve_directory_scope(Some(Uuid::nil()), &dir, &actor, |_| async {
            panic!("nil owner_id must not scan organization_owners");
        })
        .await
        .expect("nil scope");
        assert!(empty.is_empty());

        let unfiltered = super::resolve_directory_scope(None, &dir, &actor, |after| {
            let owners = if after.is_none() {
                vec![allowed]
            } else {
                Vec::new()
            };
            async move { Ok(owners) }
        })
        .await
        .expect("unfiltered scope");
        assert_eq!(unfiltered.get(&allowed), Some(&BTreeSet::from([project])));
    }
}
