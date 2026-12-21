use super::*;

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
