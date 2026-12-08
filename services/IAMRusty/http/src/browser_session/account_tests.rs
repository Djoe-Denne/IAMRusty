//! Positive mesh transport through the real `GetUserCommand` handler.
use super::{response_policy, ADMITTED_BROWSER_SESSION};
use axum::{
    body::to_bytes,
    extract::Request,
    http::{header, StatusCode},
    middleware, Extension, Router,
};
use iam_application::{
    command::{
        user::{GetUserCommand, GetUserCommandHandler, UserErrorMapper},
        CommandRegistryBuilder, GenericCommandService,
    },
    usecase::user::{UserError, UserProfile, UserUseCase},
};
use iam_domain::{entity::user::User, service::user_service::ProfilePatch};
use rustycog::{
    config::{AuthConfig, JwtAuthConfig, MeshAuthConfig},
    http::{AppState, PeerClientCertificate, RouteBuilder, UserIdExtractor},
    permission::InMemoryPermissionChecker,
};
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tower::ServiceExt;

const ISSUER: &str = "https://browser-command.example.invalid/iam";

struct AccountFixture {
    user: User,
    reads: AtomicUsize,
}

#[async_trait::async_trait]
impl UserUseCase for AccountFixture {
    async fn get_user(&self, id: uuid::Uuid) -> Result<UserProfile, UserError> {
        assert_eq!(id, self.user.id);
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(UserProfile {
            user: self.user.clone(),
            email: Some("command@example.invalid".into()),
            github_linked: true,
        })
    }

    async fn patch_profile(
        &self,
        _: uuid::Uuid,
        _: ProfilePatch,
    ) -> Result<UserProfile, UserError> {
        Err(UserError::RepositoryError("unexpected mutation".into()))
    }

    async fn validate_access_token(&self, _: &str) -> Result<uuid::Uuid, UserError> {
        Err(UserError::InvalidToken)
    }
}

fn account_router(fixture: Arc<AccountFixture>) -> Router {
    let registry = CommandRegistryBuilder::new()
        .register::<GetUserCommand, _>(
            "get_user".into(),
            Arc::new(GetUserCommandHandler::new(fixture)),
            Arc::new(UserErrorMapper),
        )
        .build();
    let auth = AuthConfig {
        jwt: JwtAuthConfig {
            platform_issuer: Some(ISSUER.into()),
            allow_historical_platform_issuer: Some(false),
            audience: Some("fixture".into()),
            jwks_url: Some("http://127.0.0.1:9/iam/.well-known/jwks.json".into()),
            ..JwtAuthConfig::default()
        },
        mesh: MeshAuthConfig {
            trusted_gateway_san: "envoy-mesh".into(),
        },
        ..AuthConfig::default()
    };
    let state = AppState::new(
        Arc::new(GenericCommandService::new(Arc::new(registry))),
        UserIdExtractor::new(auth).expect("fixture verifier"),
        Arc::new(InMemoryPermissionChecker::new()),
    );
    crate::replicated_browser_routes(RouteBuilder::new(state), None)
        .into_router()
        .layer(Extension(
            crate::PlatformIssuer::new(ISSUER.into()).expect("issuer"),
        ))
        .layer(middleware::from_fn(response_policy))
}

#[tokio::test]
async fn replicated_account_executes_registered_get_user_and_returns_safe_profile() {
    let fixture = Arc::new(AccountFixture {
        user: User::new("meshaccount".into(), None),
        reads: AtomicUsize::new(0),
    });
    let router = account_router(fixture.clone());
    let certificate = rcgen::generate_simple_self_signed(vec!["envoy-mesh".into()])
        .expect("fixture peer certificate");
    let mut request = Request::get("/api/browser/account")
        .header("x-principal-iss", ISSUER)
        .header("x-principal-sub", fixture.user.id.to_string())
        .header(ADMITTED_BROWSER_SESSION, "verified")
        .body(axum::body::Body::empty())
        .expect("mesh request");
    request.extensions_mut().insert(PeerClientCertificate {
        der: certificate.cert.der().to_vec(),
    });
    let response = router.oneshot(request).await.expect("account response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(fixture.reads.load(Ordering::SeqCst), 1);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let body = to_bytes(response.into_body(), 4096)
        .await
        .expect("account body");
    let actual: serde_json::Value = serde_json::from_slice(&body).expect("safe account JSON");
    assert_eq!(
        actual,
        json!({
            "id": fixture.user.id.to_string(), "username": "meshaccount",
            "email": "command@example.invalid", "avatar_url": null, "github_linked": true,
        })
    );
}
