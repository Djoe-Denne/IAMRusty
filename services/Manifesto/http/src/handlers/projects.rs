use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Json,
};
use manifesto_application::{
    ArchiveProjectCommand, CreateProjectCommand, CreateProjectRequest, DeleteProjectCommand,
    GetProjectCommand, GetProjectDetailCommand, ListProjectsCommand, PaginationRequest,
    ProjectDetailResponse, ProjectListResponse, ProjectResponse, PublishProjectCommand,
    ResumeProjectCommand, SuspendProjectCommand, UpdateProjectCommand, UpdateProjectRequest,
};
use rustycog::command::CommandContext;
use rustycog::http::{AppState, AuthPrincipal, AuthUser, OptionalAuthPrincipal, ValidatedJson};
use rustycog::permission::ResourceId;
use serde::Deserialize;
use uuid::Uuid;

use crate::error::{error_mapper, HttpError};

/// Submit one private editor operation with a fresh browser proof.
///
/// # Errors
/// Rejects invalid or oversized JSON, denied access and unavailable custody.
pub async fn private_project_content(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    user: AuthUser,
    actor: AuthPrincipal,
    request: axum::extract::Request,
) -> Result<Json<manifesto_application::MaterialResponse>, HttpError> {
    let invalid = || HttpError::BadRequest {
        message: "Invalid private content request".into(),
    };
    if request.uri().query().is_some()
        || request
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            != Some("application/json")
    {
        return Err(invalid());
    }
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        axum::body::to_bytes(request.into_body(), 8192),
    )
    .await
    .map_err(|_| invalid())?
    .map_err(|_| invalid())?;
    let action = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let command =
        manifesto_application::MaterialCommand::new(project_id.id(), actor.principal, action);
    state
        .command_service
        .execute_once(command, CommandContext::new().with_user_id(user.user_id))
        .await
        .map(Json)
        .map_err(error_mapper)
}

#[derive(Debug, Deserialize, validator::Validate)]
#[serde(deny_unknown_fields)]
pub struct ProjectQueryParams {
    #[validate(length(max = 32))]
    pub owner_type: Option<String>,
    pub owner_id: Option<Uuid>,
    #[validate(length(max = 64))]
    pub status: Option<String>,
    #[validate(length(max = 256))]
    pub search: Option<String>,
    #[validate(length(max = 1024))]
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[test]
fn list_query_decodes_numeric_limits_alongside_owner_and_cursor() {
    let owner = Uuid::new_v4();
    let uri = format!("/api/projects?owner_id={owner}&limit=1&cursor=2")
        .parse()
        .unwrap();
    let Query(params) = Query::<ProjectQueryParams>::try_from_uri(&uri).unwrap();
    assert_eq!(params.owner_id, Some(owner));
    assert_eq!(params.cursor.as_deref(), Some("2"));
    assert_eq!(params.limit, Some(1));
    let bad = "/api/projects?limit=invalid".parse().unwrap();
    assert!(Query::<ProjectQueryParams>::try_from_uri(&bad).is_err());
}

/// Create a new project
/// POST /api/projects
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn create_project(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    auth_user: AuthUser,
    actor: AuthPrincipal,
    ValidatedJson(request): ValidatedJson<CreateProjectRequest>,
) -> Result<(StatusCode, Json<ProjectResponse>), HttpError> {
    if request
        .visibility
        .as_deref()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("public"))
    {
        crate::error::require_step_up(
            &headers,
            browser_session_proof::step_up::HighBlastRadiusAction::MakeProjectPublic,
        )?;
    }
    tracing::info!("Creating project");

