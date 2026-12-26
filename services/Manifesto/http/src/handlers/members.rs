use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Json,
};
use manifesto_application::{
    AddMemberCommand, AddMemberRequest, GetMemberCommand, GrantPermissionCommand,
    GrantPermissionRequest, JoinProjectCommand, ListMembersCommand, MemberListResponse,
    MemberResponse, PaginationRequest, RemoveMemberCommand, RevokePermissionCommand,
    TransferOwnershipCommand, TransferOwnershipRequest, UpdateMemberCommand,
    UpdateMemberPermissionsRequest,
};
use rustycog::command::CommandContext;
use rustycog::http::{AppState, AuthUser, ValidatedJson};
use rustycog::permission::ResourceId;
use uuid::Uuid;

use crate::error::{error_mapper, HttpError};

fn specific_resource_name(resource: &str, resource_id: Uuid) -> String {
    if resource.eq_ignore_ascii_case("component") {
        resource_id.to_string()
    } else {
        format!("{resource}:{resource_id}")
    }
}

/// Add a member to a project
/// POST /`api/projects/{project_id}/members`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn add_member(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    auth_user: AuthUser,
    ValidatedJson(request): ValidatedJson<AddMemberRequest>,
) -> Result<(StatusCode, Json<MemberResponse>), HttpError> {
    tracing::info!(
        "Adding member {} to project {}",
        request.user_id,
        project_id
    );

    let command = AddMemberCommand::new(project_id.id(), request, auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok((StatusCode::CREATED, Json(result)))
}

/// Join a public live project as the authenticated caller.
/// POST /`api/projects/{project_id}/join`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn join_project(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    auth_user: AuthUser,
    actor: rustycog::http::AuthPrincipal,
) -> Result<(StatusCode, Json<MemberResponse>), HttpError> {
    tracing::info!("User {} joining project {}", auth_user.user_id, project_id);

    let command = JoinProjectCommand::new(project_id.id(), actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute_once(command, context)
        .await
        .map_err(error_mapper)?;

    Ok((StatusCode::CREATED, Json(result)))
}
/// GET /`api/projects/{project_id}/members/{user_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn get_member(
    State(state): State<AppState>,
    Path((project_id, user_id)): Path<(ResourceId, Uuid)>,
    auth_user: AuthUser,
) -> Result<Json<MemberResponse>, HttpError> {
    tracing::info!("Getting member {} for project {}", user_id, project_id);

    let command = GetMemberCommand::new(project_id.id(), user_id, auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// List members for a project
/// GET /`api/projects/{project_id}/members`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn list_members(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    auth_user: AuthUser,
    Query(pagination): Query<PaginationRequest>,
) -> Result<Json<MemberListResponse>, HttpError> {
    pagination.validate().map_err(|_| HttpError::Validation {
        message: "Invalid pagination".into(),
    })?;
    tracing::info!("Listing members for project {}", project_id);

    let command = ListMembersCommand::new(project_id.id(), pagination, auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Update a member's permissions
/// PUT /`api/projects/{project_id}/members/{user_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn update_member(
    State(state): State<AppState>,
    Path((project_id, user_id)): Path<(ResourceId, Uuid)>,
    auth_user: AuthUser,
    ValidatedJson(request): ValidatedJson<UpdateMemberPermissionsRequest>,
) -> Result<Json<MemberResponse>, HttpError> {
    tracing::info!(
        "Updating permissions for member {} in project {}",
        user_id,
        project_id
    );

    let command = UpdateMemberCommand::new(project_id.id(), user_id, request, auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Remove a member from a project
/// DELETE /`api/projects/{project_id}/members/{user_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn remove_member(
    State(state): State<AppState>,
    Path((project_id, user_id)): Path<(ResourceId, Uuid)>,
    auth_user: AuthUser,
) -> Result<StatusCode, HttpError> {
    tracing::info!("Removing member {} from project {}", user_id, project_id);

    let command = RemoveMemberCommand::new(project_id.id(), user_id, auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(StatusCode::NO_CONTENT)
}

use validator::Validate;

/// Request body for granting permission (permission only, resource comes from path)
#[derive(Debug, serde::Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct GrantPermissionPathRequest {
    #[validate(length(min = 1, max = 32))]
    pub permission: String,
}

/// Grant a permission to a member on a generic resource
/// POST /`api/projects/{project_id}/members/{user_id}/permissions/{resource`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn grant_permission(
    State(state): State<AppState>,
    Path((project_id, user_id, resource)): Path<(ResourceId, Uuid, String)>,
    auth_user: AuthUser,
    ValidatedJson(request): ValidatedJson<GrantPermissionPathRequest>,
) -> Result<Json<MemberResponse>, HttpError> {
    dispatch_grant(state, project_id, user_id, auth_user, resource, request).await
}

/// Grant a permission to a member on a specific resource (e.g., a specific component)
/// POST /`api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn grant_permission_specific(
    State(state): State<AppState>,
    Path((project_id, user_id, resource, resource_id)): Path<(ResourceId, Uuid, String, Uuid)>,
    auth_user: AuthUser,
    ValidatedJson(request): ValidatedJson<GrantPermissionPathRequest>,
) -> Result<Json<MemberResponse>, HttpError> {
    let specific_resource = specific_resource_name(&resource, resource_id);
    dispatch_grant(
        state,
        project_id,
        user_id,
        auth_user,
        specific_resource,
        request,
    )
    .await
}

async fn dispatch_grant(
    state: AppState,
    project_id: ResourceId,
    user_id: Uuid,
    auth_user: AuthUser,
    resource: String,
    request: GrantPermissionPathRequest,
) -> Result<Json<MemberResponse>, HttpError> {
    let full_request = GrantPermissionRequest {
        resource,
        permission: request.permission,
    };
    full_request.validate().map_err(|_| HttpError::Validation {
        message: "Invalid permission grant".to_owned(),
    })?;
    tracing::info!(%user_id, %project_id, "Granting a member permission");

    let command =
        GrantPermissionCommand::new(project_id.id(), user_id, full_request, auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Revoke a permission from a member on a generic resource
/// DELETE /`api/projects/{project_id}/members/{user_id}/permissions/{resource`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn revoke_permission(
    State(state): State<AppState>,
    Path((project_id, user_id, resource)): Path<(ResourceId, Uuid, String)>,
    auth_user: AuthUser,
) -> Result<StatusCode, HttpError> {
    tracing::info!(
        "Revoking permission on resource {} from member {} in project {}",
        resource,
        user_id,
        project_id
    );

    let command =
        RevokePermissionCommand::new(project_id.id(), user_id, resource, auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(StatusCode::NO_CONTENT)
}

/// Revoke a permission from a member on a specific resource (e.g., a specific component)
/// DELETE /`api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn revoke_permission_specific(
    State(state): State<AppState>,
    Path((project_id, user_id, resource, resource_id)): Path<(ResourceId, Uuid, String, Uuid)>,
    auth_user: AuthUser,
) -> Result<StatusCode, HttpError> {
    let specific_resource = specific_resource_name(&resource, resource_id);

    tracing::info!(
        "Revoking permission on specific resource {} ({}) from member {} in project {}",
        resource,
        specific_resource,
        user_id,
        project_id
    );

    let command = RevokePermissionCommand::new(
        project_id.id(),
        user_id,
        specific_resource,
        auth_user.user_id,
    );
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(StatusCode::NO_CONTENT)
}

/// Transfer project ownership to another active member.
/// POST /`api/projects/{project_id}/transfer-ownership`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails.
pub async fn transfer_ownership(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    headers: axum::http::HeaderMap,
    auth_user: AuthUser,
    ValidatedJson(request): ValidatedJson<TransferOwnershipRequest>,
) -> Result<Json<MemberResponse>, HttpError> {
    crate::error::require_step_up(
        &headers,
        browser_session_proof::step_up::HighBlastRadiusAction::TransferProjectOwnership,
    )?;
    tracing::info!(
        "Transferring ownership of project {} to {}",
        project_id,
        request.user_id
    );
    let command = TransferOwnershipCommand::new(project_id.id(), request, auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);
    let result = state
        .command_service
        .execute_once(command, context)
        .await
        .map_err(error_mapper)?;
    Ok(Json(result))
}

#[cfg(test)]
mod request_bounds {
    use super::*;
    use rustycog::command::{CommandRegistry, GenericCommandService};
    use rustycog::http::UserIdExtractor;
    use rustycog::permission::InMemoryPermissionChecker;
    use std::sync::Arc;

    async fn dispatch(resource: String, specific: bool) -> HttpError {
        // An empty registry makes dispatch observable without running a grant.
        let state = State(AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            UserIdExtractor::from_resolved_secret("test-grant-boundary").unwrap(),
            Arc::new(InMemoryPermissionChecker::new()),
        ));
        let actor = AuthUser {
            user_id: Uuid::new_v4(),
        };
        let project = ResourceId::new(Uuid::new_v4());
        let member = Uuid::new_v4();
        let body = ValidatedJson(GrantPermissionPathRequest {
            permission: "write".to_owned(),
        });
        if specific {
            let path = Path((project, member, resource, Uuid::new_v4()));
            grant_permission_specific(state, path, actor, body)
                .await
                .unwrap_err()
        } else {
            grant_permission(state, Path((project, member, resource)), actor, body)
                .await
                .unwrap_err()
        }
    }

    async fn check_boundary(prefix_len: usize, specific: bool) {
        assert!(matches!(
            dispatch("é".repeat(prefix_len), specific).await,
            HttpError::Internal { message } if message.contains("No handler registered")
        ));
        assert!(matches!(
            dispatch("é".repeat(prefix_len + 1), specific).await,
            HttpError::Validation { message } if message == "Invalid permission grant"
        ));
    }

    #[tokio::test]
    async fn generic_grant_limits_the_resource_before_dispatch() {
        check_boundary(256, false).await;
    }

    #[tokio::test]
    async fn specific_grant_counts_the_separator_and_uuid_before_dispatch() {
        check_boundary(256 - 1 - 36, true).await;
    }

    #[tokio::test]
    async fn transfer_ownership_requires_fresh_step_up() {
        let state = State(AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            UserIdExtractor::from_resolved_secret("transfer-step-up").unwrap(),
            Arc::new(InMemoryPermissionChecker::new()),
        ));
        let actor = AuthUser {
            user_id: Uuid::new_v4(),
        };
        let project_id = ResourceId::new(Uuid::new_v4());
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-principal-iss", "https://iam.example".parse().unwrap());
        let body = ValidatedJson(TransferOwnershipRequest {
            user_id: Uuid::new_v4(),
        });

        assert!(matches!(
            transfer_ownership(
                state.clone(),
                Path(project_id),
                headers.clone(),
                actor.clone(),
                body,
            )
            .await,
            Err(HttpError::StepUpRequired(_))
        ));

        headers.insert(
            browser_session_proof::step_up::STEP_UP_VERIFIED_AT_HEADER,
            chrono::Utc::now().timestamp().to_string().parse().unwrap(),
        );
        let body2 = ValidatedJson(TransferOwnershipRequest {
            user_id: Uuid::new_v4(),
        });
        assert!(matches!(
            transfer_ownership(state, Path(project_id), headers, actor, body2).await,
            Err(HttpError::Internal { .. })
        ));
    }
}
