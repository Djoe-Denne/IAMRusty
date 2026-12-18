//! Private RPC. A shared credential alone cannot identify Hive.
use crate::rate_limit::{constant_time_token_eq, peer_has_san};
use axum::{
    extract::{Extension, FromRequest, Path, Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use iam_application::command::work_connection::administration::{
    AdministrationError, WorkAdministration, WorkRequest,
};
use rustycog::{
    http::{AppState, PeerClientCertificate},
    permission::PrincipalRef,
};
use serde::Deserialize;
use std::sync::Arc;
use uuid::Uuid;

pub(crate) struct HivePeer {
    pub san: String,
    pub token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Actor {
    issuer: String,
    subject: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    actor: Actor,
    correlation_id: Uuid,
    request: WorkRequest,
}

pub(crate) async fn dispatch(
    State(state): State<AppState>,
    Path(organization): Path<Uuid>,
    Extension(expected): Extension<Arc<HivePeer>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let headers = request.headers();
    if headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::COOKIE)
        || headers.get_all("x-iam-internal-token").iter().count() != 1
        || !request
            .extensions()
            .get::<PeerClientCertificate>()
            .is_some_and(|cert| peer_has_san(&cert.der, &expected.san))
        || !headers.get("x-iam-internal-token").is_some_and(|value| {
            constant_time_token_eq(value.as_bytes(), expected.token.as_bytes())
        })
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.uri().query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let Json(call) = Json::<Call>::from_request(request, &state)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let principal = PrincipalRef::new(call.actor.issuer, call.actor.subject)
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let result = WorkAdministration::new(state.command_service.clone())
        .execute(organization, &principal, call.correlation_id, call.request)
        .await
        .map_err(|error| match error {
            AdministrationError::Invalid => StatusCode::BAD_REQUEST,
            AdministrationError::Forbidden => StatusCode::FORBIDDEN,
            AdministrationError::NotFound => StatusCode::NOT_FOUND,
            AdministrationError::Conflict => StatusCode::CONFLICT,
            AdministrationError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        })?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response())
}
