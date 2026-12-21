use async_trait::async_trait;
use common::BrowserRequest as _;
use hive_configuration::AppConfig;
use hive_http::SERVICE_PREFIX;
use hive_migration::{Migrator, MigratorTrait};
use hive_setup::app::AppBuilder;
use reqwest::Client;
use reqwest::StatusCode;
use rustycog::config::ServerConfig;
use rustycog::testing::{ServiceTestDescriptor, TestFixture};
use serial_test::serial;
use std::sync::Arc;
use uuid::Uuid;

use hive_application::dto::member::{AddMemberRequest, MemberResponse};
use hive_application::dto::organization::{CreateOrganizationRequest, OrganizationResponse};
use hive_application::dto::role::{MemberRole, MemberRolePermission};

mod common;
use common::{fixtures::db::DbFixtures, Permission, ResourceRef};

const SENTINEL_SYNC_QUEUE: &str = "test-sentinel-sync-events";
const DEFAULT_QUEUE: &str = "test-hive-default-events";

struct HiveSqsTestDescriptor;

static BROWSER_SERVER: std::sync::Mutex<Option<(rustycog::http::OwnedHttpServer, String, Client)>> =
    std::sync::Mutex::new(None);

struct SqsTestFixture {
    _browser_server: rustycog::http::OwnedHttpServer,
    fixture: TestFixture,
}

impl std::ops::Deref for SqsTestFixture {
    type Target = TestFixture;

    fn deref(&self) -> &Self::Target {
        &self.fixture
    }
}

fn enable_sqs_for_this_test_binary() {
    unsafe {
        std::env::set_var("HIVE_QUEUE__ENABLED", "true");
    }
}

#[async_trait]
impl ServiceTestDescriptor<TestFixture> for HiveSqsTestDescriptor {
    type Config = AppConfig;

    async fn build_app(
        &self,
        _config: AppConfig,
        _server_config: ServerConfig,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn run_app(
        &self,
        mut config: AppConfig,
        server_config: ServerConfig,
    ) -> anyhow::Result<()> {
        common::browser_gateway::configure(&mut config.auth)?;
        config.delivery_public_key =
            Some(delivery_envelope::fixture_key().public_key().to_base64());
        let app = AppBuilder::new(config)
            .with_outbound(hive_setup::HiveOutboundOverrides {
                verified_address: Some(Arc::new(common::invitation::Addresses)),
                ..Default::default()
            })
            .build()
            .await?;
        let browser = common::browser_gateway::start(
            axum::Router::new().nest(SERVICE_PREFIX, app.router()),
            SERVICE_PREFIX,
        )
        .await?;
        *BROWSER_SERVER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(browser);
        // Keep the real application runner: it owns the outbox dispatcher and
        // queue publisher. The extra browser listener serves the same app state.
        app.run(server_config).await?;
        Ok(())
    }

    async fn run_migrations_up(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        Migrator::up(connection, None).await?;
        Ok(())
    }

    async fn run_migrations_down(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        // This private descriptor uses the same disposable fixture database.
        // Keep production provenance rollback forbidden while resetting tests.
        Migrator::fresh(connection).await?;
        Ok(())
    }

    fn has_db(&self) -> bool {
        true
    }

    fn has_sqs(&self) -> bool {
        true
    }

    fn has_openfga(&self) -> bool {
        true
    }

    fn openfga_authorization_model_json(&self) -> Option<&'static str> {
        Some(include_str!("../../../ops/openfga/model.json"))
    }
}

async fn setup_sqs_test_server(
) -> Result<(SqsTestFixture, String, Client, common::TestOpenFga), Box<dyn std::error::Error>> {
    enable_sqs_for_this_test_binary();

    let descriptor = Arc::new(HiveSqsTestDescriptor);
    let fixture = TestFixture::new(descriptor.clone()).await?;
    let openfga = fixture.openfga().clone();
    let _direct =
        rustycog::testing::setup_test_server::<HiveSqsTestDescriptor, TestFixture>(descriptor)
            .await?;
    let (server, base, client) = BROWSER_SERVER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .ok_or_else(|| anyhow::anyhow!("SQS browser listener was not built"))?;

    Ok((
        SqsTestFixture {
            fixture,
            _browser_server: server,
        },
        base,
        client,
        openfga,
    ))
}

async fn clear_routing_queues(fixture: &TestFixture) {
    let sqs = fixture.sqs();
    let _ = sqs
        .get_all_messages_from_queue(SENTINEL_SYNC_QUEUE, 1)
        .await;
    let _ = sqs.get_all_messages_from_queue(DEFAULT_QUEUE, 1).await;
}

