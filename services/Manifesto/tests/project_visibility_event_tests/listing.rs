//! A candidate can be withdrawn after SQL discovery but before its protected use.
use super::{
    account, build_project, custody, platform_policy, MemoryProjectService, OwnerMemberService,
    RecordingEventPublisher, UnusedComponentService, UnusedPermissionService,
};
use async_trait::async_trait;
use manifesto_application::{
    ApplicationError, PaginationRequest, ProjectAccess, ProjectUseCase, ProjectUseCaseImpl,
};
use manifesto_configuration::BusinessConfig;
use manifesto_domain::{
    entity::project::{ProtectedContent, PROTECTED_LABEL},
    DirectoryVerdict, DomainError, OrganizationDirectory, OwnerType, Visibility,
};
use rustycog::permission::{InMemoryPermissionChecker, Permission, PrincipalRef};
use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use uuid::Uuid;

struct Current(BTreeSet<Uuid>);

#[async_trait]
impl OrganizationDirectory for Current {
    async fn project_reads(
        &self,
        _: Uuid,
        _: &PrincipalRef,
    ) -> Result<Option<BTreeSet<Uuid>>, DomainError> {
        Ok(Some(self.0.clone()))
    }

    async fn decision(
        &self,
        _: Uuid,
        _: &PrincipalRef,
        project: Option<Uuid>,
        _: Permission,
    ) -> Result<DirectoryVerdict, DomainError> {
        Ok(if project.is_some_and(|id| self.0.contains(&id)) {
            DirectoryVerdict::Mapped
        } else {
            DirectoryVerdict::Denied
        })
    }
}

struct Fixture {
    service: ProjectUseCaseImpl,
    records: Arc<custody::Records>,
    checks: Arc<AtomicUsize>,
    owner: PrincipalRef,
    blocked: Uuid,
}

fn fixture(hidden: usize, admitted: usize) -> Fixture {
    let mut project = build_project(Visibility::Private);
    project.owner_type = OwnerType::Organization;
    project.name = PROTECTED_LABEL.into();
    let records = Arc::new(custody::Records::default());
    let mut candidates = Vec::new();
    let mut allowed = BTreeSet::new();
    for i in 0..hidden + admitted {
        let mut item = project.clone();
        item.id = Uuid::new_v4();
        if i >= hidden {
            allowed.insert(item.id);
        }
        let name = format!("Title {i}");
        item.protected = Some(ProtectedContent {
            record: records.seed(item.owner_id, item.id, &name),
            revision: 0,
        });
        candidates.push(item);
    }
    let mut source = MemoryProjectService::new(candidates[0].clone());
    let checks = source.publication_checks.clone();
    let blocked = candidates[0].id;
    source.candidates = candidates;
    let service = ProjectUseCaseImpl::new(
        Arc::new(source),
        Arc::new(UnusedComponentService),
        Arc::new(OwnerMemberService::for_project(&project)),
        Arc::new(UnusedPermissionService),
        Arc::new(RecordingEventPublisher::default()),
        BusinessConfig::default(),
        ProjectAccess {
            checker: Arc::new(InMemoryPermissionChecker::default()),
            policy: Arc::new(platform_policy()),
        },
    )
    .with_directory(Some(Arc::new(Current(allowed))))
    .with_custody(Some(records.clone()));
    Fixture {
        service,
        records,
        checks,
        owner: account(project.created_by),
        blocked,
    }
}

#[tokio::test]
async fn withdrawal_precedes_offsets_totals_and_the_search_limit() {
    let f = fixture(260, 2);
    for term in [None, Some("Title".to_owned())] {
        for index in 0..=2 {
            let page = PaginationRequest {
                cursor: Some(index.to_string()),
                limit: Some(1),
            };
            let results = f
                .service
                .list_projects(None, None, None, term.clone(), Some(&f.owner), &page)
                .await
                .unwrap();
            assert_eq!(results.pagination.total_count, Some(2));
            assert_eq!(results.pagination.has_more, index == 0);
            assert_eq!(
                results.pagination.next_cursor.as_deref(),
                (index == 0).then_some("1")
            );
            if index < 2 {
                assert_eq!(results.data[0].name, format!("Title {}", 260 + index));
            } else {
                assert!(results.data.is_empty());
            }
        }
    }
    assert_eq!(f.records.reads.load(Ordering::SeqCst), 12);
}

#[tokio::test]
async fn an_excess_admitted_candidate_never_opens_a_257th_payload() {
    let f = fixture(0, 257);
    let page = PaginationRequest {
        cursor: None,
        limit: Some(1),
    };
    let result = f
        .service
        .list_projects(
            None,
            None,
            None,
            Some("Title".into()),
            Some(&f.owner),
            &page,
        )
        .await;
    assert!(matches!(result, Err(ApplicationError::Validation(_))));
    assert!(f.records.reads.load(Ordering::SeqCst) <= 256);
}

#[tokio::test]
async fn withdrawn_principal_cannot_observe_publication_preconditions() {
    let f = fixture(1, 0);
    assert!(f
        .service
        .publish_project(f.blocked, &f.owner)
        .await
        .is_err());
    assert_eq!(f.checks.load(Ordering::SeqCst), 0);
    assert_eq!(f.records.reads.load(Ordering::SeqCst), 0);
    assert_eq!(f.records.counts(), (1, 0, 0));
}
