//! Downstream admission controls use the real app, listener, PG and auth wiring.

mod common;

use common::{browser_subject, BrowserSessionRequest, PLATFORM_ISSUER};
use manifesto_infra::repository::entity::projects;
use rustycog::http::UserIdExtractor;
use rustycog::testing::http::jwt::{
    create_rs256_jwt_token_with_issuer, test_rs256_jwks_json_with_iss, TEST_JWT_AUDIENCE,
};
use sea_orm::{EntityTrait, PaginatorTrait};
use serial_test::serial;
use uuid::Uuid;

#[tokio::test]
#[serial]
async fn direct_legacy_bearer_and_forged_principal_are_refused_without_mutation() {
    let (fixture, gateway_url, gateway_client, _openfga, _components) =
        common::setup_test_server().await.expect("Manifesto setup");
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
    // Prove the retired bearer is valid for this exact issuer and published
    // key before asking the application to refuse it.
    let legacy_bearer = create_rs256_jwt_token_with_issuer(user, PLATFORM_ISSUER);
    let jwks = test_rs256_jwks_json_with_iss(PLATFORM_ISSUER);
    let verifier = UserIdExtractor::from_inline_jwks(&jwks, Some(TEST_JWT_AUDIENCE)).unwrap();
    let principal = verifier.extract_principal(&legacy_bearer).await.unwrap();
    assert_eq!(
        (principal.iss.as_str(), principal.sub),
        (PLATFORM_ISSUER, user)
    );
    let publisher = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path("/jwks"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_raw(jwks, "application/json"))
        .expect(1)
        .mount(&publisher)
        .await;

    let (_direct_server, direct_url) = fixture.direct_server().await.expect("direct listener");
    let (_legacy_server, legacy_url) = fixture
        .legacy_bearer_server(format!("{}/jwks", publisher.uri()))
        .await
        .expect("non-mesh retirement listener");
    let direct_client = reqwest::Client::new();
    for request in [
        direct_client
            .post(format!("{legacy_url}/api/projects"))
            .bearer_auth(legacy_bearer),
        direct_client
            .post(format!("{direct_url}/api/projects"))
            .header("x-principal-iss", PLATFORM_ISSUER)
            .header("x-principal-sub", user.to_string()),
    ] {
        let response = request
            .json(&payload)
            .send()
            .await
            .expect("direct refusal response");
        assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(
            projects::Entity::find()
                .count(&*db)
                .await
                .expect("count projects"),
            before,
            "refused direct admission must not create a project"
        );
    }
}