async fn wait_for_single_event(
    fixture: &TestFixture,
    expected_event_type: &str,
) -> serde_json::Value {
    let messages = fixture
        .sqs()
        .wait_for_messages_from_queue(SENTINEL_SYNC_QUEUE, 1, 10)
        .await
        .expect("expected event to be published to SentinelSync queue");

    let event: serde_json::Value =
        serde_json::from_str(&messages[0]).expect("SQS message should be valid JSON");
    assert_eq!(event["event_type"], expected_event_type);

    let default_messages = fixture
        .sqs()
        .get_all_messages_from_queue(DEFAULT_QUEUE, 1)
        .await
        .expect("default queue should be readable");
    assert!(
        default_messages.is_empty(),
        "mapped Hive event should not be routed through the default queue"
    );

    event
}

fn assert_aggregate_id(event: &serde_json::Value, expected_id: Uuid) {
    assert_eq!(
        event["aggregate_id"].as_str().unwrap(),
        expected_id.to_string()
    );
}

fn assert_payload_uuid(event: &serde_json::Value, field: &str, expected_id: Uuid) {
    assert_eq!(
        event_payload(event)[field].as_str().unwrap(),
        expected_id.to_string()
    );
}

fn event_payload(event: &serde_json::Value) -> &serde_json::Value {
    &event["data"]["data"]
}

#[tokio::test]
#[serial]
async fn invitation_is_sealed_for_telegraph_and_absent_from_authorization_queues() {
    let (fixture, base, client, openfga) = setup_sqs_test_server().await.unwrap();
    clear_routing_queues(&fixture).await;
    let owner = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner)
        .await
        .unwrap();
    openfga
        .allow(
            common::browser_subject(owner),
            Permission::Write,
            ResourceRef::new("organization", org.id),
        )
        .await
        .unwrap();
    let recipient = "invitation-routing@example.test";
    let response = client.post(format!("{base}/api/organizations/{}/invitations", org.id))
        .browser_as(owner)
        .json(&serde_json::json!({
            "email": recipient,
            "roles": [{"organization_id": org.id, "resource": "organization", "permissions": "Read"}]
        }))
        .send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let created: serde_json::Value = response.json().await.unwrap();
    assert!(created.get("token").is_none());
    let sqs = fixture.sqs();
    let messages = sqs
        .wait_for_messages_from_queue("test-telegraph-events", 1, 10)
        .await
        .expect("Telegraph receives the committed intent");
    let event: serde_json::Value = serde_json::from_str(&messages[0]).unwrap();
    assert_eq!(event["event_type"], "invitation_created");
    assert_eq!(event["version"], 2);
    assert_aggregate_id(&event, org.id);
    let data = event_payload(&event);
    assert_eq!(data["invitation_id"], created["id"]);
    assert_eq!(data["event_id"], event["event_id"]);
    assert_eq!(data["email"], recipient);
    let proof =
        delivery_envelope::open_fixture(&event["data"], delivery_envelope::Purpose::Invitation)
            .expect("open fixture delivery");
    assert!(!messages[0].contains(proof.as_str()));
    assert!(!created.to_string().contains(proof.as_str()));
    for queue in [DEFAULT_QUEUE, SENTINEL_SYNC_QUEUE] {
        let unrelated = sqs.get_all_messages_from_queue(queue, 1).await.unwrap();
        assert!(
            unrelated.is_empty(),
            "An invitation reached an unrelated queue"
        );
    }
}

