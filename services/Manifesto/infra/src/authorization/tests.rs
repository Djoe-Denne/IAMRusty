use super::{
    allowed_during_suspension, assemble_versions, evaluate_component, evaluate_project, failure,
    org_head_for_scope, project_audience, unavailable, user_grant, ManifestoAuthorizationAuthority,
    ProjectHierarchyCache, ProjectScopeAudience,
};
use authorization_journal::{
    Audience, Delta, Error, Grant, Head, Level, OrganizationEvidence, Principal, Question, Target,
};
use rustycog::permission::{
    Permission, PermissionScope, PrincipalPolicy, PrincipalRef, ResourceRef, ScopeVersion, Subject,
};
use std::{collections::BTreeSet, sync::Arc};
use uuid::Uuid;

#[test]
fn generic_and_instance_grants_stay_distinct_and_cannot_cross_projects() {
    let project = Uuid::new_v4();
    let account = Uuid::new_v4();
    let component = Uuid::new_v4();
    let generic = user_grant(project, account, "component", "write", None).unwrap();
    let instance = user_grant(
        project,
        account,
        &component.to_string(),
        "write",
        Some(component),
    )
    .unwrap();
    assert_eq!(
        generic,
        Grant::Component {
            account,
            component: None,
            edit: true,
        }
    );
    assert_ne!(generic, instance);
    assert!(user_grant(project, account, &component.to_string(), "read", None).is_err());
    let foreign = format!("project:{}", Uuid::new_v4());
    assert!(user_grant(project, account, &foreign, "admin", None).is_err());
}

#[test]
fn overlapping_grants_do_not_revoke_a_retained_tuple() {
    let project = Uuid::new_v4();
    let account = Uuid::new_v4();
    let direct = user_grant(project, account, "project", "write", None).unwrap();
    let member = user_grant(project, account, "member", "write", None).unwrap();
    let after = BTreeSet::from([direct.clone()]);
    let before = BTreeSet::from([direct, member]);
    assert_eq!(Delta::between(&before, &after), Delta::default());
}

#[test]
fn suspension_keeps_owners_admins_and_structural_edges_only() {
    let account = Uuid::new_v4();
    let org = Uuid::new_v4();
    let component = Uuid::new_v4();
    let preserved = [
        Grant::OrganizationParent(org),
        Grant::ComponentParent(component),
        Grant::Project {
            account,
            level: Level::Admin,
        },
        Grant::Project {
            account,
            level: Level::Owner,
        },
    ];
    let removed = [
        Grant::Public,
        Grant::OrganizationViewers(org),
        Grant::Project {
            account,
            level: Level::Write,
        },
        Grant::Component {
            account,
            component: None,
            edit: true,
        },
        Grant::Component {
            account,
            component: Some(component),
            edit: false,
        },
    ];
    assert!(preserved.iter().all(allowed_during_suspension));
    assert!(!removed.iter().any(allowed_during_suspension));
}

#[test]
fn project_and_component_evaluation_matches_openfga_model() {
    let account = Uuid::new_v4();
    let other = Uuid::new_v4();
    let org = Uuid::new_v4();
    let comp = Uuid::new_v4();

    let public_set = BTreeSet::from([Grant::Public]);
    assert!(evaluate_project(&public_set, None, None, Permission::Read));
    assert!(!evaluate_project(
        &public_set,
        None,
        None,
        Permission::Write
    ));

    let org_set = BTreeSet::from([
        Grant::OrganizationParent(org),
        Grant::OrganizationViewers(org),
        Grant::ComponentParent(comp),
        Grant::Project {
            account,
            level: Level::Write,
        },
        Grant::Component {
            account: other,
            component: Some(comp),
            edit: false,
        },
    ]);
    assert!(evaluate_project(
        &org_set,
        Some(account),
        None,
        Permission::Write
    ));
    assert!(!evaluate_project(
        &org_set,
        Some(account),
        None,
        Permission::Admin
    ));
    assert!(evaluate_project(
        &org_set,
        None,
        Some(Level::Admin),
        Permission::Admin
    ));
    assert!(!evaluate_project(
        &org_set,
        None,
        Some(Level::Admin),
        Permission::Owner
    ));
    assert!(evaluate_project(
        &org_set,
        None,
        Some(Level::Read),
        Permission::Read
    ));
    assert!(!evaluate_project(
        &org_set,
        None,
        Some(Level::Read),
        Permission::Write
    ));

    assert!(evaluate_component(
        comp,
        &org_set,
        Some(other),
        None,
        Permission::Read
    ));
    assert!(!evaluate_component(
        comp,
        &org_set,
        Some(other),
        None,
        Permission::Write
    ));
    assert!(evaluate_component(
        comp,
        &org_set,
        None,
        Some(Level::Admin),
        Permission::Write
    ));
    assert!(!evaluate_component(
        Uuid::new_v4(),
        &org_set,
        Some(other),
        None,
        Permission::Read
    ));
}

