use axum::{
    extract::{Path, Query, State},
    response::Json,
};
use hive_application::{
    GetRoleCommand, ListRolesCommand, MemberRole, MemberRoleListResponse, PaginationRequest,
};
use rustycog::command::CommandContext;
use rustycog::http::{AppState, AuthPrincipal};
use rustycog::permission::ResourceId;

use crate::error::HttpError;

/// List roles for an organization
/// GET /`api/organizations/{organization_id}/roles`
///
/// # Errors
///
/// Returns [`HttpError`] if command execution fails.
pub async fn list_roles(
    State(state): State<AppState>,
    Path(organization_id): Path<ResourceId>,
    auth_user: AuthPrincipal,
    Query(pagination): Query<PaginationRequest>,
) -> Result<Json<MemberRoleListResponse>, HttpError> {
    crate::validate_query_params(&pagination)?;
    tracing::info!("Listing roles for organization: {}", organization_id);

    let command = ListRolesCommand::new(organization_id.id(), pagination);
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

    Ok(Json(MemberRoleListResponse { roles: result }))
}

/// Get a specific role
/// GET /`api/organizations/{organization_id}/roles/{role_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if command execution fails.
pub async fn get_role(
    State(state): State<AppState>,
    Path((organization_id, role_id)): Path<(ResourceId, ResourceId)>,
    auth_user: AuthPrincipal,
) -> Result<Json<MemberRole>, HttpError> {
    tracing::info!(
        "Getting role {} from organization: {}",
        role_id,
        organization_id
    );

    let command = GetRoleCommand::new(organization_id.id(), role_id.id());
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