#[tokio::test]
#[serial]
async fn routes_organization_created_to_sentinel_sync_queue() {
    let (fixture, server_url, client, _openfga) = setup_sqs_test_server().await.unwrap();
    clear_routing_queues(&fixture).await;

    let owner_id = Uuid::new_v4();
    let token = owner_id;
    let create_body = CreateOrganizationRequest {
        protection: hive_domain::port::custody::Selection {
            mode: hive_domain::port::custody::Mode::Shared,
            intent: Uuid::new_v4(),
        },
        name: "SQS Routed Org".to_string(),
        slug: {
            let short_id = &Uuid::new_v4().to_string()[..8];
            format!("sqs-routed-org-{short_id}")
        },
        description: None,
        avatar_url: None,
    };

    let res = client
        .post(format!("{server_url}/api/organizations"))
        .browser_as(token)
        .json(&create_body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let created: OrganizationResponse = res.json().await.unwrap();

    let event = wait_for_single_event(&fixture, "organization_created").await;
    assert_aggregate_id(&event, created.id);
    assert_payload_uuid(&event, "organization_id", created.id);
    assert_payload_uuid(&event, "owner_user_id", owner_id);
}

#[tokio::test]
#[serial]
async fn routes_organization_updated_to_sentinel_sync_queue() {
    let (fixture, server_url, client, openfga) = setup_sqs_test_server().await.unwrap();
    clear_routing_queues(&fixture).await;

    let owner_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("failed to grant organization admin");

    let update = || {
        client
            .put(format!("{server_url}/api/organizations/{}", org.id))
            .browser_as(token)
    };
    let refused = update()
        .json(&serde_json::json!({"description": "private-routing-sentinel"}))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let res = update()
        .json(&serde_json::json!({"name": "SQS Routed Org Updated"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let event = wait_for_single_event(&fixture, "organization_updated").await;
    assert_aggregate_id(&event, org.id);
    assert_eq!(
        event_payload(&event)["organization_name"],
        "SQS Routed Org Updated"
    );
    assert_eq!(
        event_payload(&event)["updated_fields"],
        serde_json::json!(["name"])
    );
    assert!(!event.to_string().contains("private-routing-sentinel"));
    assert_payload_uuid(&event, "organization_id", org.id);
    assert_payload_uuid(&event, "updated_by_user_id", owner_id);
}

#[tokio::test]
#[serial]
async fn routes_member_joined_to_sentinel_sync_queue() {
    let (fixture, server_url, client, openfga) = setup_sqs_test_server().await.unwrap();
    clear_routing_queues(&fixture).await;

    let owner_id = Uuid::new_v4();
    let new_user_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Write,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("failed to grant organization write");

    let body = AddMemberRequest {
        issuer: None,
        user_id: new_user_id,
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

    let event = wait_for_single_event(&fixture, "member_joined").await;
    assert_aggregate_id(&event, org.id);
    assert_payload_uuid(&event, "organization_id", org.id);
    assert_payload_uuid(&event, "user_id", member.user_id);
}

#[tokio::test]
#[serial]
async fn routes_member_removed_to_sentinel_sync_queue() {
    let (fixture, server_url, client, openfga) = setup_sqs_test_server().await.unwrap();
    clear_routing_queues(&fixture).await;

    let owner_id = Uuid::new_v4();
    let removed_user_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org(
        fixture.db().as_ref(),
        owner_id,
        std::collections::HashMap::from([
            (owner_id.to_string(), "owner".to_string()),
            (removed_user_id.to_string(), "read".to_string()),
        ]),
    )
    .await
    .unwrap();

    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Write,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("failed to grant organization write");

    let res = client
        .delete(format!(
            "{server_url}/api/organizations/{}/members/{removed_user_id}",
            org.id
        ))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let event = wait_for_single_event(&fixture, "member_removed").await;
    assert_aggregate_id(&event, org.id);
    assert_payload_uuid(&event, "organization_id", org.id);
    assert_payload_uuid(&event, "user_id", removed_user_id);
}

#[tokio::test]
#[serial]
async fn routes_organization_deleted_to_sentinel_sync_queue() {
    let (fixture, server_url, client, openfga) = setup_sqs_test_server().await.unwrap();
    clear_routing_queues(&fixture).await;

    let owner_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("failed to grant organization admin");

    let res = client
        .delete(format!("{server_url}/api/organizations/{}", org.id))
        .browser_as(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let event = wait_for_single_event(&fixture, "organization_deleted").await;
    assert_aggregate_id(&event, org.id);
    assert_payload_uuid(&event, "organization_id", org.id);
}

#[tokio::test]
#[serial]
async fn routes_member_roles_updated_to_sentinel_sync_queue() {
    let (fixture, server_url, client, openfga) = setup_sqs_test_server().await.unwrap();
    clear_routing_queues(&fixture).await;

    let owner_id = Uuid::new_v4();
    let member_user_id = Uuid::new_v4();
    let token = owner_id;
    let org = DbFixtures::create_org_with_owner(fixture.db().as_ref(), owner_id)
        .await
        .unwrap();

    openfga
        .allow(
            common::browser_subject(owner_id),
            Permission::Write,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("failed to grant organization write");

    let added = client
        .post(format!("{server_url}/api/organizations/{}/members", org.id))
        .browser_as(token)
        .json(&AddMemberRequest {
            issuer: None,
            user_id: member_user_id,
            roles: vec![MemberRole {
                organization_id: org.id,
                resource: "organization".to_string(),
                permissions: MemberRolePermission::Read,
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(added.status(), StatusCode::OK);
    let _ = wait_for_single_event(&fixture, "member_joined").await;

    let res = client
        .patch(format!(
            "{server_url}/api/organizations/{}/members/{member_user_id}",
            org.id
        ))
        .browser_as(token)
        .json(&hive_application::dto::member::UpdateMemberRolesRequest {
            issuer: None,
            roles: vec![MemberRole {
                organization_id: org.id,
                resource: "organization".to_string(),
                permissions: MemberRolePermission::Write,
            }],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let event = wait_for_single_event(&fixture, "member_roles_updated").await;
    assert_aggregate_id(&event, org.id);
    assert_payload_uuid(&event, "organization_id", org.id);
    assert_payload_uuid(&event, "user_id", member_user_id);
}
