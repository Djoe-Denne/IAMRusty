use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Json,
};
use browser_session_proof::step_up::HighBlastRadiusAction;
use hive_application::{
    CreateExternalLinkCommand, CreateExternalLinkRequest, ExternalLinkResponse,
};
use rustycog::command::CommandContext;
use rustycog::http::{AppState, AuthPrincipal, ValidatedJson};
use rustycog::permission::ResourceId;

use crate::error::{require_step_up, HttpError};

/// Create an external link
/// POST /api/organizations/{organization_id}/external-links
///
/// # Errors
///
/// Returns [`HttpError`] if step-up freshness fails or command execution fails.
pub async fn create_external_link(
    State(state): State<AppState>,
    Path(organization_id): Path<ResourceId>,
    auth_user: AuthPrincipal,
    headers: HeaderMap,
    ValidatedJson(request): ValidatedJson<CreateExternalLinkRequest>,
) -> Result<Json<ExternalLinkResponse>, HttpError> {
    require_step_up(&headers, HighBlastRadiusAction::EnterpriseDirectoryMutation)?;
    tracing::info!(
        "Creating external link for organization: {}",
        organization_id
    );

    let command =
        CreateExternalLinkCommand::new(organization_id.id(), &request, auth_user.principal.subject);
    let context = CommandContext::new()
        .with_user_id(auth_user.principal.subject)
        .with_metadata("principal_issuer".into(), auth_user.principal.issuer);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| HttpError::Internal {
            message: format!("Command execution failed: {e}"),
        })?;

    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::create_external_link;
    use axum::{
        extract::{Path, State},
        http::{HeaderMap, StatusCode},
        response::IntoResponse as _,
    };
    use hive_application::CreateExternalLinkRequest;
    use rustycog::{
        command::{CommandRegistry, GenericCommandService},
        http::{AppState, UserIdExtractor, ValidatedJson},
        permission::{InMemoryPermissionChecker, ResourceId},
    };
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn create_external_link_rejects_missing_and_stale_step_up() {
        let state = State(AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            UserIdExtractor::from_resolved_secret("hive-ext-link-stepup-test").unwrap(),
            Arc::new(InMemoryPermissionChecker::new()),
        ));
        let principal = crate::error::test_actor().await;
        let req: CreateExternalLinkRequest = serde_json::from_value(serde_json::json!({
            "provider_id": Uuid::new_v4(),
            "provider_config": {"org": "example"},
            "sync_enabled": false,
            "sync_settings": {}
        }))
        .unwrap();

        let mut missing_headers = HeaderMap::new();
        missing_headers.insert("x-principal-iss", "https://iam.example".parse().unwrap());
        let err = create_external_link(
            state.clone(),
            Path(ResourceId::new(Uuid::new_v4())),
            principal.clone(),
            missing_headers,
            ValidatedJson(req.clone()),
        )
        .await
        .unwrap_err();
        assert_eq!(err.into_response().status(), StatusCode::FORBIDDEN);

        let mut stale_headers = HeaderMap::new();
        stale_headers.insert("x-principal-iss", "https://iam.example".parse().unwrap());
        stale_headers.insert("x-principal-step-up-verified-at", "1".parse().unwrap());
        let stale_err = create_external_link(
            state,
            Path(ResourceId::new(Uuid::new_v4())),
            principal,
            stale_headers,
            ValidatedJson(req),
        )
        .await
        .unwrap_err();
        assert_eq!(stale_err.into_response().status(), StatusCode::FORBIDDEN);
    }
}
