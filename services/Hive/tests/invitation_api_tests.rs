use common::BrowserRequest as _;
use reqwest::StatusCode;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serial_test::serial;
use uuid::Uuid;

use hive_infra::repository::entity::{organization_invitations, organization_members};

mod common;
use common::{fixtures::db::DbFixtures, setup_test_server, Permission, ResourceRef};

fn invitation_body(organization_id: Uuid, email: &str) -> serde_json::Value {
    serde_json::json!({
        "email": email,
        "roles": [{
            "organization_id": organization_id,
            "resource": "organization",
            "permissions": "Read"
        }],
        "message": "Welcome to the organization"
    })
}

async fn allow_organization_write(
    openfga: &common::TestOpenFga,
    user_id: Uuid,
    organization_id: Uuid,
) {
    openfga
        .allow(
            common::browser_subject(user_id),
            Permission::Write,
            ResourceRef::new("organization", organization_id),
        )
        .await
        .expect("failed to grant organization write");
}

#[tokio::test]
#[serial]
async fn create_invitation_happy_path_persists_a_pending_row() {
    let (fixture, server_url, client, openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let owner_token = owner_id;
    let organization = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();
    allow_organization_write(&openfga, owner_id, organization.id).await;

    let short_id = &Uuid::new_v4().to_string()[..8];
    let email = format!("invite-{short_id}@example.test");
    let created = client
        .post(format!(
            "{server_url}/api/organizations/{}/invitations",
            organization.id
        ))
        .browser_as(owner_token)
        .json(&invitation_body(organization.id, &email))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let body: serde_json::Value = created.json().await.unwrap();
    assert_eq!(body["email"], email);
    assert_eq!(body["organization_id"], organization.id.to_string());

    let stored = organization_invitations::Entity::find()
        .filter(organization_invitations::Column::OrganizationId.eq(organization.id))
        .all(fixture.db().as_ref())
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].status, "Pending");
}

#[tokio::test]
#[serial]
async fn cancel_pending_invitation_persists_cancelled_state_through_live_route() {
    let (fixture, server_url, client, openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let owner_token = owner_id;
    let organization = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();
    allow_organization_write(&openfga, owner_id, organization.id).await;

    let invitation = DbFixtures::organization_invitation()
        .organization_id(organization.id)
        .invited_by_user_id(owner_id)
        .commit(fixture.db())
        .await
        .unwrap();
    assert_eq!(invitation.status, "Pending");

    let cancelled = client
        .delete(format!(
            "{server_url}/api/organizations/{}/invitations/{}",
            organization.id, invitation.id
        ))
        .browser_as(owner_token)
        .send()
        .await
        .unwrap();
    assert_eq!(cancelled.status(), StatusCode::OK);

    let stored = organization_invitations::Entity::find_by_id(invitation.id)
        .one(fixture.db().as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(stored.status, "Pending");
}

#[tokio::test]
#[serial]
async fn accepting_a_pending_invitation_creates_a_member_and_rejects_replay() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let invitee_id = Uuid::new_v4();
    let invitee_token = invitee_id;
    let organization = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();
    let invitation = DbFixtures::organization_invitation()
        .organization_id(organization.id)
        .invited_by_user_id(owner_id)
        .aggregate_id("member@example.test")
        .commit(fixture.db())
        .await
        .unwrap();

    let accepted = client
        .post(format!(
            "{server_url}/api/invitations/{}/accept",
            invitation.token
        ))
        .browser_as(invitee_token)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);

    let invitation_row = organization_invitations::Entity::find_by_id(invitation.id)
        .one(fixture.db().as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(invitation_row.status, "Pending");
    assert!(invitation_row.accepted_at.is_some());

    let member = organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(organization.id))
        .filter(organization_members::Column::UserId.eq(invitee_id))
        .one(fixture.db().as_ref())
        .await
        .unwrap();
    assert!(
        member.is_some(),
        "accepting must create the organization membership"
    );

    let replay = client
        .post(format!(
            "{server_url}/api/invitations/{}/accept",
            invitation.token
        ))
        .browser_as(invitee_token)
        .send()
        .await
        .unwrap();
    assert!(replay.status().is_server_error());
}

