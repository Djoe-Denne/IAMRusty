//! Downstream admission controls use the real app, listener, PG and auth wiring.

mod common;

use common::{browser_subject, BrowserSessionRequest, PLATFORM_ISSUER};
use manifesto_infra::repository::entity::projects;
use sea_orm::{EntityTrait, PaginatorTrait};
use serial_test::serial;
use uuid::Uuid;

#[tokio::test]
#[serial]
async fn project_creation_requires_a_principal_from_the_gateway() {
    let (fixture, gateway_url, gateway_client, _openfga, _components) =
        Box::pin(common::setup_test_server())
            .await
            .expect("Manifesto setup");
    let user = Uuid::new_v4();
    let payload = serde_json::json!({
        "name": "Browser admission witness",
        "owner_type": "personal",
        "visibility": "private"
    });

    // The same protected mutation is reachable through the authenticated peer.
    let admitted = gateway_client
        .post(format!("{gateway_url}/api/projects"))
        .browser_session(browser_subject(user))
        .json(&payload)
        .send()
        .await
        .expect("admitted create");
    assert_eq!(admitted.status(), reqwest::StatusCode::CREATED);

    let db = fixture.db();
    let before = projects::Entity::find()
        .count(&*db)
        .await
        .expect("count projects");
    let (_direct_server, direct_url) = fixture.direct_server().await.expect("direct listener");
    let direct_client = reqwest::Client::new();
    for (case, request, expected) in [
        (
            "gateway peer without principal headers",
            gateway_client.post(format!("{gateway_url}/api/projects")),
            reqwest::StatusCode::UNAUTHORIZED,
        ),
        (
            "principal headers without gateway peer",
            direct_client
                .post(format!("{direct_url}/api/projects"))
                .header("x-principal-iss", PLATFORM_ISSUER)
                .header("x-principal-sub", user.to_string()),
            reqwest::StatusCode::FORBIDDEN,
        ),
    ] {
        let response = request
            .json(&payload)
            .send()
            .await
            .expect("refusal response");
        assert_eq!(response.status(), expected, "{case}");
        assert_eq!(
            projects::Entity::find()
                .count(&*db)
                .await
                .expect("count projects"),
            before,
            "{case} must not create a project"
        );
    }
}
