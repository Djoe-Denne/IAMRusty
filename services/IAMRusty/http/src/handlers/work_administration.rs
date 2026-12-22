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
    http::{AppState, PeerClientCertificate, PeerWorkloadIdentity},
    permission::PrincipalRef,
};
use serde::Deserialize;
use std::sync::Arc;
use uuid::Uuid;

pub struct HivePeer {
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

pub async fn dispatch(
    State(state): State<AppState>,
    Path(organization): Path<Uuid>,
    Extension(expected): Extension<Arc<HivePeer>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let headers = request.headers();
    let peer_matches = request
        .extensions()
        .get::<Arc<PeerWorkloadIdentity>>()
        .is_some_and(|identity| {
            identity
                .dns_sans()
                .iter()
                .any(|san| san.eq_ignore_ascii_case(&expected.san))
        })
        || request
            .extensions()
            .get::<PeerClientCertificate>()
            .is_some_and(|cert| peer_has_san(&cert.der, &expected.san));
    if headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::COOKIE)
        || headers.get_all("x-iam-internal-token").iter().count() != 1
        || !peer_matches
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

#[cfg(test)]
mod tests {
    use super::{dispatch, HivePeer};
    use axum::{
        body::Body,
        extract::{Extension, Path, State},
        http::{Request, StatusCode},
    };
    use rustycog::{
        command::{CommandRegistry, GenericCommandService},
        http::{AppState, UserIdExtractor},
        permission::InMemoryPermissionChecker,
    };
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn dispatch_fails_closed_without_verified_peer_identity() {
        let state = AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(
                CommandRegistry::default(),
            ))),
            UserIdExtractor::from_resolved_secret("synthetic-work-admin-test").expect("extractor"),
            Arc::new(InMemoryPermissionChecker::new()),
        );
        let peer = Arc::new(HivePeer {
            san: "hive".into(),
            token: "test-internal-token".into(),
        });
        let req = Request::post("/internal/work-admin")
            .header("x-iam-internal-token", "test-internal-token")
            .body(Body::empty())
            .expect("req");
        let err = dispatch(State(state), Path(Uuid::new_v4()), Extension(peer), req)
            .await
            .expect_err("must reject unauthenticated peer");
        assert_eq!(err, StatusCode::FORBIDDEN);
    }
}