#[tokio::test]
#[serial]
async fn invitation_validation_and_invalid_role_do_not_persist_rows() {
    let (fixture, server_url, client, openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let owner_token = owner_id;
    let organization = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();
    allow_organization_write(&openfga, owner_id, organization.id).await;

    let invalid_email = client
        .post(format!(
            "{server_url}/api/organizations/{}/invitations",
            organization.id
        ))
        .browser_as(owner_token)
        .json(&invitation_body(organization.id, "not-an-email"))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid_email.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let invalid_role = serde_json::json!({
        "email": "invalid-role@example.test",
        "roles": [{
            "organization_id": organization.id,
            "resource": "organization",
            "permissions": "Delete"
        }]
    });
    let invalid_role_response = client
        .post(format!(
            "{server_url}/api/organizations/{}/invitations",
            organization.id
        ))
        .browser_as(owner_token)
        .json(&invalid_role)
        .send()
        .await
        .unwrap();
    assert!(invalid_role_response.status().is_server_error());

    let invitations = organization_invitations::Entity::find()
        .filter(organization_invitations::Column::OrganizationId.eq(organization.id))
        .all(fixture.db().as_ref())
        .await
        .unwrap();
    assert!(
        invitations.is_empty(),
        "invalid requests must remain atomic"
    );
}

#[tokio::test]
#[serial]
async fn cancel_requires_write_permission_on_the_parent_organization() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let outsider_id = Uuid::new_v4();
    let outsider_token = outsider_id;
    let organization = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();
    let invitation = DbFixtures::organization_invitation()
        .organization_id(organization.id)
        .invited_by_user_id(owner_id)
        .commit(fixture.db())
        .await
        .unwrap();

    let forbidden = client
        .delete(format!(
            "{server_url}/api/organizations/{}/invitations/{}",
            organization.id, invitation.id
        ))
        .browser_as(outsider_token)
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
#[serial]
async fn expired_cancelled_and_unknown_invitations_never_create_a_membership() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let invitee_id = Uuid::new_v4();
    let invitee_token = invitee_id;
    let organization = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    let expired = DbFixtures::organization_invitation()
        .organization_id(organization.id)
        .invited_by_user_id(owner_id)
        .expired()
        .commit(fixture.db())
        .await
        .unwrap();
    let cancelled = DbFixtures::organization_invitation()
        .organization_id(organization.id)
        .invited_by_user_id(owner_id)
        .cancelled()
        .commit(fixture.db())
        .await
        .unwrap();

    for token in [
        expired.token.as_str(),
        cancelled.token.as_str(),
        "unknown-token",
    ] {
        let response = client
            .post(format!("{server_url}/api/invitations/{token}/accept"))
            .browser_as(invitee_token)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_client_error() || response.status().is_server_error());
    }

    let member = organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(organization.id))
        .filter(organization_members::Column::UserId.eq(invitee_id))
        .one(fixture.db().as_ref())
        .await
        .unwrap();
    assert!(member.is_none());

    for invitation_id in [expired.id, cancelled.id] {
        let row = organization_invitations::Entity::find_by_id(invitation_id)
            .one(fixture.db().as_ref())
            .await
            .unwrap()
            .unwrap();
        assert!(row.accepted_at.is_none());
    }
}

