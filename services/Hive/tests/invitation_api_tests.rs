use common::BrowserRequest as _;
use reqwest::StatusCode;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serial_test::serial;
use uuid::Uuid;

use hive_infra::repository::entity::{organization_invitations, organization_members};

mod common;
use common::{
    fixtures::db::DbFixtures, invitation::submit, setup_test_server, Permission, ResourceRef,
};
use hive_migration as delivery_migration;
#[path = "../../../crates/delivery-envelope/tests/support/legacy_outbox.rs"]
mod legacy_outbox;

const DELIVERY_STEPS: &[&str] = &[
    "m20240101_000001_initial_schema",
    "m20261221_000001_invitation_delivery",
];

#[tokio::test]
#[serial]
async fn invitation_charges_only_after_eligibility_and_refusal_preserves_the_pending_row() {
    use async_trait::async_trait;
    use hive_application::{
        organization_admission::{Operation, Refusal},
        ApplicationError, HiveOutboxUnitOfWork,
    };
    use hive_domain::port::directory::DirectoryAdmission;
    use hive_infra::{organization_admission::Client, HiveOutboxUnitOfWorkImpl};
    use rustycog::{outbox::OutboxRecorder, permission::PrincipalRef};

    struct AllowDirectory;
    #[async_trait]
    impl DirectoryAdmission for AllowDirectory {
        async fn admitted(&self, _: Uuid, _: &PrincipalRef) -> bool {
            true
        }
    }

    let (fixture, _, _, _) = setup_test_server().await.unwrap();
    let owner = Uuid::new_v4();
    let recipient = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner)
        .await
        .unwrap();
    let email = "budget-invite@example.test";
    let proof = "synthetic-budget-proof";
    let invitation = DbFixtures::organization_invitation()
        .organization_id(org.id)
        .invited_by_user_id(owner)
        .aggregate_id(email)
        .proof(proof)
        .commit(fixture.db())
        .await
        .unwrap();
    common::invitation::grant(recipient, email, None);
    let budget = Client::fixture(1, 1).bind(fixture.db());
    let pool = fixture.fixture.database.as_ref().unwrap().pool.clone();
    let uow = HiveOutboxUnitOfWorkImpl::new(pool, OutboxRecorder::new())
        .with_organization_budget(budget.clone());
    assert!(uow
        .accept_invitation(
            proof,
            owner,
            common::PLATFORM_ISSUER,
            &AllowDirectory,
            &common::invitation::Addresses,
        )
        .await
        .is_err());
    budget.charge(org.id, Operation::Write).await.unwrap();
    let refused = uow
        .accept_invitation(
            proof,
            recipient,
            common::PLATFORM_ISSUER,
            &AllowDirectory,
            &common::invitation::Addresses,
        )
        .await;
    assert!(matches!(
        refused,
        Err(ApplicationError::OrganizationAdmission(Refusal::Exhausted(
            1..=60
        )))
    ));
    let row = organization_invitations::Entity::find_by_id(invitation.id)
        .one(fixture.db().as_ref())
        .await
        .unwrap()
        .unwrap();
    assert!(row.accepted_at.is_none());
    assert!(organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(org.id))
        .filter(organization_members::Column::UserId.eq(recipient))
        .one(fixture.db().as_ref())
        .await
        .unwrap()
        .is_none());
}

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

async fn allow_organization_admin(
    openfga: &common::TestOpenFga,
    user_id: Uuid,
    organization_id: Uuid,
) {
    openfga
        .allow(
            common::browser_subject(user_id),
            Permission::Admin,
            ResourceRef::new("organization", organization_id),
        )
        .await
        .expect("failed to grant organization admin");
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
    let proof = common::invitation::delivered(&fixture, &body).await;

    let stored = organization_invitations::Entity::find()
        .filter(organization_invitations::Column::OrganizationId.eq(organization.id))
        .all(fixture.db().as_ref())
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].status, "Pending");
    let other = Uuid::new_v4();
    common::invitation::grant(other, "different@example.test", None);
    let mismatch = submit(&client, &server_url, &proof)
        .browser_as(other)
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::CONFLICT);
    assert_eq!(mismatch.headers()["cache-control"], "no-store");
    let error: serde_json::Value = mismatch.json().await.unwrap();
    assert_eq!(error["error_type"], "email_mismatch_requires_linking");
    for private in [
        proof.as_str(),
        email.as_str(),
        stored[0].token_digest.as_str(),
    ] {
        assert!(!error.to_string().contains(private));
    }
    let row = organization_invitations::Entity::find_by_id(stored[0].id)
        .one(fixture.db().as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row, stored[0]);
    common::invitation::grant(other, &email, None);
    let digest = &stored[0].token_digest;
    let rejected = submit(&client, &server_url, digest)
        .browser_as(other)
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::NOT_FOUND);
}