#[test]
fn hierarchy_cache_scope_mapping_and_version_assembly_work_cleanly() {
    let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();
    let proj = Uuid::new_v4();
    let org = Uuid::new_v4();
    let comp = Uuid::new_v4();
    let uid = Uuid::new_v4();
    let cache = ProjectHierarchyCache::new();
    cache.projects.write().unwrap().insert(proj, Some(org));
    cache
        .components
        .write()
        .unwrap()
        .insert(comp, (proj, Some(org)));

    assert_eq!(
        cache.parents(ResourceRef::new("organization", org)),
        Some(vec![])
    );
    assert_eq!(
        cache.parents(ResourceRef::new("project", proj)),
        Some(vec![ResourceRef::new("organization", org)])
    );
    assert_eq!(
        cache.parents(ResourceRef::new("component", comp)),
        Some(vec![
            ResourceRef::new("project", proj),
            ResourceRef::new("organization", org)
        ])
    );
    assert_eq!(cache.parents(ResourceRef::new("unknown", proj)), None);

    let p_all = PermissionScope::Resource(ResourceRef::new("project", proj));
    let p_user = PermissionScope::Principal {
        resource: ResourceRef::new("project", proj),
        principal: rustycog::permission::PrincipalRef::new(&policy.platform_issuer, uid).unwrap(),
    };
    let o_all = PermissionScope::Resource(ResourceRef::new("organization", org));
    assert_eq!(
        project_audience(&p_all, proj, &policy),
        ProjectScopeAudience::Audience(Audience::All)
    );
    assert_eq!(
        project_audience(&p_user, proj, &policy),
        ProjectScopeAudience::Audience(Audience::Account(uid))
    );
    assert_eq!(
        project_audience(&o_all, proj, &policy),
        ProjectScopeAudience::NonProject
    );

    let ev = OrganizationEvidence {
        question: Question {
            target: Target::Project(proj),
            action: Permission::Read,
            organization: org,
            principal: None,
        },
        stream: Uuid::new_v4(),
        resource: Head {
            committed: 3,
            projected: 2,
        },
        principal: None,
        level: Some(Level::Read),
    };
    let req = vec![
        ScopeVersion {
            scope: p_all,
            committed: 0,
            projected: 0,
        },
        ScopeVersion {
            scope: o_all,
            committed: 0,
            projected: 0,
        },
    ];
    let out = assemble_versions(
        &req,
        &[(
            0,
            Head {
                committed: 1,
                projected: 1,
            },
        )],
        Some(&ev),
    )
    .unwrap();
    assert_eq!(out[0].committed, 1);
    assert_eq!(out[1].committed, 3);
    assert_eq!(out[1].projected, 2);
}

