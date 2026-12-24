use axum::{
    body::to_bytes,
    extract::{Path, Request, State},
    http::{header, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json,
};
use hive_application::command::directory::{DirectoryCommand, Operation};
use hive_application::organization_admission::Operation as BudgetOperation;
use rustycog::{
    command::{CommandContext, CommandError},
    http::{AppState, AuthPrincipal, RouteBuilder},
};
use uuid::Uuid;

pub fn routes(builder: RouteBuilder) -> RouteBuilder {
    // The handler performs a fresh OpenFGA admin check and writer grant
    // check even on an exact retry while ordinary admission is fenced.
    builder
        .route(
            "/api/organizations/{organization_id}/directory-provisioning",
            get(dispatch).post(dispatch),
        )
        .authenticated()
}

async fn dispatch(
    State(state): State<AppState>,
    Path(org): Path<Uuid>,
    actor: AuthPrincipal,
    request: Request,
) -> Result<Response, StatusCode> {
    let (parts, body) = request.into_parts();
    if parts.uri.query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let bytes = to_bytes(body, 4096)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let operation = if parts.method == Method::GET && bytes.is_empty() {
        Operation::Report
    } else if parts.method == Method::POST
        && parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            == Some("application/json")
    {
        serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?
    } else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let budget_operation = if parts.method == Method::GET {
        BudgetOperation::Read
    } else {
        if let Some(resp) = crate::error::step_up_denial(
            &parts.headers,
            browser_session_proof::step_up::HighBlastRadiusAction::EnterpriseDirectoryMutation,
        ) {
            return Ok(resp);
        }
        BudgetOperation::Write
    };
    let command = DirectoryCommand::new(org, actor.principal, operation, budget_operation);
    let result = state
        .command_service
        .execute_once(command, CommandContext::new())
        .await;
    if let Err(error) = &result {
        if let Some(response) = crate::organization_admission::command_refusal(error) {
            return Ok(response);
        }
    }
    let result = result.map_err(|error| match error {
        CommandError::Validation { .. } => StatusCode::BAD_REQUEST,
        CommandError::Authentication { .. } => StatusCode::FORBIDDEN,
        CommandError::Business { .. } => StatusCode::CONFLICT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    })?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response())
}
