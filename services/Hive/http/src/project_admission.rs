//! Private, verified Manifesto-to-Hive decision endpoint.
use axum::{
    body::to_bytes,
    extract::{Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use hive_application::command::{
    custody::{ProjectCommand, ProjectRequest},
    directory::{ProjectAccess, ProjectDecision, ProjectReadBatchQuery, ProjectReadQuery},
};
use hive_configuration::directory_enrollment::ProjectPeer;
use rustycog::command::CommandContext;
use rustycog::http::{AppState, PeerClientCertificate};
use sha2::{Digest, Sha256};
use std::time::Duration;
use subtle::ConstantTimeEq;

const HEADER: &str = "x-hive-directory-decision";
const CUSTODY: &str = "x-hive-project-custody";

pub fn routes(state: AppState, peer: ProjectPeer) -> Router {
    Router::new()
        .route("/hive/internal/directory/v1/project-access", post(access))
        .route("/hive/internal/directory/v1/project-reads", post(reads))
        .route(
            "/hive/internal/directory/v1/project-reads-batch",
            post(reads_batch),
        )
        .route(
            "/hive/internal/directory/v1/organization-status",
            post(organization_status),
        )
        .route(
            "/hive/internal/directory/v1/organization-admins",
            post(organization_admins),
        )
        .with_state((
            ProjectAccess::new(state.command_service.clone()),
            peer.clone(),
        ))
        .merge(
            Router::new()
                .route("/hive/internal/directory/v1/project-content", post(content))
                .with_state((state, peer)),
        )
}

fn admitted(peer: &ProjectPeer, request: &Request, action: &str) -> bool {
    let (expected, forbidden) = match action {
        HEADER => (peer.token_sha256, CUSTODY),
        CUSTODY => match peer.custody_token_sha256 {
            Some(pin) if pin != [0; 32] && pin != peer.token_sha256 => (pin, HEADER),
            _ => return false,
        },
        _ => return false,
    };
    let Some(certificate) = request.extensions().get::<PeerClientCertificate>() else {
        return false;
    };
    let headers = request.headers();
    if headers.contains_key(header::COOKIE)
        || headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::ORIGIN)
        || headers.contains_key(forbidden)
        || headers.get_all(action).iter().count() != 1
        || certificate.der.is_empty()
        || certificate.der.len() > 16384
    {
        return false;
    }
    let Some(token) = headers
        .get(action)
        .filter(|v| (43..=256).contains(&v.as_bytes().len()))
    else {
        return false;
    };
    let leaf: [u8; 32] = Sha256::digest(&certificate.der).into();
    let verifier: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    bool::from(leaf.ct_eq(&peer.client_leaf_sha256) & verifier.ct_eq(&expected))
}

async fn input_with_limit<T: serde::de::DeserializeOwned>(
    peer: &ProjectPeer,
    request: Request,
    max_bytes: usize,
) -> Result<T, StatusCode> {
    if !admitted(peer, &request, HEADER) {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.uri().query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let body = tokio::time::timeout(
        Duration::from_secs(2),
        to_bytes(request.into_body(), max_bytes),
    )
    .await
    .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
    .map_err(|_| StatusCode::BAD_REQUEST)?;
    serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)
}

async fn input<T: serde::de::DeserializeOwned>(
    peer: &ProjectPeer,
    request: Request,
) -> Result<T, StatusCode> {
    input_with_limit(peer, request, 2048).await
}

async fn reads(
    State((decisions, peer)): State<(ProjectAccess, ProjectPeer)>,
    request: Request,
) -> Result<Response, StatusCode> {
    let scope = decisions
        .reads(input::<ProjectReadQuery>(&peer, request).await?)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(scope)).into_response())
}

async fn reads_batch(
    State((decisions, peer)): State<(ProjectAccess, ProjectPeer)>,
    request: Request,
) -> Result<Response, StatusCode> {
    let query = input_with_limit::<ProjectReadBatchQuery>(&peer, request, 8192).await?;
    let scope = decisions
        .reads_batch(query)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(scope)).into_response())
}

async fn access(
    State((decisions, peer)): State<(ProjectAccess, ProjectPeer)>,
    request: Request,
) -> Result<Response, StatusCode> {
    let verdict = decisions
        .resolve(input::<ProjectDecision>(&peer, request).await?)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(verdict)).into_response())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OrgScopeRequest {
    organization: uuid::Uuid,
}

async fn organization_status(
    State((decisions, peer)): State<(ProjectAccess, ProjectPeer)>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: OrgScopeRequest = input(&peer, request).await?;
    let archived = decisions
        .is_organization_archived(req.organization)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "archived": archived })),
    )
        .into_response())
}

async fn organization_admins(
    State((decisions, peer)): State<(ProjectAccess, ProjectPeer)>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: OrgScopeRequest = input(&peer, request).await?;
    let admins = decisions
        .list_active_admins(req.organization)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "admins": admins })),
    )
        .into_response())
}

async fn content(
    State((state, peer)): State<(AppState, ProjectPeer)>,
    request: Request,
) -> Result<Response, StatusCode> {
    if !admitted(&peer, &request, CUSTODY) {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.uri().query().is_some()
        || request
            .headers()
            .get(header::CONTENT_TYPE)
            .is_none_or(|value| value != "application/json")
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let body = tokio::time::timeout(Duration::from_secs(2), to_bytes(request.into_body(), 16384))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let input: ProjectRequest =
        serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    let result = state
        .command_service
        .execute_once(ProjectCommand::new(input), CommandContext::new())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response())
}