async fn assert_private_refusal(request: reqwest::RequestBuilder, status: StatusCode, proof: &str) {
    let response = request
        .send()
        .await
        .unwrap_or_else(|_| panic!("synthetic invitation request failed"));
    assert_eq!(response.status(), status);
    if status != StatusCode::UNAUTHORIZED {
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    for header in response.headers().values() {
        assert!(!header.to_str().unwrap_or_default().contains(proof));
    }
    let text = response
        .text()
        .await
        .unwrap_or_else(|_| panic!("invitation refusal unavailable"));
    assert!(!text.contains(proof) && !text.contains("private-extra-field"));
}

#[tokio::test]
#[serial]
async fn json_acceptance_requires_authentication_and_a_single_bounded_token() {
    let (fixture, base, client, _) = setup_test_server().await.unwrap();
    let db = fixture.db();
    let owner = Uuid::new_v4();
    let user = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(&db, owner).await.unwrap();
    let proof = "synthetic-proof-".repeat(8);
    assert_eq!(proof.len(), 128);
    let email = "body-limits@example.test";
    let original = DbFixtures::organization_invitation()
        .organization_id(org.id)
        .invited_by_user_id(owner)
        .aggregate_id(email)
        .proof(&proof)
        .commit(db.clone())
        .await
        .unwrap();
    common::invitation::grant(user, email, None);
    let path = format!("{base}/api/invitations/accept");
    let object = format!(r#"{{"token":"{proof}"}}"#);
    let at_limit = format!("{object:<1024}");
    let over_limit = format!("{at_limit} ");
    assert_eq!((at_limit.len(), over_limit.len()), (1024, 1025));
    let json = || {
        client
            .post(&path)
            .header("Content-Type", "application/json; charset=utf-8")
    };
    let anonymous = json().body(over_limit.clone());
    assert_private_refusal(anonymous, StatusCode::UNAUTHORIZED, &proof).await;
    let oversized = json().browser_as(user).body(over_limit);
    assert_private_refusal(oversized, StatusCode::PAYLOAD_TOO_LARGE, &proof).await;
    reject_invalid_submissions(&client, &path, user, &proof, &object).await;
    let removed_path_route = format!("{base}/api/invitations/{proof}/accept");
    let removed = client
        .post(removed_path_route)
        .browser_as(user)
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), StatusCode::NOT_FOUND);
    assert!(!removed.text().await.unwrap().contains(&proof));
    let pending = organization_invitations::Entity::find_by_id(original.id)
        .one(db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending, original);
    let accepted = json().browser_as(user).body(at_limit).send().await.unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);
    assert_eq!(accepted.headers()["cache-control"], "no-store");
    assert_eq!(accepted.text().await.unwrap(), "null");
}

