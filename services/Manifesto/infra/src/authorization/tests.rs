use super::{
    allowed_during_suspension, assemble_versions, evaluate_component, evaluate_project,
    project_audience, user_grant, ProjectHierarchyCache, ProjectScopeAudience,
};
use authorization_journal::{
    Audience, Delta, Grant, Head, Level, OrganizationEvidence, Question, Target,
};
use rustycog::permission::{
    Permission, PermissionScope, PrincipalPolicy, ResourceRef, ScopeVersion,
};
use std::collections::BTreeSet;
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