    let command = CreateProjectCommand::new(request, actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute_once(command, context)
        .await
        .map_err(error_mapper)?;

    Ok((StatusCode::CREATED, Json(result)))
}

/// Get a project by ID
/// GET /`api/projects/{project_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn get_project(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    auth_user: OptionalAuthPrincipal,
) -> Result<Json<ProjectResponse>, HttpError> {
    tracing::info!("Getting project: {}", project_id);

    let (user_id, context) = super::public_read_identity(&auth_user);
    let command = GetProjectCommand::new(
        project_id.id(),
        user_id.and_then(|_| auth_user.principal.map(|p| p.principal)),
    );

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Get project details (with components and member count)
/// GET /`api/projects/{project_id}/details`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn get_project_detail(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    auth_user: OptionalAuthPrincipal,
) -> Result<Json<ProjectDetailResponse>, HttpError> {
    tracing::info!("Getting project details: {}", project_id);

    let (user_id, context) = super::public_read_identity(&auth_user);
    let command = GetProjectDetailCommand::new(
        project_id.id(),
        user_id.and_then(|_| auth_user.principal.map(|p| p.principal)),
    );

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Update a project
/// PUT /`api/projects/{project_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn update_project(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    headers: axum::http::HeaderMap,
    auth_user: AuthUser,
    actor: AuthPrincipal,
    ValidatedJson(request): ValidatedJson<UpdateProjectRequest>,
) -> Result<Json<ProjectResponse>, HttpError> {
    if request
        .visibility
        .as_deref()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("public"))
    {
        crate::error::require_step_up(
            &headers,
            browser_session_proof::step_up::HighBlastRadiusAction::MakeProjectPublic,
        )?;
    }
    tracing::info!("Updating project: {}", project_id);

    let command = UpdateProjectCommand::new(project_id.id(), request, actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute_once(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Delete a project
/// DELETE /`api/projects/{project_id`}
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn delete_project(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    headers: axum::http::HeaderMap,
    auth_user: AuthUser,
    actor: AuthPrincipal,
) -> Result<StatusCode, HttpError> {
    crate::error::require_step_up(
        &headers,
        browser_session_proof::step_up::HighBlastRadiusAction::DeleteProject,
    )?;
    tracing::info!("Deleting project: {}", project_id);

    let command = DeleteProjectCommand::new(project_id.id(), actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(StatusCode::NO_CONTENT)
}

/// List projects
/// GET /api/projects
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn list_projects(
    State(state): State<AppState>,
    auth_user: OptionalAuthPrincipal,
    Query(params): Query<ProjectQueryParams>,
) -> Result<Json<ProjectListResponse>, HttpError> {
    validator::Validate::validate(&params).map_err(|_| HttpError::Validation {
        message: "Invalid project query".into(),
    })?;
    tracing::info!("Listing projects");

    let (user_id, context) = super::public_read_identity(&auth_user);
    let command = ListProjectsCommand::new(
        params.owner_type,
        params.owner_id,
        params.status,
        params.search,
        user_id.and_then(|_| auth_user.principal.map(|p| p.principal)),
        PaginationRequest {
            cursor: params.cursor,
            limit: params.limit,
        },
    );

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Publish a project (transition from draft to active)
/// POST /`api/projects/{project_id}/publish`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn publish_project(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    headers: axum::http::HeaderMap,
    auth_user: AuthUser,
    actor: AuthPrincipal,
) -> Result<Json<ProjectResponse>, HttpError> {
    crate::error::require_step_up(
        &headers,
        browser_session_proof::step_up::HighBlastRadiusAction::MakeProjectPublic,
    )?;
    tracing::info!("Publishing project: {}", project_id);

    let command = PublishProjectCommand::new(project_id.id(), actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Archive a project
/// POST /`api/projects/{project_id}/archive`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails (authorization, validation, or persistence).
pub async fn archive_project(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    auth_user: AuthUser,
    actor: AuthPrincipal,
) -> Result<Json<ProjectResponse>, HttpError> {
    tracing::info!("Archiving project: {}", project_id);

    let command = ArchiveProjectCommand::new(project_id.id(), actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok(Json(result))
}

/// Suspend a project
/// POST /`api/projects/{project_id}/suspend`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails.
pub async fn suspend_project(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    auth_user: AuthUser,
    actor: AuthPrincipal,
) -> Result<Json<ProjectResponse>, HttpError> {
    tracing::info!("Suspending project: {}", project_id);
    let command = SuspendProjectCommand::new(project_id.id(), actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);
    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;
    Ok(Json(result))
}

/// Resume a suspended project
/// POST /`api/projects/{project_id}/resume`
///
/// # Errors
///
/// Returns [`HttpError`] if the command fails.
pub async fn resume_project(
    State(state): State<AppState>,
    Path(project_id): Path<ResourceId>,
    headers: axum::http::HeaderMap,
    auth_user: AuthUser,
    actor: AuthPrincipal,
) -> Result<Json<ProjectResponse>, HttpError> {
    crate::error::require_step_up(
        &headers,
        browser_session_proof::step_up::HighBlastRadiusAction::MakeProjectPublic,
    )?;
    tracing::info!("Resuming project: {}", project_id);
    let command = ResumeProjectCommand::new(project_id.id(), actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);
    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;
    Ok(Json(result))
}

#[cfg(test)]
mod step_up_tests {
    use super::*;
    use axum::extract::FromRequestParts;
    use axum::http::{HeaderMap, Request};
    use rustycog::command::{CommandRegistry, GenericCommandService};
    use rustycog::http::{JwtPrincipal, UserIdExtractor};
    use rustycog::permission::{InMemoryPermissionChecker, PrincipalPolicy};
    use std::sync::Arc;

    fn test_state() -> State<AppState> {
        State(AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            UserIdExtractor::from_resolved_secret("manifesto-step-up-test").unwrap(),
            Arc::new(InMemoryPermissionChecker::new()),
        ))
    }

    async fn test_actor(user_id: Uuid) -> AuthPrincipal {
        let (mut parts, ()) = Request::new(()).into_parts();
        parts.extensions.insert(JwtPrincipal {
            iss: "https://iam.example".into(),
            sub: user_id,
            org: None,
        });
        parts.extensions.insert(Arc::new(
            PrincipalPolicy::new("https://iam.example", false).unwrap(),
        ));
        AuthPrincipal::from_request_parts(&mut parts, &())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn public_create_delete_and_resume_require_fresh_step_up() {
        let user_id = Uuid::new_v4();
        let auth_user = AuthUser { user_id };
        let actor = test_actor(user_id).await;
        let state = test_state();
        let project_id = ResourceId::new(Uuid::new_v4());

        let mut base = HeaderMap::new();
        base.insert("x-principal-iss", "https://iam.example".parse().unwrap());
        let mut fresh = base.clone();
        fresh.insert(
            browser_session_proof::step_up::STEP_UP_VERIFIED_AT_HEADER,
            chrono::Utc::now().timestamp().to_string().parse().unwrap(),
        );

        let public_req = CreateProjectRequest {
            name: "Public".into(),
            description: None,
            owner_type: "personal".into(),
            owner_id: None,
            visibility: Some("public".into()),
        };
        assert!(matches!(
            create_project(
                state.clone(),
                base.clone(),
                auth_user.clone(),
                actor.clone(),
                ValidatedJson(public_req.clone()),
            )
            .await,
            Err(HttpError::StepUpRequired(_))
        ));
        assert!(matches!(
            create_project(
                state.clone(),
                fresh.clone(),
                auth_user.clone(),
                actor.clone(),
                ValidatedJson(public_req),
            )
            .await,
            Err(HttpError::Internal { .. })
        ));

        assert!(matches!(
            delete_project(
                state.clone(),
                Path(project_id),
                base.clone(),
                auth_user.clone(),
                actor.clone(),
            )
            .await,
            Err(HttpError::StepUpRequired(_))
        ));
        assert!(matches!(
            delete_project(
                state.clone(),
                Path(project_id),
                fresh.clone(),
                auth_user.clone(),
                actor.clone(),
            )
            .await,
            Err(HttpError::Internal { .. })
        ));

        assert!(matches!(
            resume_project(
                state.clone(),
                Path(project_id),
                base,
                auth_user.clone(),
                actor.clone(),
            )
            .await,
            Err(HttpError::StepUpRequired(_))
        ));
        assert!(matches!(
            resume_project(state, Path(project_id), fresh, auth_user, actor).await,
            Err(HttpError::Internal { .. })
        ));
    }
}