async fn reject_invalid_submissions(
    client: &reqwest::Client,
    path: &str,
    user: Uuid,
    proof: &str,
    object: &str,
) {
    let post = || client.post(path).browser_as(user);
    let json = || post().header("Content-Type", "application/json");
    for malformed in [
        String::from("{}"),
        String::from(r#"{"token":null}"#),
        String::from(r#"{"token":""}"#),
        String::from(r#"{"token":"space inside"}"#),
        format!(r#"{{"token":"{proof}x"}}"#),
        format!(r#"{{"token":"{proof}","private-extra-field":true}}"#),
        format!(r#"{{"token":"{proof}","token":"{proof}"}}"#),
        format!(r#"["{proof}"]"#),
        format!("{object}{{}}"),
    ] {
        assert_private_refusal(json().body(malformed), StatusCode::BAD_REQUEST, proof).await;
    }
    for request in [
        post(),
        post().header("Content-Type", "text/plain"),
        json().query(&[("extra", "true")]),
    ] {
        assert_private_refusal(
            request.body(object.to_owned()),
            StatusCode::BAD_REQUEST,
            proof,
        )
        .await;
    }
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
        .proof("synthetic-original-proof")
        .commit(fixture.db())
        .await
        .unwrap();

    common::invitation::grant(invitee_id, "member@example.test", None);
    let legacy = format!("{server_url}/api/invitations/synthetic-original-proof/accept");
    let removed = client
        .post(&legacy)
        .browser_as(invitee_token)
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), StatusCode::NOT_FOUND);
    let mismatch = submit(&client, &server_url, "synthetic-original-proof")
        .browser_as(Uuid::new_v4())
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::CONFLICT);
    let error = mismatch.json::<serde_json::Value>().await.unwrap();
    assert_eq!(error["error_type"], "email_mismatch_requires_linking");
    assert!(!error.to_string().contains("member@example.test"));
    assert!(!error.to_string().contains("synthetic-original-proof"));
    let accepted = submit(&client, &server_url, "synthetic-original-proof")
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

    assert_private_refusal(
        submit(&client, &server_url, "synthetic-original-proof").browser_as(invitee_token),
        StatusCode::NOT_FOUND,
        "synthetic-original-proof",
    )
    .await;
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
        .proof("synthetic-expired-proof")
        .expired()
        .commit(fixture.db())
        .await
        .unwrap();
    let cancelled = DbFixtures::organization_invitation()
        .organization_id(organization.id)
        .invited_by_user_id(owner_id)
        .proof("synthetic-cancelled-proof")
        .cancelled()
        .commit(fixture.db())
        .await
        .unwrap();

    common::invitation::grant(invitee_id, "invitee@example.test", None);
    for token in [
        "synthetic-expired-proof",
        "synthetic-cancelled-proof",
        "unknown-token",
    ] {
        assert_private_refusal(
            submit(&client, &server_url, token).browser_as(invitee_token),
            StatusCode::NOT_FOUND,
            token,
        )
        .await;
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
    for actor in [owner_id, admin_id] {
        allow_organization_admin(&openfga, actor, organization.id).await;
    }
    allow_organization_write(&openfga, writer_id, organization.id).await;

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

    let org_id = organization.id;
    let url = format!("{server_url}/api/organizations/{org_id}/invitations");
    let writer_standard = client
        .post(&url)
        .browser_as(writer_id)
        .json(&invitation_body(org_id, "reader@example.test"))
        .send()
        .await
        .unwrap();
    assert_eq!(writer_standard.status(), StatusCode::FORBIDDEN);

    assert_accept_records_verified_outbox_and_grants(
        &fixture,
        &server_url,
        &client,
        organization.id,
        admin_id,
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
    let token = common::invitation::delivered(fixture, &body).await;
    common::invitation::grant(invitee_id, "reader@example.test", None);

    let accepted = submit(client, server_url, &token)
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
                assert_eq!(accepted.issuer.as_deref(), Some(common::PLATFORM_ISSUER));
                assert_eq!(accepted.invitation_id.to_string(), body["id"]);
                saw_accepted = true;
            }
            _ => {}
        }
    }
    assert!(saw_joined && saw_accepted);
}

#[tokio::test]
#[serial]
async fn target_changed_during_iam_preflight_is_rejected_without_holding_hive_locks() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
    use std::{sync::Arc, time::Duration};

    let (fixture, base, client, _) = setup_test_server().await.unwrap();
    let db = fixture.db();
    let owner = Uuid::new_v4();
    let invitee = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(&db, owner).await.unwrap();
    let address = "before@example.test";
    let invitation = DbFixtures::organization_invitation()
        .organization_id(org.id)
        .invited_by_user_id(owner)
        .aggregate_id(address)
        .proof("synthetic-racing-proof")
        .commit(db.clone())
        .await
        .unwrap();
    let pause = Arc::new(common::invitation::Pause::default());
    common::invitation::grant(invitee, address, Some(pause.clone()));
    let accept = submit(&client, &base, "synthetic-racing-proof")
        .browser_as(invitee)
        .send();
    let retarget = async {
        tokio::time::timeout(Duration::from_secs(3), pause.entered.notified())
            .await
            .expect("IAM preflight must run");
        let txn = db.begin().await.unwrap();
        for (sql, id) in [
            (
                "SELECT id FROM organizations WHERE id=$1 FOR UPDATE NOWAIT",
                org.id,
            ),
            (
                "SELECT id FROM organization_invitations WHERE id=$1 FOR UPDATE NOWAIT",
                invitation.id,
            ),
        ] {
            txn.query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                [id.into()],
            ))
            .await
            .expect("external admission must not hold either lock")
            .unwrap();
        }
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE organization_invitations SET aggregate_id='after@example.test' WHERE id=$1",
            [invitation.id.into()],
        ))
        .await
        .unwrap();
        txn.commit().await.unwrap();
        pause.resume.notify_one();
    };
    let (response, ()) = tokio::join!(accept, retarget);
    assert_eq!(response.unwrap().status(), StatusCode::NOT_FOUND);
    let row = organization_invitations::Entity::find_by_id(invitation.id)
        .one(db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.aggregate_id, "after@example.test");
    assert_eq!(row.status, "Pending");
    assert!(row.accepted_at.is_none());
    assert!(organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(org.id))
        .filter(organization_members::Column::UserId.eq(invitee))
        .one(db.as_ref())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