#[test]
fn component_admin_owner_and_scope_edge_cases_stay_closed() {
    let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();
    let proj = Uuid::new_v4();
    let org = Uuid::new_v4();
    let comp = Uuid::new_v4();
    let uid = Uuid::new_v4();
    let grants = BTreeSet::from([
        Grant::ComponentParent(comp),
        Grant::Project {
            account: uid,
            level: Level::Owner,
        },
        Grant::Component {
            account: uid,
            component: None,
            edit: true,
        },
    ]);
    assert!(evaluate_component(
        comp,
        &grants,
        Some(uid),
        None,
        Permission::Owner
    ));
    assert!(evaluate_component(
        comp,
        &grants,
        Some(uid),
        None,
        Permission::Admin
    ));
    assert!(!evaluate_component(
        comp,
        &BTreeSet::from([Grant::ComponentParent(comp)]),
        None,
        None,
        Permission::Read
    ));
    assert!(!evaluate_component(
        comp,
        &BTreeSet::from([
            Grant::ComponentParent(comp),
            Grant::Component {
                account: uid,
                component: Some(comp),
                edit: false,
            },
        ]),
        Some(uid),
        None,
        Permission::Write
    ));

    let legacy_scope = PermissionScope::LegacyPlatform {
        resource: ResourceRef::new("project", proj),
        user_id: uid,
    };
    assert_eq!(
        project_audience(&legacy_scope, proj, &policy),
        ProjectScopeAudience::Audience(Audience::Account(uid))
    );
    let foreign_scope = PermissionScope::Principal {
        resource: ResourceRef::new("project", proj),
        principal: PrincipalRef::new("https://foreign.example/idp", uid).unwrap(),
    };
    assert_eq!(
        project_audience(&foreign_scope, proj, &policy),
        ProjectScopeAudience::NonPlatform
    );

    let ev = OrganizationEvidence {
        question: Question {
            target: Target::Component(comp),
            action: Permission::Read,
            organization: org,
            principal: Some(Principal {
                issuer: policy.platform_issuer.clone(),
                subject: uid,
            }),
        },
        stream: Uuid::new_v4(),
        resource: Head {
            committed: 2,
            projected: 2,
        },
        principal: Some(Head {
            committed: 4,
            projected: 3,
        }),
        level: Some(Level::Admin),
    };
    let org_principal = PermissionScope::Principal {
        resource: ResourceRef::new("organization", org),
        principal: PrincipalRef::new(&policy.platform_issuer, uid).unwrap(),
    };
    assert_eq!(org_head_for_scope(&org_principal, &ev), ev.principal);
    assert_eq!(org_head_for_scope(&legacy_scope, &ev), None);
}

#[test]
fn authority_target_resolution_and_version_assembly_reject_invalid_scopes() {
    let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();
    let proj = Uuid::new_v4();
    let org = Uuid::new_v4();
    let comp = Uuid::new_v4();
    let uid = Uuid::new_v4();

    let comp_req = vec![ScopeVersion {
        scope: PermissionScope::Resource(ResourceRef::new("component", comp)),
        committed: 0,
        projected: 0,
    }];
    let assembled = assemble_versions(&comp_req, &[], None).unwrap();
    assert_eq!((assembled[0].committed, assembled[0].projected), (0, 0));
    let bad_req = vec![ScopeVersion {
        scope: PermissionScope::Resource(ResourceRef::new("unknown", proj)),
        committed: 0,
        projected: 0,
    }];
    assert!(assemble_versions(&bad_req, &[], None).is_err());

    let hierarchy = Arc::new(ProjectHierarchyCache::new());
    hierarchy
        .components
        .write()
        .unwrap()
        .insert(comp, (proj, Some(org)));
    let authority = ManifestoAuthorizationAuthority::new(
        Arc::new(sea_orm::DatabaseConnection::default()),
        policy,
        hierarchy,
        None,
    );
    assert_eq!(
        authority
            .resolve_target(ResourceRef::new("component", comp))
            .unwrap(),
        (proj, Some(comp), Target::Component(comp))
    );
    assert!(authority
        .resolve_target(ResourceRef::new("component", Uuid::new_v4()))
        .is_err());
    assert!(authority
        .resolve_target(ResourceRef::new("other", proj))
        .is_err());
    assert_eq!(authority.platform_account(&Subject::wildcard()), None);
    assert_eq!(authority.platform_account(&Subject::new(uid)), Some(uid));
    assert!(ManifestoAuthorizationAuthority::principal_for_hive(&Subject::wildcard()).is_none());
    assert_eq!(unavailable("db"), Error::Unavailable);
    assert_ne!(failure(Error::Invalid).to_string(), "");
}

