use common::{BrowserRequest as _, PLATFORM_ISSUER as TEST_JWT_ISSUER};
use reqwest::StatusCode;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serial_test::serial;
use uuid::Uuid;

use hive_application::dto::member::{AddMemberRequest, MemberResponse};
use hive_application::dto::role::{MemberRole, MemberRolePermission};
use hive_infra::repository::entity::organization_members;

mod common;
use common::{fixtures::db::DbFixtures, setup_test_server, Permission, ResourceRef};

#[tokio::test]
#[serial]
async fn add_member_requires_auth() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    let new_user = Uuid::new_v4();
    let body = AddMemberRequest {
        issuer: None,
        user_id: new_user,
        roles: vec![MemberRole {
            organization_id: org.id,
            resource: "organization".to_string(),
            permissions: MemberRolePermission::Read,
        }],
    };

    let res = client
        .post(format!("{server_url}/api/organizations/{}/members", org.id))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[serial]
async fn add_member_forbidden_for_read_only_member() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let read_user_id = Uuid::new_v4();
    let token = read_user_id;

    let org = DbFixtures::create_org(
        fixture.db().as_ref(),
        owner_id,
        std::collections::HashMap::from([
            (owner_id.to_string(), "owner".to_string()),
            (read_user_id.to_string(), "read".to_string()),
        ]),
    )
    .await
    .unwrap();

    // Default-deny: route guard
    // `with_permission_on(Permission::Write, "organization")` on
    // `POST /organizations/{org_id}/members` will issue
    // `Check(read_user, write, organization:<org_id>)`. Real OpenFGA
    // returns false because no tuple has been written, so the request
    // 403s without any explicit arrange.

    let new_user = Uuid::new_v4();
    let body = AddMemberRequest {
        issuer: None,
        user_id: new_user,
        roles: vec![MemberRole {
            organization_id: org.id,
            resource: "organization".to_string(),
            permissions: MemberRolePermission::Read,
        }],
    };

    let res = client
        .post(format!("{server_url}/api/organizations/{}/members", org.id))
        .browser_as(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
#[serial]
async fn add_member_happy_path_by_owner() {
    let (fixture, server_url, client, openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    // Route guard: `with_permission_on(Permission::Write, "organization")`.
    // POST /organizations/{org_id}/members trailing UUID = org.id.
    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("Failed to grant organization write");

    let new_user = Uuid::new_v4();
    let body = AddMemberRequest {
        issuer: None,
        user_id: new_user,
        roles: vec![MemberRole {
            organization_id: org.id,
            resource: "organization".to_string(),
            permissions: MemberRolePermission::Read,
        }],
    };

    let res = client
        .post(format!("{server_url}/api/organizations/{}/members", org.id))
        .browser_as(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let member: MemberResponse = res.json().await.unwrap();
    assert_eq!(member.organization_id, org.id);
    assert_eq!(member.user_id, new_user);
    assert_eq!(member.issuer, TEST_JWT_ISSUER);

    // Assert in DB
    let got = organization_members::Entity::find_by_id(member.id)
        .one(fixture.db().as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.user_id, new_user);
}

#[tokio::test]
#[serial]
async fn list_members_requires_auth_and_forbids_non_member() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    // Default-deny: route guard
    // `with_permission_on(Permission::Read, "organization")` on
    // `GET /organizations/{org_id}/members` will issue
    // `Check(random_user, read, organization:<org_id>)`. Real OpenFGA
    // returns false because no tuple has been written for that subject,
    // so the second sub-assertion 403s without any explicit arrange.
    let random_user = Uuid::new_v4();

    // No auth — the strict 401 path doesn't touch the checker.
    let res = client
        .get(format!(
            "{server_url}/api/organizations/{}/members?page=0&page_size=10",
            org.id
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Random user (non member) — Check returns deny per the stub above.
    let token = random_user;
    let res = client
        .get(format!(
            "{server_url}/api/organizations/{}/members?page=0&page_size=10",
            org.id
        ))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
#[serial]
async fn list_members_happy_path_for_owner() {
    let (fixture, server_url, client, openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    // Route guard: `with_permission_on(Permission::Read, "organization")`.
    // GET /organizations/{org_id}/members trailing UUID = org.id.
    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Read,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("Failed to grant organization read");

    let res = client
        .get(format!(
            "{server_url}/api/organizations/{}/members?page=0&page_size=10",
            org.id
        ))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_ne!(
        body["members"].as_array().unwrap().as_slice(),
        [] as [serde_json::Value; 0]
    );
}

#[tokio::test]
#[serial]
async fn get_member_requires_auth_and_forbids_non_member() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    // Default-deny: GET member checks `organization:{org_id}`, not the
    // trailing user id. No tuple for `random_user` → 403.
    let random_user = Uuid::new_v4();

    let res = client
        .get(format!(
            "{server_url}/api/organizations/{}/members/{owner_id}",
            org.id
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let token = random_user;
    let res = client
        .get(format!(
            "{server_url}/api/organizations/{}/members/{owner_id}",
            org.id
        ))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
#[serial]
async fn get_member_happy_path_for_owner() {
    let (fixture, server_url, client, openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    // Membership identity must match the issuer of the authenticated test token.
    let seeded_owner = organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(org.id))
        .filter(organization_members::Column::UserId.eq(owner_id))
        .one(fixture.db().as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(seeded_owner.issuer, TEST_JWT_ISSUER);

    // Route guard: `with_permission_on_param(..., "organization_id")`.
    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Read,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("Failed to grant organization read");

    let res = client
        .get(format!(
            "{server_url}/api/organizations/{}/members/{owner_id}",
            org.id
        ))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let got: serde_json::Value = res.json().await.unwrap();
    assert_eq!(got["organization_id"].as_str().unwrap(), org.id.to_string());
    assert_eq!(got["user_id"].as_str().unwrap(), owner_id.to_string());
}

#[tokio::test]
#[serial]
async fn remove_member_requires_auth_and_forbids_read_only() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let read_user_id = Uuid::new_v4();
    let org = DbFixtures::create_org(
        fixture.db().as_ref(),
        owner_id,
        std::collections::HashMap::from([
            (owner_id.to_string(), "owner".to_string()),
            (read_user_id.to_string(), "read".to_string()),
        ]),
    )
    .await
    .unwrap();

    // Default-deny: DELETE member checks `organization:{org_id}`.
    // Read-only caller has no write tuple → 403.

    // No auth — strict 401 path.
    let res = client
        .delete(format!(
            "{server_url}/api/organizations/{}/members/{read_user_id}",
            org.id
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Read-only cannot remove — Check returns deny per the stub above.
    let token = read_user_id;
    let res = client
        .delete(format!(
            "{server_url}/api/organizations/{}/members/{read_user_id}",
            org.id
        ))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
#[serial]
async fn remove_member_happy_path_by_owner() {
    let (fixture, server_url, client, openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let read_user_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org(
        fixture.db().as_ref(),
        owner_id,
        std::collections::HashMap::from([
            (owner_id.to_string(), "owner".to_string()),
            (read_user_id.to_string(), "read".to_string()),
        ]),
    )
    .await
    .unwrap();

    // Route guard: `with_permission_on_param(..., "organization_id")`.
    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("Failed to grant organization write");

    let res = client
        .delete(format!(
            "{server_url}/api/organizations/{}/members/{read_user_id}",
            org.id
        ))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
#[serial]
async fn get_unknown_member_is_rejected_after_authorization() {
    let (fixture, server_url, client, openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();
    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Read,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("Failed to grant organization read");

    let res = client
        .get(format!(
            "{server_url}/api/organizations/{}/members/{}",
            org.id,
            Uuid::new_v4()
        ))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert!(res.status().is_client_error() || res.status().is_server_error());
}

fn org_roles_payload(org_id: Uuid, permissions: &str) -> serde_json::Value {
    serde_json::json!([{
        "organization_id": org_id,
        "resource": "organization",
        "permissions": permissions,
    }])
}

#[tokio::test]
#[serial]
async fn write_member_cannot_escalate_or_remove_privileged_members_while_admin_can_assign_admin() {
    let (fixture, server_url, client, openfga) = Box::pin(setup_test_server()).await.unwrap();
    let owner_id = Uuid::new_v4();
    let admin_id = Uuid::new_v4();
    let writer_id = Uuid::new_v4();
    let org = DbFixtures::create_org(
        fixture.db().as_ref(),
        owner_id,
        std::collections::HashMap::from([
            (owner_id.to_string(), "owner".to_string()),
            (admin_id.to_string(), "admin".to_string()),
            (writer_id.to_string(), "write".to_string()),
        ]),
    )
    .await
    .unwrap();
    openfga
        .allow(
            common::browser_subject(writer_id),
            Permission::Write,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("grant organization write");
    openfga
        .allow(
            common::browser_subject(admin_id),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("grant organization admin");

    for protected in [owner_id, admin_id] {
        let target_url = format!(
            "{server_url}/api/organizations/{}/members/{protected}",
            org.id
        );
        let remove = client
            .delete(&target_url)
            .browser_as(writer_id)
            .send()
            .await
            .unwrap();
        assert_eq!(remove.status(), StatusCode::FORBIDDEN);

        let demote = client
            .patch(&target_url)
            .browser_as(writer_id)
            .json(&serde_json::json!({"roles": org_roles_payload(org.id, "Read")}))
            .send()
            .await
            .unwrap();
        assert_eq!(demote.status(), StatusCode::FORBIDDEN);
    }

    let self_promote = client
        .patch(format!(
            "{server_url}/api/organizations/{}/members/{writer_id}",
            org.id
        ))
        .browser_as(writer_id)
        .json(&serde_json::json!({"roles": org_roles_payload(org.id, "Admin")}))
        .send()
        .await
        .unwrap();
    assert_eq!(self_promote.status(), StatusCode::FORBIDDEN);

    let members_url = format!("{server_url}/api/organizations/{}/members", org.id);
    let add_admin_by_writer = client
        .post(&members_url)
        .browser_as(writer_id)
        .json(&serde_json::json!({"user_id": Uuid::new_v4(), "roles": org_roles_payload(org.id, "Admin")}))
        .send()
        .await
        .unwrap();
    assert_eq!(add_admin_by_writer.status(), StatusCode::FORBIDDEN);

    let add_admin_by_admin = client
        .post(&members_url)
        .browser_as(admin_id)
        .json(&serde_json::json!({"user_id": Uuid::new_v4(), "roles": org_roles_payload(org.id, "Admin")}))
        .send()
        .await
        .unwrap();
    assert_eq!(add_admin_by_admin.status(), StatusCode::OK);
}