#[serial]
async fn simultaneous_json_acceptances_have_one_winner_and_one_membership_event() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let (fixture, base, client, _) = setup_test_server().await.unwrap();
    let db = fixture.db();
    let owner = Uuid::new_v4();
    let invitee = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(&db, owner).await.unwrap();
    let address = "winner@example.test";
    DbFixtures::organization_invitation()
        .organization_id(org.id)
        .invited_by_user_id(owner)
        .aggregate_id(address)
        .proof("synthetic-one-winner")
        .commit(db.clone())
        .await
        .unwrap();
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    common::invitation::grant_barrier(invitee, address, barrier);
    let first = submit(&client, &base, "synthetic-one-winner")
        .browser_as(invitee)
        .send();
    let second = submit(&client, &base, "synthetic-one-winner")
        .browser_as(invitee)
        .send();
    let (left, right) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(first, second)
    })
    .await
    .expect("both racing acceptances must complete within bounded timeout");
    let mut statuses = [left.unwrap().status(), right.unwrap().status()];
    statuses.sort_unstable();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::NOT_FOUND]);
    let member = organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(org.id))
        .filter(organization_members::Column::UserId.eq(invitee))
        .one(db.as_ref())
        .await
        .unwrap()
        .expect("single issuer-qualified membership");
    assert_eq!(member.issuer, common::PLATFORM_ISSUER);
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) FILTER (WHERE event_type='member_joined') AS joined,
                count(*) FILTER (WHERE event_type='invitation_accepted') AS accepted
           FROM rustycog_outbox_events WHERE aggregate_id=$1
            AND payload_json #>> '{data,user_id}'=$2",
            [org.id.into(), invitee.to_string().into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "joined").unwrap(), 1);
    assert_eq!(row.try_get::<i64>("", "accepted").unwrap(), 1);
}

#[tokio::test]
#[serial]
async fn membership_failure_rolls_back_consumption_and_both_acceptance_events() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let (fixture, base, client, _) = setup_test_server().await.unwrap();
    let db = fixture.db();
    let owner = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(&db, owner).await.unwrap();
    let email = "already-member@example.test";
    let original = DbFixtures::organization_invitation()
        .organization_id(org.id)
        .invited_by_user_id(owner)
        .aggregate_id(email)
        .proof("synthetic-existing-member")
        .commit(db.clone())
        .await
        .unwrap();
    common::invitation::grant(owner, email, None);
    let response = submit(&client, &base, "synthetic-existing-member")
        .browser_as(owner)
        .send()
        .await
        .unwrap();
    assert!(!response.status().is_success());
    let after = organization_invitations::Entity::find_by_id(original.id)
        .one(db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after, original);
    let events = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS total FROM rustycog_outbox_events WHERE aggregate_id=$1
           AND event_type IN ('member_joined','invitation_accepted')",
            [org.id.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(events.try_get::<i64>("", "total").unwrap(), 0);
}