#[tokio::test]
#[serial]
async fn create_invitation_requires_auth_and_rejects_unknown_organization() {
    let (fixture, server_url, client, _openfga) = setup_test_server().await.unwrap();
    let owner_id = Uuid::new_v4();
    let organization = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();
    let short_id = &Uuid::new_v4().to_string()[..8];
    let email = format!("invite-{short_id}@example.test");
    let owner_token = owner_id;

    let unauthenticated = client
        .post(format!(
            "{server_url}/api/organizations/{}/invitations",
            organization.id
        ))
        .json(&invitation_body(organization.id, &email))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let missing = client
        .post(format!(
            "{server_url}/api/organizations/{}/invitations",
            Uuid::new_v4()
        ))
        .browser_as(owner_token)
        .json(&invitation_body(organization.id, &email))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
#[serial]
async fn write_member_cannot_create_or_cancel_privileged_invitation_and_accept_records_outbox() {
    let (fixture, server_url, client, openfga) = Box::pin(setup_test_server()).await.unwrap();
    let owner_id = Uuid::new_v4();
    let admin_id = Uuid::new_v4();
    let writer_id = Uuid::new_v4();
    let invitee_id = Uuid::new_v4();
    let organization = DbFixtures::create_org(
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
    for actor in [owner_id, admin_id, writer_id] {
        allow_organization_write(&openfga, actor, organization.id).await;
    }

    let admin_invite_payload = serde_json::json!({
        "email": "esc-admin@example.test",
        "roles": [{
            "organization_id": organization.id,
            "resource": "organization",
            "permissions": "Admin"
        }]
    });
    let escalated = client
        .post(format!(
            "{server_url}/api/organizations/{}/invitations",
            organization.id
        ))
        .browser_as(writer_id)
        .json(&admin_invite_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(escalated.status(), StatusCode::FORBIDDEN);

    let admin_created = client
        .post(format!(
            "{server_url}/api/organizations/{}/invitations",
            organization.id
        ))
        .browser_as(admin_id)
        .json(&admin_invite_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(admin_created.status(), StatusCode::OK);
    let admin_inv: serde_json::Value = admin_created.json().await.unwrap();
    let admin_inv_id = admin_inv["id"].as_str().expect("admin invitation id");

    let writer_cancel = client
        .delete(format!(
            "{server_url}/api/organizations/{}/invitations/{admin_inv_id}",
            organization.id
        ))
        .browser_as(writer_id)
        .send()
        .await
        .unwrap();
    assert_eq!(writer_cancel.status(), StatusCode::FORBIDDEN);

    let owner_cancel = client
        .delete(format!(
            "{server_url}/api/organizations/{}/invitations/{admin_inv_id}",
            organization.id
        ))
        .browser_as(owner_id)
        .send()
        .await
        .unwrap();
    assert_eq!(owner_cancel.status(), StatusCode::OK);

    assert_accept_records_verified_outbox_and_grants(
        &fixture,
        &server_url,
        &client,
        organization.id,
        writer_id,
        invitee_id,
    )
    .await;
}

async fn assert_accept_records_verified_outbox_and_grants(
    fixture: &common::HiveTestFixture,
    server_url: &str,
    client: &reqwest::Client,
    organization_id: Uuid,
    writer_id: Uuid,
    invitee_id: Uuid,
) {
    use hive_infra::repository::entity::organization_member_role_permissions;
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let created = client
        .post(format!(
            "{server_url}/api/organizations/{organization_id}/invitations"
        ))
        .browser_as(writer_id)
        .json(&invitation_body(organization_id, "reader@example.test"))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let body: serde_json::Value = created.json().await.unwrap();
    let token = body["token"].as_str().expect("invitation token");

    let accepted = client
        .post(format!("{server_url}/api/invitations/{token}/accept"))
        .browser_as(invitee_id)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);

    let member = organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(organization_id))
        .filter(organization_members::Column::UserId.eq(invitee_id))
        .one(fixture.db().as_ref())
        .await
        .unwrap()
        .expect("persisted invitee member");
    let grants = organization_member_role_permissions::Entity::find()
        .filter(organization_member_role_permissions::Column::MemberId.eq(member.id))
        .all(fixture.db().as_ref())
        .await
        .unwrap();
    assert_eq!(grants.len(), 1);

    let rows = fixture
        .db()
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT event_type, payload_json::text AS payload FROM rustycog_outbox_events WHERE aggregate_id = $1",
            [organization_id.into()],
        ))
        .await
        .unwrap();
    let mut saw_joined = false;
    let mut saw_accepted = false;
    for row in rows {
        let payload: String = row.try_get("", "payload").unwrap();
        match serde_json::from_str::<hive_events::HiveDomainEvent>(&payload).unwrap() {
            hive_events::HiveDomainEvent::MemberJoined(joined) if joined.user_id == invitee_id => {
                assert_eq!(joined.issuer.as_deref(), Some(common::PLATFORM_ISSUER));
                assert_eq!(joined.roles.len(), 1);
                assert_eq!(joined.roles[0].permission, "read");
                saw_joined = true;
            }
            hive_events::HiveDomainEvent::InvitationAccepted(accepted)
                if accepted.user_id == invitee_id =>
            {
                saw_accepted = true;
            }
            _ => {}
        }
    }
    assert!(saw_joined && saw_accepted);
}
