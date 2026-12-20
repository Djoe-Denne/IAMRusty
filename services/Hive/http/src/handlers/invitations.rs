use axum::{
    extract::{Path, Query, State},
    response::Json,
};
use hive_application::{
    AcceptInvitationCommand, CancelInvitationCommand, CreateInvitationCommand,
    CreateInvitationRequest, GetInvitationByTokenCommand, InvitationDetailsResponse,
    InvitationListResponse, InvitationResponse, ListInvitationsCommand, PaginationRequest,
};
use rustycog::command::CommandContext;
use rustycog::http::{AppState, AuthPrincipal, OptionalAuthPrincipal, ValidatedJson};
use rustycog::permission::ResourceId;

use crate::error::HttpError;

fn invitation_context(actor: &AuthPrincipal, operation: &str) -> CommandContext {
    CommandContext::new()
        .with_user_id(actor.principal.subject)
        .with_metadata("principal_issuer".into(), actor.principal.issuer.clone())
        .with_metadata("operation".into(), operation.into())
}

fn invitation_command_error(error: &rustycog::command::CommandError) -> HttpError {
    if let rustycog::command::CommandError::Business { code, .. } = error {
        if code == "invitation_not_found" {
            return HttpError::NotFound;
        }
        if matches!(
            code.as_str(),
            "PERMISSION_DENIED" | "PRINCIPAL_INVALID" | "PRINCIPAL_INCOMPATIBLE"
        ) {
            return HttpError::Forbidden;
        }
    }
    tracing::error!(error = %error, "Invitation command failed");
    HttpError::Internal {
        message: "Internal server error".to_string(),
    }
}

/// Create an invitation
/// POST /`api/organizations/{organization_id}/invitations`
///
/// # Errors
///
/// Returns [`HttpError`] if command execution fails.
pub async fn create_invitation(
    State(state): State<AppState>,
    Path(organization_id): Path<ResourceId>,
    actor: AuthPrincipal,
    ValidatedJson(request): ValidatedJson<CreateInvitationRequest>,
) -> Result<Json<InvitationResponse>, HttpError> {
    tracing::info!("Creating invitation for organization: {}", organization_id);

    let context = invitation_context(&actor, "create_invitation");
    let command =
        CreateInvitationCommand::new(organization_id.id(), request, actor.principal.subject)
            .with_issuer(actor.principal.issuer);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| invitation_command_error(&e))?;

    Ok(Json(result))
}

/// Cancel an invitation
/// DELETE /`api/organizations/{organization_id}/invitations/{invitation_id}`
///
/// # Errors
///
/// Returns [`HttpError`] if command execution fails.
pub async fn cancel_invitation(
    State(state): State<AppState>,
    Path((organization_id, invitation_id)): Path<(ResourceId, ResourceId)>,
    actor: AuthPrincipal,
) -> Result<Json<()>, HttpError> {
    tracing::info!(
        "Canceling invitation {} for organization: {}",
        invitation_id,
        organization_id
    );

    let context = invitation_context(&actor, "cancel_invitation");
    let command = CancelInvitationCommand::new(
        organization_id.id(),
        invitation_id.id(),
        Some(actor.principal.subject),
    )
    .with_issuer(actor.principal.issuer);

    state
        .command_service
        .execute(command, context)
        .await
        .map_err(|error| invitation_command_error(&error))?;

    Ok(Json(()))
}

/// List organization invitations
/// GET /`organizations/{organization_id}/invitations`
///
/// # Errors
///
/// Returns [`HttpError`] if command execution fails.
pub async fn list_invitations(
    State(state): State<AppState>,
    Path(organization_id): Path<ResourceId>,
    actor: OptionalAuthPrincipal,
    Query(pagination): Query<PaginationRequest>,
) -> Result<Json<InvitationListResponse>, HttpError> {
    tracing::info!("Listing invitations for organization: {}", organization_id);

    let command = ListInvitationsCommand::new(
        organization_id.id(),
        pagination,
        actor.principal.as_ref().map(|auth| auth.principal.subject),
    );
    let context = actor.principal.as_ref().map_or_else(
        || CommandContext::new().with_metadata("operation".into(), "list_invitations".into()),
        |auth| invitation_context(auth, "list_invitations"),
    );

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| invitation_command_error(&e))?;

    Ok(Json(result))
}

/// Get a specific invitation
/// GET /`organizations/{organization_id}/invitations/{invitation_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if command execution fails.
pub async fn get_invitation(
    State(state): State<AppState>,
    Path((organization_id, invitation_id)): Path<(ResourceId, String)>,
    actor: AuthPrincipal,
) -> Result<Json<InvitationDetailsResponse>, HttpError> {
    tracing::info!(
        "Getting invitation {} from organization: {}",
        invitation_id,
        organization_id
    );

    let command = GetInvitationByTokenCommand::new(invitation_id);
    let context = invitation_context(&actor, "get_invitation");

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| invitation_command_error(&e))?;

    Ok(Json(result))
}

/// Accept an invitation (public endpoint using token)
/// POST /invitations/{token}/accept
///
/// # Errors
///
/// Returns [`HttpError`] if command execution fails.
pub async fn accept_invitation(
    State(state): State<AppState>,
    Path(token): Path<String>,
    actor: AuthPrincipal,
) -> Result<Json<()>, HttpError> {
    tracing::info!("Accepting invitation");

    let context = invitation_context(&actor, "accept_invitation");
    let command =
        AcceptInvitationCommand::new(token, actor.principal.subject, actor.principal.issuer);

    state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| invitation_command_error(&e))?;

    Ok(Json(()))
}

/// Get invitation details by token (public endpoint)
/// GET /invitations/{token}
///
/// # Errors
///
/// Returns [`HttpError`] if command execution fails.
pub async fn get_invitation_by_token(
    State(state): State<AppState>,
    Path(token): Path<String>,
    actor: AuthPrincipal,
) -> Result<Json<InvitationDetailsResponse>, HttpError> {
    tracing::info!("Getting invitation details by token");

    let command = GetInvitationByTokenCommand::new(token);
    let context = invitation_context(&actor, "get_invitation_by_token");

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| invitation_command_error(&e))?;

    Ok(Json(result))
}