#[tokio::test]
#[serial]
async fn migration_hashes_an_old_hex_link_once_without_changing_its_state(
) -> Result<(), sea_orm::DbErr> {
    use chrono::{Duration, Timelike, Utc};
    use delivery_envelope::{open_fixture, Purpose};
    use hive_domain::OrganizationInvitation;
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
    use serde_json::json;

    let (fixture, _, _, _) = setup_test_server().await.expect("isolated Hive fixture");
    let tx = fixture.db().begin().await?;
    legacy_outbox::prepare(&tx).await?;
    let org = Uuid::new_v4();
    let owner = Uuid::new_v4();
    let id = Uuid::new_v4();
    let cancelled = Uuid::new_v4();
    let issued = Utc::now().with_nanosecond(0).unwrap() - Duration::minutes(1);
    let expiry = issued + Duration::days(7);
    let proof = "12ab".repeat(16);
    let retired = "dcba".repeat(16);
    tx.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO organizations (id, name, slug, owner_user_id) VALUES ($1,'Legacy','legacy',$2)",
        [org.into(), owner.into()],
    ))
    .await?;
    tx.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO organization_invitations
           (id,organization_id,invited_by_user_id,role_permissions,aggregate_id,status,token,expires_at)
         VALUES ($1,$2,$3,'[]','existing@example.test','Pending',$4,$5),
                ($6,$2,$3,'[]','existing@example.test','Cancelled',$7,$5)",
        [id.into(), org.into(), owner.into(), proof.as_str().into(), expiry.into(),
            cancelled.into(), retired.as_str().into()],
    ))
    .await?;
    let fields = json!({
        "organization_id": org, "organization_name": "Legacy", "invitation_id": id,
        "email": "existing@example.test", "invitation_token": proof, "expires_at": expiry,
        "invited_by_user_id": owner, "roles": [{"resource":"organization","permission":"read"}],
    });
    let events = legacy_hive_events(org, issued, &fields, cancelled, &retired);
    legacy_outbox::seed(&tx, events).await?;
    let payloads = legacy_outbox::upgrade_twice(&tx).await?;
    let digest = OrganizationInvitation::digest(&proof);
    for (index, payload) in payloads.iter().enumerate() {
        let data = &payload["data"];
        assert_eq!(data["expires_at"], json!(expiry));
        if index < 127 {
            assert!(data.get("delivery").is_none());
            assert_eq!(data["token_digest"], digest);
            continue;
        }
        let opened = open_fixture(payload, Purpose::Invitation);
        assert_eq!(
            data["delivery"]["issued_at"],
            if index == 131 {
                (issued - Duration::hours(1)).timestamp()
            } else {
                issued.timestamp()
            }
        );
        if matches!(index, 127 | 128) {
            assert_eq!(opened.unwrap().as_str(), proof);
        } else {
            assert!(opened.is_err());
        }
    }
    let rows = tx
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT id,token_digest,status,expires_at,aggregate_id FROM organization_invitations
         ORDER BY status DESC",
        ))
        .await?;
    assert_eq!(rows.len(), 2);
    for (row, (original, status, token)) in rows
        .iter()
        .zip([(id, "Pending", &proof), (cancelled, "Cancelled", &retired)])
    {
        assert_eq!(row.try_get::<Uuid>("", "id")?, original);
        assert_eq!(row.try_get::<String>("", "status")?, status);
        assert_eq!(
            row.try_get::<String>("", "aggregate_id")?,
            "existing@example.test"
        );
        assert_eq!(
            row.try_get::<chrono::DateTime<Utc>>("", "expires_at")?,
            expiry
        );
        assert_eq!(
            row.try_get::<String>("", "token_digest")?,
            OrganizationInvitation::digest(token)
        );
    }
    tx.rollback().await?;
    Ok(())
}

