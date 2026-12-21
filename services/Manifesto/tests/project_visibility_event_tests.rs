use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manifesto_application::{
    ApplicationError, ProjectUseCase, ProjectUseCaseImpl, UpdateProjectRequest,
};
use manifesto_configuration::BusinessConfig;
use manifesto_domain::{
    entity::{
        Permission, Project, ProjectComponent, ProjectMember, ProjectMemberRolePermission,
        Resource, RolePermission,
    },
    port::ProjectListFilters,
    service::{ComponentService, MemberService, PermissionService, ProjectService},
    value_objects::{FieldUpdate, MemberSource, OwnerType, ProjectStatus, Visibility},
};
use rustycog::core::error::DomainError;
use rustycog::events::{DomainEvent, EventPublisher};
use rustycog::permission::{
    InMemoryPermissionChecker, Permission as FgaPermission, ResourceRef, Subject,
};
use uuid::Uuid;
#[path = "fixtures/custody.rs"]
mod custody;
#[path = "project_visibility_event_tests/organization_admission.rs"]
mod organization_admission;

fn unused<T>(name: &'static str) -> Result<T, DomainError> {
    Err(DomainError::internal_error(name))
}

fn build_project(visibility: Visibility) -> Project {
    let owner_id = Uuid::new_v4();
    Project::builder()
        .name("Visibility Event Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(visibility)
        .status(ProjectStatus::Active)
        .build()
        .expect("test project should be valid")
}

#[derive(Clone)]
struct MemoryProjectService {
    project: Arc<Mutex<Project>>,
    candidates: Vec<Project>,
    publication_checks: Arc<std::sync::atomic::AtomicUsize>,
}

impl MemoryProjectService {
    fn new(project: Project) -> Self {
        Self {
            project: Arc::new(Mutex::new(project)),
            candidates: Vec::new(),
            publication_checks: Arc::default(),
        }
    }
}

#[async_trait]
impl ProjectService for MemoryProjectService {
    async fn get_project(&self, id: &Uuid) -> Result<Project, DomainError> {
        let project = self
            .project
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if &project.id == id {
            Ok(project)
        } else {
            Err(DomainError::entity_not_found("Project", &id.to_string()))
        }
    }

    async fn create_project(&self, _project: Project) -> Result<Project, DomainError> {
        unused("create_project")
    }

    async fn update_project(&self, project: Project) -> Result<Project, DomainError> {
        *self.project.lock().unwrap_or_else(PoisonError::into_inner) = project.clone();
        Ok(project)
    }

    async fn delete_project(&self, _id: &Uuid) -> Result<(), DomainError> {
        unused("delete_project")
    }

    async fn organization_owners(
        &self,
        _: &ProjectListFilters,
        after: Option<Uuid>,
    ) -> Result<Vec<Uuid>, DomainError> {
        let project = self.project.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(
            (after.is_none() && project.owner_type == OwnerType::Organization)
                .then_some(project.owner_id)
                .into_iter()
                .collect(),
        )
    }

    async fn list_projects(
        &self,
        filters: ProjectListFilters,
    ) -> Result<Vec<Project>, DomainError> {
        if !self.candidates.is_empty() {
            return Ok(self
                .candidates
                .iter()
                .skip((filters.page * filters.page_size) as usize)
                .take(filters.page_size as usize)
                .cloned()
                .collect());
        }
        let project = self.project.lock().unwrap_or_else(PoisonError::into_inner);
        let admitted = filters
            .directory
            .as_ref()
            .and_then(|owners| owners.get(&project.owner_id));
        let visible = admitted.is_some_and(|ids| {
            filters.viewer_user_id == Some(project.created_by)
                || (project.status != ProjectStatus::Suspended && ids.contains(&project.id))
        });
        Ok((filters.page == 0 && visible)
            .then(|| project.clone())
            .into_iter()
            .collect())
    }

    async fn count_projects(&self, mut filters: ProjectListFilters) -> Result<i64, DomainError> {
        if !self.candidates.is_empty() {
            return Ok(i64::try_from(self.candidates.len()).unwrap());
        }
        filters.page = 0;
        Ok(i64::from(!self.list_projects(filters).await?.is_empty()))
    }

    async fn count_projects_by_owner(
        &self,
        _owner_type: OwnerType,
        _owner_id: Uuid,
    ) -> Result<i64, DomainError> {
        unused("count_projects_by_owner")
    }

    async fn validate_publish(&self, _project_id: &Uuid) -> Result<(), DomainError> {
        self.publication_checks
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

#[path = "project_visibility_event_tests/listing.rs"]
mod listing;

struct UnusedComponentService;

#[async_trait]
impl ComponentService for UnusedComponentService {
    async fn get_component(&self, _id: &Uuid) -> Result<ProjectComponent, DomainError> {
        unused("get_component")
    }

    async fn get_component_by_type(
        &self,
        _project_id: &Uuid,
        _component_type: &str,
    ) -> Result<ProjectComponent, DomainError> {
        unused("get_component_by_type")
    }

    async fn add_component(
        &self,
        _component: ProjectComponent,
    ) -> Result<ProjectComponent, DomainError> {
        unused("add_component")
    }

    async fn update_component(
        &self,
        _component: ProjectComponent,
    ) -> Result<ProjectComponent, DomainError> {
        unused("update_component")
    }

    async fn remove_component(&self, _id: &Uuid) -> Result<(), DomainError> {
        unused("remove_component")
    }

    async fn list_components(
        &self,
        _project_id: &Uuid,
    ) -> Result<Vec<ProjectComponent>, DomainError> {
        unused("list_components")
    }

    async fn validate_component_type(&self, _component_type: &str) -> Result<(), DomainError> {
        unused("validate_component_type")
    }

    async fn validate_unique_component(
        &self,
        _project_id: &Uuid,
        _component_type: &str,
    ) -> Result<(), DomainError> {
        unused("validate_unique_component")
    }
}

struct OwnerMemberService {
    project_id: Uuid,
    owner_id: Uuid,
    recipient: Option<Uuid>,
}

impl OwnerMemberService {
    const fn for_project(project: &Project) -> Self {
        Self {
            project_id: project.id,
            owner_id: project.created_by,
            recipient: None,
        }
    }

    fn owner_member(&self) -> ProjectMember {
        let mut member = ProjectMember::new(
            self.project_id,
            self.owner_id,
            MemberSource::Direct,
            Some(self.owner_id),
        );
        member.is_owner = true;
        member
    }
}

#[async_trait]
impl MemberService for OwnerMemberService {
    async fn get_member(
        &self,
        project_id: Uuid,
        user_id: Uuid,
    ) -> Result<ProjectMember, DomainError> {
        if project_id == self.project_id && user_id == self.owner_id {
            Ok(self.owner_member())
        } else if project_id == self.project_id && self.recipient == Some(user_id) {
            Ok(ProjectMember::new(
                project_id,
                user_id,
                MemberSource::Direct,
                None,
            ))
        } else {
            Err(DomainError::entity_not_found(
                "ProjectMember",
                &user_id.to_string(),
            ))
        }
    }

    async fn add_member(&self, _member: ProjectMember) -> Result<ProjectMember, DomainError> {
        unused("add_member")
    }

    async fn update_member(&self, _member: ProjectMember) -> Result<ProjectMember, DomainError> {
        unused("update_member")
    }

    async fn remove_member(
        &self,
        _project_id: &Uuid,
        _user_id: &Uuid,
        _grace_period_days: Option<i64>,
    ) -> Result<(), DomainError> {
        unused("remove_member")
    }

    async fn list_members(
        &self,
        _project_id: &Uuid,
        _source: Option<MemberSource>,
        _active_only: bool,
        _page: u32,
        _page_size: u32,
    ) -> Result<Vec<ProjectMember>, DomainError> {
        unused("list_members")
    }

    async fn count_active_members(&self, project_id: &Uuid) -> Result<i64, DomainError> {
        Ok(i64::from(*project_id == self.project_id))
    }

    async fn check_member_exists(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<bool, DomainError> {
        Ok(*project_id == self.project_id && *user_id == self.owner_id)
    }
}

struct UnusedPermissionService;

#[async_trait]
impl PermissionService for UnusedPermissionService {
    async fn get_permission_by_level(&self, _level: &str) -> Result<Permission, DomainError> {
        unused("get_permission_by_level")
    }

    async fn get_all_permissions(&self) -> Result<Vec<Permission>, DomainError> {
        unused("get_all_permissions")
    }

    async fn get_resource(&self, _resource_id: &str) -> Result<Resource, DomainError> {
        unused("get_resource")
    }

    async fn get_all_resources(&self) -> Result<Vec<Resource>, DomainError> {
        unused("get_all_resources")
    }

    async fn create_component_type_resource(
        &self,
        _component_type: &str,
    ) -> Result<Resource, DomainError> {
        unused("create_component_type_resource")
    }

    async fn create_component_instance_resource(
        &self,
        _component_id: &Uuid,
    ) -> Result<Resource, DomainError> {
        unused("create_component_instance_resource")
    }

    async fn delete_component_instance_resource(
        &self,
        _component_id: &Uuid,
    ) -> Result<(), DomainError> {
        unused("delete_component_instance_resource")
    }

    async fn delete_resource(&self, _resource_id: &str) -> Result<(), DomainError> {
        unused("delete_resource")
    }

    async fn get_or_create_role_permission(
        &self,
        _project_id: Uuid,
        _resource_name: &str,
        _permission_level: &str,
    ) -> Result<RolePermission, DomainError> {
        unused("get_or_create_role_permission")
    }

    async fn get_role_permissions_for_project(
        &self,
        _project_id: &Uuid,
    ) -> Result<Vec<RolePermission>, DomainError> {
        unused("get_role_permissions_for_project")
    }

    async fn grant_permission_to_member(
        &self,
        _member_id: &Uuid,
        _role_permission_id: &Uuid,
    ) -> Result<ProjectMemberRolePermission, DomainError> {
        unused("grant_permission_to_member")
    }

    async fn revoke_permission_from_member(
        &self,
        _member_id: &Uuid,
        _role_permission_id: &Uuid,
    ) -> Result<(), DomainError> {
        unused("revoke_permission_from_member")
    }

    async fn revoke_all_permissions_from_member(
        &self,
        _member_id: &Uuid,
    ) -> Result<(), DomainError> {
        unused("revoke_all_permissions_from_member")
    }
}

#[derive(Default)]
struct PublisherState {
    event_types: Vec<String>,
}

#[derive(Clone, Default)]
struct RecordingEventPublisher {
    state: Arc<Mutex<PublisherState>>,
}

impl RecordingEventPublisher {
    fn event_types(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .event_types
            .clone()
    }
}

#[async_trait]
impl EventPublisher<DomainError> for RecordingEventPublisher {
    async fn publish(&self, event: &dyn DomainEvent) -> Result<(), DomainError> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .event_types
            .push(event.event_type().to_string());
        Ok(())
    }

    async fn publish_batch(&self, events: &[Box<dyn DomainEvent>]) -> Result<(), DomainError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for event in events {
            state.event_types.push(event.event_type().to_string());
        }
        drop(state);
        Ok(())
    }

    async fn health_check(&self) -> Result<(), DomainError> {
        Ok(())
    }
}

fn usecase(project: &Project, publisher: Arc<RecordingEventPublisher>) -> ProjectUseCaseImpl {
    usecase_with_checker(
        project,
        publisher,
        Arc::new(InMemoryPermissionChecker::default()),
    )
}

fn platform_policy() -> rustycog::permission::PrincipalPolicy {
    rustycog::permission::PrincipalPolicy::new("https://platform.example/iam", false)
        .expect("fixture authority")
}

fn usecase_with_checker(
    project: &Project,
    publisher: Arc<RecordingEventPublisher>,
    checker: Arc<InMemoryPermissionChecker>,
) -> ProjectUseCaseImpl {
    ProjectUseCaseImpl::new(
        Arc::new(MemoryProjectService::new(project.clone())),
        Arc::new(UnusedComponentService),
        Arc::new(OwnerMemberService::for_project(project)),
        Arc::new(UnusedPermissionService),
        publisher,
        BusinessConfig::default(),
        manifesto_application::ProjectAccess {
            checker,
            policy: Arc::new(platform_policy()),
        },
    )
}

fn account(user_id: Uuid) -> rustycog::permission::PrincipalRef {
    rustycog::permission::PrincipalRef::new("https://platform.example/iam", user_id)
        .expect("fixture account")
}

#[tokio::test]
async fn local_owner_membership_requires_the_configured_platform_authority() {
    let project = build_project(Visibility::Private);
    let owner = account(project.created_by);
    let other =
        rustycog::permission::PrincipalRef::new("https://separate.example/iam", owner.subject)
            .expect("separate authority");
    let events = Arc::new(RecordingEventPublisher::default());
    let service = usecase(&project, events.clone());
    assert!(service.get_project(project.id, Some(&owner)).await.is_ok());
    assert!(service.get_project(project.id, Some(&other)).await.is_err());
    let update = UpdateProjectRequest {
        name: Some("Other title".into()),
        description: FieldUpdate::Unchanged,
        visibility: None,
    };
    assert!(service
        .update_project(project.id, &update, &other)
        .await
        .is_err());
    assert_eq!(events.event_types(), [] as [String; 0]);
}

struct ProjectGate {
    organization: Uuid,
    project: Uuid,
    reader: Uuid,
    blocked: Uuid,
}

#[async_trait]
impl manifesto_domain::OrganizationDirectory for ProjectGate {
    async fn project_reads(
        &self,
        org: Uuid,
        actor: &rustycog::permission::PrincipalRef,
    ) -> Result<Option<std::collections::BTreeSet<Uuid>>, DomainError> {
        use manifesto_domain::DirectoryVerdict;
        Ok(
            match self
                .decision(org, actor, Some(self.project), FgaPermission::Read)
                .await?
            {
                DirectoryVerdict::Denied => None,
                DirectoryVerdict::Mapped => Some([self.project].into()),
                DirectoryVerdict::Independent => Some(std::collections::BTreeSet::new()),
            },
        )
    }

    async fn decision(
        &self,
        org: Uuid,
        actor: &rustycog::permission::PrincipalRef,
        project: Option<Uuid>,
        action: FgaPermission,
    ) -> Result<manifesto_domain::DirectoryVerdict, DomainError> {
        use manifesto_domain::DirectoryVerdict;
        assert_eq!(org, self.organization);
        assert_eq!(project, Some(self.project));
        if actor.subject == self.blocked {
            return Ok(DirectoryVerdict::Denied);
        }
        if actor.subject == self.reader
            && actor.issuer == "https://platform.example/iam"
            && action == FgaPermission::Read
        {
            return Ok(DirectoryVerdict::Mapped);
        }
        Ok(DirectoryVerdict::Independent)
    }
}

#[tokio::test]
async fn project_gate_preserves_exact_authority_and_overrides_a_direct_owner() {
    let mut project = build_project(Visibility::Private);
    project.owner_type = OwnerType::Organization;
    project.owner_id = Uuid::new_v4();
    let records = Arc::new(custody::Records::default());
    project.protected = Some(manifesto_domain::entity::project::ProtectedContent {
        record: records.seed(project.owner_id, project.id, &project.name),
        revision: 0,
    });
    project.name = manifesto_domain::entity::project::PROTECTED_LABEL.to_owned();
    let reader = account(Uuid::new_v4());
    let owner = account(project.created_by);
    let gate = Arc::new(ProjectGate {
        organization: project.owner_id,
        project: project.id,
        reader: reader.subject,
        blocked: owner.subject,
    });
    let publisher = Arc::new(RecordingEventPublisher::default());
    let usecase = usecase(&project, publisher.clone())
        .with_directory(Some(gate))
        .with_custody(Some(records.clone()));
    let foreign =
        rustycog::permission::PrincipalRef::new("https://other.example/iam", reader.subject)
            .expect("foreign authority");
    assert!(usecase.get_project(project.id, Some(&reader)).await.is_ok());
    assert!(usecase
        .get_project(project.id, Some(&foreign))
        .await
        .is_err());
    assert!(usecase.get_project(project.id, Some(&owner)).await.is_err());
    assert_eq!(records.reads.load(std::sync::atomic::Ordering::SeqCst), 1);
    let first = manifesto_application::PaginationRequest {
        limit: Some(1),
        cursor: None,
    };
    assert!(usecase
        .list_projects(None, None, None, None, Some(&foreign), &first)
        .await
        .is_err());
    for (actor, total) in [(&reader, 1_i64), (&owner, 0)] {
        let page = manifesto_application::PaginationRequest {
            limit: Some(1),
            cursor: None,
        };
        let listed = usecase
            .list_projects(None, None, None, None, Some(actor), &page)
            .await
            .unwrap();
        assert_eq!(listed.pagination.total_count, Some(total));
        assert_eq!(listed.data.len(), usize::try_from(total).unwrap());
        assert!(!listed.pagination.has_more);
        assert!(listed.pagination.next_cursor.is_none());
    }
    assert_eq!(records.reads.load(std::sync::atomic::Ordering::SeqCst), 2);
    let request = UpdateProjectRequest {
        name: Some("Denied".into()),
        description: FieldUpdate::Unchanged,
        visibility: None,
    };
    for actor in [&reader, &owner] {
        assert!(usecase
            .update_project(project.id, &request, actor)
            .await
            .is_err());
    }
    assert_eq!(publisher.event_types(), [] as [String; 0]);
}

fn admin_checker(user_id: Uuid, project_id: Uuid) -> Arc<InMemoryPermissionChecker> {
    let checker = Arc::new(InMemoryPermissionChecker::default());
    checker.allow(
        Subject::from_principal(account(user_id), &platform_policy()).expect("platform subject"),
        FgaPermission::Admin,
        ResourceRef::new("project", project_id),
    );
    checker
}

#[tokio::test]
async fn update_visibility_flip_emits_visibility_changed_then_updated() {
    let project = build_project(Visibility::Private);
    let publisher = Arc::new(RecordingEventPublisher::default());
    let usecase = usecase_with_checker(
        &project,
        publisher.clone(),
        admin_checker(project.created_by, project.id),
    );

    usecase
        .update_project(
            project.id,
            &UpdateProjectRequest {
                name: None,
                description: FieldUpdate::Unchanged,
                visibility: Some("public".to_string()),
            },
            &account(project.created_by),
        )
        .await
        .expect("visibility flip should succeed");

    assert_eq!(
        publisher.event_types(),
        ["project_visibility_changed", "project_updated"]
    );
}

#[tokio::test]
async fn update_name_only_does_not_emit_visibility_changed() {
    let project = build_project(Visibility::Private);
    let publisher = Arc::new(RecordingEventPublisher::default());
    let usecase = usecase(&project, publisher.clone());

    usecase
        .update_project(
            project.id,
            &UpdateProjectRequest {
                name: Some("Renamed".to_string()),
                description: FieldUpdate::Unchanged,
                visibility: None,
            },
            &account(project.created_by),
        )
        .await
        .expect("name update should succeed");

    assert_eq!(publisher.event_types(), ["project_updated"]);
}

#[tokio::test]
async fn publish_project_does_not_emit_visibility_changed() {
    let mut project = build_project(Visibility::Private);
    project.status = ProjectStatus::Draft;
    let publisher = Arc::new(RecordingEventPublisher::default());
    let usecase = usecase(&project, publisher.clone());

    usecase
        .publish_project(project.id, &account(project.created_by))
        .await
        .expect("publish should succeed");

    assert_eq!(publisher.event_types(), ["project_published"]);
}

#[tokio::test]
async fn update_to_public_without_admin_is_denied() {
    let project = build_project(Visibility::Private);
    let publisher = Arc::new(RecordingEventPublisher::default());
    let usecase = usecase(&project, publisher.clone());

    let result = usecase
        .update_project(
            project.id,
            &UpdateProjectRequest {
                name: None,
                description: FieldUpdate::Unchanged,
                visibility: Some("public".to_string()),
            },
            &account(project.created_by),
        )
        .await;

    match result {
        Err(ApplicationError::Domain(DomainError::PermissionDenied { .. })) => {}
        other => panic!("expected permission denied, got {other:?}"),
    }
    assert_eq!(publisher.event_types(), [] as [String; 0]);
}

#[tokio::test]
async fn get_private_is_denied_for_anonymous_and_allowed_for_owner() {
    let project = build_project(Visibility::Private);
    let publisher = Arc::new(RecordingEventPublisher::default());
    let usecase = usecase(&project, publisher);

    match usecase.get_project(project.id, None).await {
        Err(ApplicationError::Domain(DomainError::PermissionDenied { .. })) => {}
        other => panic!("anonymous private GET should be denied, got {other:?}"),
    }

    let visible = usecase
        .get_project(project.id, Some(&account(project.created_by)))
        .await
        .expect("owner can read their private project");
    assert_eq!(visible.id, project.id);
}

#[tokio::test]
async fn get_public_is_allowed_for_anonymous() {
    let project = build_project(Visibility::Public);
    let publisher = Arc::new(RecordingEventPublisher::default());
    let usecase = usecase(&project, publisher);

    let visible = usecase
        .get_project(project.id, None)
        .await
        .expect("use case allows world-read when visibility is public");
    assert_eq!(visible.visibility, "public");
}