#[cfg(test)]
mod batch_route_tests {
    use super::{routes, HEADER};
    use async_trait::async_trait;
    use axum::body::{to_bytes, Body};
    use axum::http::{header, Request, StatusCode};
    use hive_application::command::directory::ResolveProjectReadsBatch;
    use hive_configuration::directory_enrollment::ProjectPeer;
    use rustycog::command::{
        CommandError, CommandErrorMapper, CommandHandler, CommandRegistryBuilder,
        GenericCommandService,
    };
    use rustycog::config::{AuthConfig, JwtAuthConfig};
    use rustycog::http::{AppState, PeerClientCertificate, UserIdExtractor};
    use rustycog::permission::{InMemoryPermissionChecker, PrincipalRef};
    use sha2::{Digest, Sha256};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;
    use tower::ServiceExt;
    use uuid::Uuid;

    struct StubBatchHandler {
        org: Uuid,
        project: Uuid,
    }

    #[async_trait]
    impl CommandHandler<ResolveProjectReadsBatch> for StubBatchHandler {
        async fn handle(
            &self,
            _command: ResolveProjectReadsBatch,
        ) -> Result<BTreeMap<Uuid, BTreeSet<Uuid>>, CommandError> {
            Ok(BTreeMap::from([(self.org, BTreeSet::from([self.project]))]))
        }
    }

    struct StubMapper;
    impl CommandErrorMapper for StubMapper {
        fn map_error(&self, _: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
            CommandError::infrastructure("err", "err")
        }
    }

    fn batch_test_app(org: Uuid, project: Uuid, cert_der: &[u8], token: &str) -> axum::Router {
        let peer = ProjectPeer {
            client_leaf_sha256: Sha256::digest(cert_der).into(),
            token_sha256: Sha256::digest(token.as_bytes()).into(),
            custody_token_sha256: None,
        };
        let registry = CommandRegistryBuilder::new()
            .register::<ResolveProjectReadsBatch, _>(
                "resolve_directory_project_reads_batch".to_owned(),
                Arc::new(StubBatchHandler { org, project }),
                Arc::new(StubMapper),
            )
            .build();
        let extractor = UserIdExtractor::new(AuthConfig {
            jwt: JwtAuthConfig {
                hs256_secret: Some("0123456789abcdef0123456789abcdef".to_owned()),
                platform_issuer: Some("https://iam.test".to_owned()),
                allow_historical_platform_issuer: Some(false),
                allowed_algorithms: vec!["HS256".to_owned()],
                ..JwtAuthConfig::default()
            },
            ..AuthConfig::default()
        })
        .expect("extractor");
        let state = AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(registry))),
            extractor,
            Arc::new(InMemoryPermissionChecker::new()),
        );
        routes(state, peer)
    }

    #[tokio::test]
    async fn project_reads_batch_route_enforces_mtls_token_and_returns_no_store_map() {
        let org = Uuid::new_v4();
        let project = Uuid::new_v4();
        let cert_der = b"fake-peer-leaf-der-bytes".to_vec();
        let token = "batch-decision-token-value-0123456789abcdef0123456789";
        let app = batch_test_app(org, project, &cert_der, token);
        let actor = PrincipalRef::new("https://iam.test", Uuid::new_v4()).expect("actor");
        let payload = serde_json::json!({"organizations": [org], "actor": actor}).to_string();

        let no_cert = Request::builder()
            .method("POST")
            .uri("/hive/internal/directory/v1/project-reads-batch")
            .header(HEADER, token)
            .body(Body::from(payload.clone()))
            .expect("req");
        assert_eq!(
            app.clone().oneshot(no_cert).await.expect("resp").status(),
            StatusCode::FORBIDDEN
        );

        let mut with_query = Request::builder()
            .method("POST")
            .uri("/hive/internal/directory/v1/project-reads-batch?extra=1")
            .header(HEADER, token)
            .body(Body::from(payload.clone()))
            .expect("req");
        with_query.extensions_mut().insert(PeerClientCertificate {
            der: cert_der.clone(),
        });
        assert_eq!(
            app.clone()
                .oneshot(with_query)
                .await
                .expect("resp")
                .status(),
            StatusCode::BAD_REQUEST
        );

        let mut bad_json = Request::builder()
            .method("POST")
            .uri("/hive/internal/directory/v1/project-reads-batch")
            .header(HEADER, token)
            .body(Body::from("{not-json"))
            .expect("req");
        bad_json.extensions_mut().insert(PeerClientCertificate {
            der: cert_der.clone(),
        });
        assert_eq!(
            app.clone().oneshot(bad_json).await.expect("resp").status(),
            StatusCode::BAD_REQUEST
        );

        let mut empty_batch = Request::builder()
            .method("POST")
            .uri("/hive/internal/directory/v1/project-reads-batch")
            .header(HEADER, token)
            .body(Body::from(
                serde_json::json!({"organizations": [], "actor": actor}).to_string(),
            ))
            .expect("req");
        empty_batch.extensions_mut().insert(PeerClientCertificate {
            der: cert_der.clone(),
        });
        assert_eq!(
            app.clone()
                .oneshot(empty_batch)
                .await
                .expect("resp")
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        let mut valid = Request::builder()
            .method("POST")
            .uri("/hive/internal/directory/v1/project-reads-batch")
            .header(HEADER, token)
            .body(Body::from(payload))
            .expect("req");
        valid
            .extensions_mut()
            .insert(PeerClientCertificate { der: cert_der });
        let resp = app.oneshot(valid).await.expect("resp");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let body = to_bytes(resp.into_body(), 4096).await.expect("body");
        let decoded: BTreeMap<Uuid, Vec<Uuid>> = serde_json::from_slice(&body).expect("json");
        assert_eq!(decoded.get(&org), Some(&vec![project]));
    }
}