fn legacy_hive_events(
    org: Uuid,
    issued: chrono::DateTime<chrono::Utc>,
    fields: &serde_json::Value,
    cancelled: Uuid,
    retired: &str,
) -> Vec<legacy_outbox::Event> {
    use legacy_outbox::Event;
    use serde_json::json;

    let mut informational = fields.clone();
    informational["message"] = json!("Original invitation");
    informational["issuer"] = json!(common::PLATFORM_ISSUER);
    let mut events: Vec<_> = (0..127)
        .map(|index| Event {
            kind: "member_invited",
            aggregate: org,
            status: if index == 0 { "pending" } else { "published" },
            occurred_at: issued,
            fields: informational.clone(),
        })
        .collect();
    // Both sides of the page boundary must still deliver. The other rows
    // isolate dispatch state, proof replacement, window age and cancellation.
    for status in [
        "pending",
        "failed",
        "published",
        "pending",
        "pending",
        "pending",
    ] {
        events.push(Event {
            kind: "invitation_created",
            aggregate: org,
            status,
            occurred_at: issued,
            fields: fields.clone(),
        });
    }
    events[130].fields["invitation_token"] = json!("fe01".repeat(16));
    events[131].occurred_at -= chrono::Duration::hours(1);
    events[132].fields["invitation_id"] = json!(cancelled);
    events[132].fields["invitation_token"] = json!(retired);
    events
}

#[tokio::test]
#[serial]
async fn outbox_failure_rolls_back_invitation_creation_then_succeeds_after_restore() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let (fixture, base, client, openfga) = setup_test_server().await.unwrap();
    let db = fixture.db();
    let owner = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(&db, owner).await.unwrap();
    allow_organization_write(&openfga, owner, org.id).await;
    let email = format!("atomic-{}@example.test", &Uuid::new_v4().to_string()[..8]);

    db.execute_unprepared(
        "CREATE OR REPLACE FUNCTION reject_invitation_outbox() RETURNS trigger AS $$
         BEGIN
           IF NEW.event_type = 'invitation_created' THEN
             RAISE EXCEPTION 'simulated outbox write refusal';
           END IF;
           RETURN NEW;
         END;
         $$ LANGUAGE plpgsql;
         DROP TRIGGER IF EXISTS trg_reject_invitation_outbox ON rustycog_outbox_events;
         CREATE TRIGGER trg_reject_invitation_outbox
           BEFORE INSERT ON rustycog_outbox_events
           FOR EACH ROW EXECUTE FUNCTION reject_invitation_outbox();",
    )
    .await
    .unwrap();

    let failed = client
        .post(format!("{base}/api/organizations/{}/invitations", org.id))
        .browser_as(owner)
        .json(&invitation_body(org.id, &email))
        .send()
        .await
        .unwrap();
    assert!(!failed.status().is_success());

    let inv_count: i64 = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS total FROM organization_invitations WHERE organization_id=$1 AND aggregate_id=$2",
            [org.id.into(), email.as_str().into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "total")
        .unwrap();
    assert_eq!(inv_count, 0);

    db.execute_unprepared(
        "DROP TRIGGER IF EXISTS trg_reject_invitation_outbox ON rustycog_outbox_events;
         DROP FUNCTION IF EXISTS reject_invitation_outbox();",
    )
    .await
    .unwrap();

    let created = client
        .post(format!("{base}/api/organizations/{}/invitations", org.id))
        .browser_as(owner)
        .json(&invitation_body(org.id, &email))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let body: serde_json::Value = created.json().await.unwrap();
    let _token = common::invitation::delivered(&fixture, &body).await;
}

