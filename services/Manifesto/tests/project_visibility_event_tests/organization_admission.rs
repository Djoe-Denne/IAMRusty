use super::*;
use manifesto_application::{
    organization_budget::{Operation, OrganizationBudget, Refusal, Scope},
    CreateProjectRequest, MemberUseCase, MemberUseCaseImpl, TransferOwnershipRequest,
};

#[derive(Default)]
struct Deny(Mutex<Vec<(Scope, Operation)>>);

#[async_trait]
impl OrganizationBudget for Deny {
    async fn charge(&self, scope: Scope, operation: Operation) -> Result<(), Refusal> {
        self.0.lock().unwrap().push((scope, operation));
        Err(Refusal::Exhausted(13))
    }
}

fn refused<T>(result: &Result<T, ApplicationError>) {
    assert!(matches!(
        result,
        Err(ApplicationError::OrganizationBudget(Refusal::Exhausted(13)))
    ));
}

fn members(project: &Project, recipient: Uuid, budget: Arc<Deny>) -> MemberUseCaseImpl {
    let mut members = OwnerMemberService::for_project(project);
    members.recipient = Some(recipient);
    MemberUseCaseImpl::new(
        Arc::new(members),
        Arc::new(MemoryProjectService::new(project.clone())),
        Arc::new(UnusedPermissionService),
        Arc::new(RecordingEventPublisher::default()),
        BusinessConfig::default(),
    )
    .with_organization_budget(budget)
}

#[tokio::test]
async fn organization_creation_waits_for_exact_write_permission_before_charging() {
    let project = build_project(Visibility::Private);
    let budget = Arc::new(Deny::default());
    let checker = Arc::new(InMemoryPermissionChecker::default());
    let events = Arc::new(RecordingEventPublisher::default());
    let usecase = usecase_with_checker(&project, events.clone(), checker.clone())
        .with_organization_budget(budget.clone());
    let actor = account(project.created_by);
    let organization = Uuid::new_v4();
    let request = CreateProjectRequest {
        name: "Synthetic project".into(),
        description: None,
        owner_type: "organization".into(),
        owner_id: Some(organization),
        visibility: None,
    };
    assert!(usecase.create_project(&request, &actor).await.is_err());
    assert!(budget.0.lock().unwrap().is_empty());
    checker.allow(
        Subject::from_principal(actor.clone(), &platform_policy()).unwrap(),
        FgaPermission::Write,
        ResourceRef::new("organization", organization),
    );
    refused(&usecase.create_project(&request, &actor).await);
    assert_eq!(
        *budget.0.lock().unwrap(),
        [(Scope::Organization(organization), Operation::Write)]
    );
    assert_eq!(events.event_types(), Vec::<String>::new());
}

#[tokio::test]
async fn join_requires_an_eligible_new_member_and_transfer_charges_the_current_owner() {
    let mut project = build_project(Visibility::Public);
    project.owner_type = OwnerType::Organization;
    project.owner_id = Uuid::new_v4();
    let recipient = Uuid::new_v4();
    let newcomer = account(Uuid::new_v4());
    let budget = Arc::new(Deny::default());
    let member = members(&project, recipient, budget.clone());
    let transfer = TransferOwnershipRequest { user_id: recipient };
    assert!(member
        .join_project(project.id, &account(project.created_by))
        .await
        .is_err());
    assert!(member
        .transfer_ownership(project.id, &transfer, newcomer.subject)
        .await
        .is_err());
    let mut private = project.clone();
    private.visibility = Visibility::Private;
    assert!(members(&private, recipient, budget.clone())
        .join_project(private.id, &newcomer)
        .await
        .is_err());
    let gate = ProjectGate {
        organization: project.owner_id,
        project: project.id,
        blocked: newcomer.subject,
        reader: recipient,
    };
    let withdrawn =
        members(&project, recipient, budget.clone()).with_directory(Some(Arc::new(gate)));
    assert!(withdrawn.join_project(project.id, &newcomer).await.is_err());
    assert!(budget.0.lock().unwrap().is_empty());
    refused(&member.join_project(project.id, &newcomer).await);
    refused(
        &member
            .transfer_ownership(project.id, &transfer, project.created_by)
            .await,
    );
    assert_eq!(
        *budget.0.lock().unwrap(),
        [(Scope::Organization(project.owner_id), Operation::Write); 2]
    );
}
