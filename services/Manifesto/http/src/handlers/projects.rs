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

#[derive(Debug, Deserialize)]
pub struct ProjectQueryParams {
    pub owner_type: Option<String>,
    pub owner_id: Option<Uuid>,
    pub status: Option<String>,
    pub search: Option<String>,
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
    auth_user: AuthUser,
    actor: AuthPrincipal,
    ValidatedJson(request): ValidatedJson<CreateProjectRequest>,
) -> Result<(StatusCode, Json<ProjectResponse>), HttpError> {
    tracing::info!("Creating project: {}", request.name);

    let command = CreateProjectCommand::new(request, actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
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
    auth_user: AuthUser,
    actor: AuthPrincipal,
    ValidatedJson(request): ValidatedJson<UpdateProjectRequest>,
) -> Result<Json<ProjectResponse>, HttpError> {
    tracing::info!("Updating project: {}", project_id);

    let command = UpdateProjectCommand::new(project_id.id(), request, actor.principal);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    let result = state
        .command_service
        .execute(command, context)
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
    auth_user: AuthUser,
) -> Result<(StatusCode, Json<()>), HttpError> {
    tracing::info!("Deleting project: {}", project_id);

    let command = DeleteProjectCommand::new(project_id.id(), auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);

    state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;

    Ok((StatusCode::NO_CONTENT, Json(())))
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
    tracing::info!(
        "Listing projects - owner_type: {:?}, owner_id: {:?}, status: {:?}, search: {:?}",
        params.owner_type,
        params.owner_id,
        params.status,
        params.search
    );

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
    auth_user: AuthUser,
) -> Result<Json<ProjectResponse>, HttpError> {
    tracing::info!("Publishing project: {}", project_id);

    let command = PublishProjectCommand::new(project_id.id(), auth_user.user_id);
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
) -> Result<Json<ProjectResponse>, HttpError> {
    tracing::info!("Archiving project: {}", project_id);

    let command = ArchiveProjectCommand::new(project_id.id(), auth_user.user_id);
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
) -> Result<Json<ProjectResponse>, HttpError> {
    tracing::info!("Suspending project: {}", project_id);
    let command = SuspendProjectCommand::new(project_id.id(), auth_user.user_id);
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
    auth_user: AuthUser,
) -> Result<Json<ProjectResponse>, HttpError> {
    tracing::info!("Resuming project: {}", project_id);
    let command = ResumeProjectCommand::new(project_id.id(), auth_user.user_id);
    let context = CommandContext::new().with_user_id(auth_user.user_id);
    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(error_mapper)?;
    Ok(Json(result))
}