#[tokio::test]
async fn hierarchy_cache_warm_project_and_component_install_rls_scopes(
) -> Result<(), Box<dyn std::error::Error>> {
    use sea_orm::{DbBackend, DbErr, MockDatabase};
    use std::collections::BTreeMap;

    let proj = Uuid::new_v4();
    let org = Uuid::new_v4();
    let comp = Uuid::new_v4();
    let comp_missing = Uuid::new_v4();
    let proj_scope = vec![BTreeMap::from([(
        "project_scope".to_owned(),
        sea_orm::Value::from(proj.to_string()),
    )])];
    let comp_scope = |id: Uuid| {
        vec![BTreeMap::from([(
            "rls_scope".to_owned(),
            sea_orm::Value::from(id.to_string()),
        )])]
    };
    let org_owner_row = vec![BTreeMap::from([
        (
            "owner_type".to_owned(),
            sea_orm::Value::from("organization".to_owned()),
        ),
        ("owner_id".to_owned(), sea_orm::Value::from(org)),
    ])];
    let db = MockDatabase::new(DbBackend::Postgres)
        .append_query_results([proj_scope.clone()])
        .append_query_results([org_owner_row.clone()])
        .append_query_results([comp_scope(comp)])
        .append_query_results([vec![BTreeMap::from([(
            "project_id".to_owned(),
            sea_orm::Value::from(proj),
        )])]])
        .append_query_results([proj_scope.clone()])
        .append_query_results([org_owner_row])
        .append_query_results([comp_scope(comp_missing)])
        .append_query_results([Vec::<BTreeMap<String, sea_orm::Value>>::new()])
        .append_query_results([proj_scope])
        .append_query_errors([DbErr::Custom("db fail".into())])
        .into_connection();

    let cache = ProjectHierarchyCache::new();
    cache.warm(&db, ResourceRef::new("other", proj)).await?;
    cache
        .warm(&db, ResourceRef::new("project", Uuid::nil()))
        .await?;
    cache.warm(&db, ResourceRef::new("project", proj)).await?;
    cache.warm(&db, ResourceRef::new("project", proj)).await?;
    assert_eq!(
        cache.parents(ResourceRef::new("project", proj)),
        Some(vec![ResourceRef::new("organization", org)])
    );
    cache
        .warm(&db, ResourceRef::new("component", Uuid::nil()))
        .await?;
    cache.warm(&db, ResourceRef::new("component", comp)).await?;
    cache.warm(&db, ResourceRef::new("component", comp)).await?;
    assert_eq!(
        cache.parents(ResourceRef::new("component", comp)),
        Some(vec![
            ResourceRef::new("project", proj),
            ResourceRef::new("organization", org),
        ])
    );
    cache
        .warm(&db, ResourceRef::new("component", comp_missing))
        .await?;
    assert!(cache
        .warm(&db, ResourceRef::new("project", Uuid::new_v4()))
        .await
        .is_err());
    Ok(())
}

#[tokio::test]
async fn hierarchy_cache_handles_personal_invalid_and_scope_errors(
) -> Result<(), Box<dyn std::error::Error>> {
    use sea_orm::{DbBackend, DbErr, MockDatabase};
    use std::collections::BTreeMap;

    let cache = ProjectHierarchyCache::new();
    let personal_proj = Uuid::new_v4();
    let bad_proj = Uuid::new_v4();
    let p_scope = |id: Uuid| {
        vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(id.to_string()),
        )])]
    };
    let err_db = MockDatabase::new(DbBackend::Postgres)
        .append_query_results([p_scope(personal_proj)])
        .append_query_results([vec![BTreeMap::from([
            (
                "owner_type".to_owned(),
                sea_orm::Value::from("personal".to_owned()),
            ),
            ("owner_id".to_owned(), sea_orm::Value::from(Uuid::new_v4())),
        ])]])
        .append_query_results([p_scope(bad_proj)])
        .append_query_results([vec![BTreeMap::from([
            (
                "owner_type".to_owned(),
                sea_orm::Value::from("invalid".to_owned()),
            ),
            ("owner_id".to_owned(), sea_orm::Value::from(Uuid::new_v4())),
        ])]])
        .append_query_errors([DbErr::Custom("comp scope fail".into())])
        .into_connection();
    cache
        .warm(&err_db, ResourceRef::new("project", personal_proj))
        .await?;
    assert_eq!(
        cache.parents(ResourceRef::new("project", personal_proj)),
        Some(vec![])
    );
    assert!(cache
        .warm(&err_db, ResourceRef::new("project", bad_proj))
        .await
        .is_err());
    assert!(cache
        .warm(&err_db, ResourceRef::new("component", Uuid::new_v4()))
        .await
        .is_err());
    Ok(())
}