#[tokio::test]
#[serial]
async fn cross_issuer_same_uuid_is_denied_before_legitimate_issuer_accepts() {
    let (fixture, base, client, _) = setup_test_server().await.unwrap();
    let db = fixture.db();
    let owner = Uuid::new_v4();
    let invitee = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(&db, owner).await.unwrap();
    let address = "issuer-bound@example.test";
    let invitation = DbFixtures::organization_invitation()
        .organization_id(org.id)
        .invited_by_user_id(owner)
        .aggregate_id(address)
        .proof("synthetic-issuer-check")
        .commit(db.clone())
        .await
        .unwrap();
    common::invitation::grant(invitee, address, None);

    let foreign = submit(&client, &base, "synthetic-issuer-check")
        .header("x-principal-iss", "https://foreign-idp.example")
        .header("x-principal-sub", invitee.to_string())
        .send()
        .await
        .unwrap();
    assert!(!foreign.status().is_success());
    let still_pending = organization_invitations::Entity::find_by_id(invitation.id)
        .one(db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still_pending.status, "Pending");
    assert!(organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(org.id))
        .filter(organization_members::Column::UserId.eq(invitee))
        .one(db.as_ref())
        .await
        .unwrap()
        .is_none());

    let accepted = submit(&client, &base, "synthetic-issuer-check")
        .browser_as(invitee)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);
    let member = organization_members::Entity::find()
        .filter(organization_members::Column::OrganizationId.eq(org.id))
        .filter(organization_members::Column::UserId.eq(invitee))
        .one(db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(member.issuer, common::PLATFORM_ISSUER);
}

#[tokio::test]
#[serial]
async fn expired_pending_reissues_and_duplicate_roles_deduplicate_across_http_sql_and_outbox() {
    use hive_domain::port::OrganizationInvitationReadRepository;
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let (fixture, base, client, openfga) = setup_test_server().await.unwrap();
    let db = fixture.db();
    let owner = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(&db, owner).await.unwrap();
    allow_organization_write(&openfga, owner, org.id).await;
    let email = format!("reissue-{}@example.test", &Uuid::new_v4().to_string()[..8]);

    let expired = DbFixtures::organization_invitation()
        .organization_id(org.id)
        .invited_by_user_id(owner)
        .aggregate_id(&email)
        .proof("synthetic-expired-pending")
        .commit(db.clone())
        .await
        .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE organization_invitations SET expires_at = clock_timestamp() - interval '2 hours' WHERE id = $1",
        [expired.id.into()],
    ))
    .await
    .unwrap();
    let repo = hive_infra::repository::OrganizationInvitationReadRepositoryImpl::new(db.clone());
    assert!(repo
        .find_by_organization_and_aggregate_id_status(
            &org.id,
            &email,
            &hive_domain::InvitationStatus::Pending,
        )
        .await
        .unwrap()
        .is_none());

    let dup_body = serde_json::json!({
        "email": email,
        "roles": [
            {"organization_id": org.id, "resource": "organization", "permissions": "Read"},
            {"organization_id": org.id, "resource": "organization", "permissions": "Read"}
        ],
        "message": "Dedup and reissue"
    });
    let reissued = client
        .post(format!("{base}/api/organizations/{}/invitations", org.id))
        .browser_as(owner)
        .json(&dup_body)
        .send()
        .await
        .unwrap();
    assert_eq!(reissued.status(), StatusCode::OK);
    let body: serde_json::Value = reissued.json().await.unwrap();
    assert_eq!(body["roles"].as_array().unwrap().len(), 1);
    let _token = common::invitation::delivered(&fixture, &body).await;

    let old_row = organization_invitations::Entity::find_by_id(expired.id)
        .one(db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old_row.status, "Expired");

    let dup = client
        .post(format!("{base}/api/organizations/{}/invitations", org.id))
        .browser_as(owner)
        .json(&dup_body)
        .send()
        .await
        .unwrap();
    assert!(!dup.status().is_success());

    let payload_str: String = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT payload_json::text AS payload FROM rustycog_outbox_events
              WHERE aggregate_id=$1 AND event_type='invitation_created'
                AND payload_json #>> '{data,invitation_id}'=$2",
            [org.id.into(), body["id"].as_str().unwrap().into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "payload")
        .unwrap();
    let event: serde_json::Value = serde_json::from_str(&payload_str).unwrap();
    assert_eq!(event["data"]["roles"].as_array().unwrap().len(), 1);
}
