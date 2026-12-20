//! Private, verified Manifesto-to-Hive decision endpoint.
use axum::{
    body::to_bytes,
    extract::{Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use hive_application::command::directory::{ProjectAccess, ProjectDecision, ProjectReadQuery};
use hive_configuration::directory_enrollment::ProjectPeer;
use rustycog::http::{AppState, PeerClientCertificate};
use sha2::{Digest, Sha256};
use std::time::Duration;
use subtle::ConstantTimeEq;

const HEADER: &str = "x-hive-directory-decision";

pub fn routes(state: AppState, peer: ProjectPeer) -> Router {
    Router::new()
        .route("/hive/internal/directory/v1/project-access", post(access))
        .route("/hive/internal/directory/v1/project-reads", post(reads))
        .with_state((ProjectAccess::new(state.command_service), peer))
}

fn admitted(peer: &ProjectPeer, request: &Request) -> bool {
    let Some(certificate) = request.extensions().get::<PeerClientCertificate>() else {
        return false;
    };
    let headers = request.headers();
    if headers.contains_key(header::COOKIE)
        || headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::ORIGIN)
        || headers.get_all(HEADER).iter().count() != 1
        || certificate.der.is_empty()
        || certificate.der.len() > 16384
    {
        return false;
    }
    let Some(token) = headers
        .get(HEADER)
        .filter(|v| (43..=256).contains(&v.as_bytes().len()))
    else {
        return false;
    };
    let leaf: [u8; 32] = Sha256::digest(&certificate.der).into();
    let verifier: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    bool::from(leaf.ct_eq(&peer.client_leaf_sha256) & verifier.ct_eq(&peer.token_sha256))
}

async fn input<T: serde::de::DeserializeOwned>(
    peer: &ProjectPeer,
    request: Request,
) -> Result<T, StatusCode> {
    if !admitted(peer, &request) {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.uri().query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let body = tokio::time::timeout(Duration::from_secs(2), to_bytes(request.into_body(), 2048))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)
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
