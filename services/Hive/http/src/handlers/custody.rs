use axum::{
    body::to_bytes,
    extract::{Path, Request, State},
    http::{header, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json,
};
use hive_application::command::custody::Administration;
use hive_domain::port::custody::Action;
use rustycog::{
    command::{CommandContext, CommandError},
    http::{AppState, AuthPrincipal, RouteBuilder},
};
use uuid::Uuid;

pub fn routes(builder: RouteBuilder) -> RouteBuilder {
    // The command enforces uncached OpenFGA, current withdrawal and writer
    // permissions. A provider outage must not remove this recovery path.
    builder
        .route(
            "/api/organizations/{organization_id}/protection",
            get(dispatch).post(dispatch),
        )
        .authenticated()
}

async fn dispatch(
    State(state): State<AppState>,
    Path(organization): Path<Uuid>,
    actor: AuthPrincipal,
    request: Request,
) -> Result<Response, StatusCode> {
    let (parts, body) = request.into_parts();
    if parts.uri.query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let bytes = to_bytes(body, 2048)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let operation = if parts.method == Method::GET && bytes.is_empty() {
        Action::Report
    } else if parts.method == Method::POST
        && parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            == Some("application/json")
    {
        let parsed = serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
        if parsed == Action::Report {
            return Err(StatusCode::BAD_REQUEST);
        }
        if let Some(resp) = crate::error::step_up_denial(
            &parts.headers,
            browser_session_proof::step_up::HighBlastRadiusAction::OrganizationCustodyChange,
        ) {
            return Ok(resp);
        }
        parsed
    } else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let command = Administration::new(organization, actor.principal, operation);
    let result = state
        .command_service
        .execute_once(command, CommandContext::new())
        .await;
    if let Err(error) = &result {
        if let Some(response) = crate::organization_admission::command_refusal(error) {
            return Ok(response);
        }
    }
    let report = result.map_err(|error| match error {
        CommandError::Validation { .. } => StatusCode::BAD_REQUEST,
        CommandError::Authentication { .. } => StatusCode::FORBIDDEN,
        CommandError::Business { .. } => StatusCode::CONFLICT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    })?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(report)).into_response())
}
