//! HTTP handlers for Manifesto project responsibilities, succession transfers, unarchival, and STORY-016 contributions (ADR 0425).

use axum::{
    extract::{Path, Request, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use browser_session_proof::step_up::HighBlastRadiusAction;
use manifesto_application::command::account_lifecycle::{
    decode_attachment_payloads, AcceptProjectSuccessionTransferCommand,
    AssessProjectResponsibilitiesCommand, BulkProjectSuccessionTransferCommand,
    BulkUnarchiveOrgProjectsCommand, CancelProjectSuccessionTransferCommand,
    CreateAttachmentPayload, CreateProjectContributionCommand,
    CreateProjectSuccessionTransferCommand, DeclineProjectSuccessionTransferCommand,
    IncorporateProjectContributionCommand, ListArchivedOrgProjectsCommand,
    ListIncomingProjectTransfersCommand, ListProjectContributionsCommand, UnarchiveProjectCommand,
};
use manifesto_application::usecase::account_lifecycle::ProjectLifecycleUseCase;
use manifesto_domain::port::repository::account_lifecycle::{
    BulkUnarchiveMode, ContributionKind, CreateContributionInput,
    CreateProjectSuccessionTransferInput, ProjectLifecycleError,
};
use rustycog::command::{CommandContext, CommandError};
use rustycog::http::{AppState, AuthPrincipal, PeerSanGuard};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use crate::error::{error_mapper, require_step_up, HttpError};

fn principal_context(actor: &AuthPrincipal) -> CommandContext {
    CommandContext::new()
        .with_user_id(actor.principal.subject)
        .with_metadata("principal_issuer".into(), actor.principal.issuer.clone())
}

fn has_fresh_public_step_up(headers: &HeaderMap) -> bool {
    require_step_up(headers, HighBlastRadiusAction::MakeProjectPublic).is_ok()
}

fn map_lifecycle_cmd_error(err: CommandError, headers: &HeaderMap) -> HttpError {
    if matches!(&err, CommandError::Business { code, .. } if code == "public_step_up_required") {
        if let Err(step_up) = require_step_up(headers, HighBlastRadiusAction::MakeProjectPublic) {
            return step_up;
        }
        return HttpError::Forbidden {
            message: "Step-up verification required for reopening public project".into(),
        };
    }
    error_mapper(err)
}

const fn map_domain_status(err: &ProjectLifecycleError) -> StatusCode {
    match err {
        ProjectLifecycleError::NotFound => StatusCode::NOT_FOUND,
        ProjectLifecycleError::PermissionDenied
        | ProjectLifecycleError::PublicReopenRequiresStepUp => StatusCode::FORBIDDEN,
        ProjectLifecycleError::InvalidInput(_) => StatusCode::BAD_REQUEST,
        ProjectLifecycleError::ParentOrganizationArchived
        | ProjectLifecycleError::TransferAlreadyEffective
        | ProjectLifecycleError::Conflict(_) => StatusCode::CONFLICT,
        ProjectLifecycleError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    }
}

fn no_store_json<T: Serialize>(status: StatusCode, payload: &T) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(payload)).into_response()
}

/// `GET /manifesto/api/me/responsibilities`
///
/// # Errors
/// Returns [`HttpError`] if Manifesto storage or policy verification fails.
pub async fn get_my_project_responsibilities(
    State(state): State<AppState>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let items = state
        .command_service
        .execute_once(
            AssessProjectResponsibilitiesCommand::new(
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    let blocking_count = items.iter().filter(|item| item.blocking).count();
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({
            "service": "manifesto",
            "status": "ready",
            "blocking_count": blocking_count,
            "projects": items,
        }),
    ))
}

/// `GET /manifesto/api/me/succession-transfers`
///
/// # Errors
/// Returns [`HttpError`] if storage is unavailable.
pub async fn list_my_incoming_project_transfers(
    State(state): State<AppState>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let transfers = state
        .command_service
        .execute_once(
            ListIncomingProjectTransfersCommand::new(
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "transfers": transfers }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateProjectTransferBody {
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    #[serde(default)]
    pub nominee_email: Option<String>,
}

/// `POST /manifesto/api/projects/{project_id}/succession-transfers`
///
/// # Errors
/// Returns [`HttpError`] on missing step-up, permission denial, conflict, or invalid nominee.
pub async fn create_project_succession_transfer(
    State(state): State<AppState>,
    Path(project_id): Path<Uuid>,
    headers: HeaderMap,
    actor: AuthPrincipal,
    Json(body): Json<CreateProjectTransferBody>,
) -> Result<Response, HttpError> {
    require_step_up(&headers, HighBlastRadiusAction::TransferProjectOwnership)?;
    let created = state
        .command_service
        .execute_once(
            CreateProjectSuccessionTransferCommand::new(CreateProjectSuccessionTransferInput {
                project_id,
                initiator_user_id: actor.principal.subject,
                initiator_issuer: actor.principal.issuer.clone(),
                nominee_user_id: body.nominee_user_id,
                nominee_issuer: body.nominee_issuer,
                nominee_email: body.nominee_email,
            }),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(StatusCode::CREATED, &created))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BulkProjectTransferBody {
    pub project_ids: Vec<Uuid>,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    #[serde(default)]
    pub nominee_email: Option<String>,
}

/// `POST /manifesto/api/projects/succession-transfers/bulk` (`STORY-017 E4`)
///
/// # Errors
/// Returns [`HttpError`] on missing step-up, permission denial, or validation failure.
pub async fn bulk_project_succession_transfers(
    State(state): State<AppState>,
    headers: HeaderMap,
    actor: AuthPrincipal,
    Json(body): Json<BulkProjectTransferBody>,
) -> Result<Response, HttpError> {
    require_step_up(&headers, HighBlastRadiusAction::TransferProjectOwnership)?;
    if body.project_ids.is_empty() || body.project_ids.len() > 100 {
        return Err(HttpError::BadRequest {
            message: "Provide between 1 and 100 project IDs".into(),
        });
    }
    let subject = actor.subject().map_err(|_| HttpError::Forbidden {
        message: "Forbidden".into(),
    })?;
    let mut unique_ids = std::collections::BTreeSet::new();
    for pid in &body.project_ids {
        if pid.is_nil() {
            return Err(HttpError::Forbidden {
                message: "Forbidden".into(),
            });
        }
        unique_ids.insert(*pid);
    }
    for pid in &unique_ids {
        let allowed = state
            .permission_checker
            .check(
                subject.clone(),
                rustycog::permission::Permission::Owner,
                rustycog::permission::ResourceRef::new("project", *pid),
            )
            .await
            .map_err(|_| HttpError::Internal {
                message: "Permission check unavailable".into(),
            })?;
        if !allowed {
            return Err(HttpError::Forbidden {
                message: "Forbidden".into(),
            });
        }
    }
    let ordered_ids: Vec<Uuid> = unique_ids.into_iter().collect();
    let outcome = state
        .command_service
        .execute_once(
            BulkProjectSuccessionTransferCommand::new(
                ordered_ids,
                actor.principal.subject,
                actor.principal.issuer.clone(),
                body.nominee_user_id,
                body.nominee_issuer,
                body.nominee_email,
            ),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(StatusCode::OK, &outcome))
}

/// `POST /manifesto/api/projects/{project_id}/succession-transfers/{transfer_id}/cancel`
///
/// # Errors
/// Returns [`HttpError::Conflict`] if already accepted, or [`HttpError::NotFound`].
pub async fn cancel_project_succession_transfer(
    State(state): State<AppState>,
    Path((project_id, transfer_id)): Path<(Uuid, Uuid)>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    state
        .command_service
        .execute_once(
            CancelProjectSuccessionTransferCommand::new(
                project_id,
                transfer_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "transfer_id": transfer_id, "status": "cancelled" }),
    ))
}

/// `POST /manifesto/api/succession-transfers/{transfer_id}/accept`
///
/// # Errors
/// Returns [`HttpError`] if missing, expired, foreign issuer, or no longer pending.
pub async fn accept_project_succession_transfer(
    State(state): State<AppState>,
    Path(transfer_id): Path<Uuid>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let accepted = state
        .command_service
        .execute_once(
            AcceptProjectSuccessionTransferCommand::new(
                transfer_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(StatusCode::OK, &accepted))
}

/// `POST /manifesto/api/succession-transfers/{transfer_id}/decline`
///
/// # Errors
/// Returns [`HttpError`] if missing or no longer pending.
pub async fn decline_project_succession_transfer(
    State(state): State<AppState>,
    Path(transfer_id): Path<Uuid>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    state
        .command_service
        .execute_once(
            DeclineProjectSuccessionTransferCommand::new(
                transfer_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "transfer_id": transfer_id, "status": "declined" }),
    ))
}

/// `GET /manifesto/api/organizations/{organization_id}/archived-projects` (`STORY-018`)
///
/// # Errors
/// Returns [`HttpError`] if storage fails.
pub async fn list_archived_organization_projects(
    State(state): State<AppState>,
    Path(organization_id): Path<Uuid>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let projects = state
        .command_service
        .execute_once(
            ListArchivedOrgProjectsCommand::new(organization_id),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "organization_id": organization_id, "projects": projects }),
    ))
}

/// `POST /manifesto/api/projects/{project_id}/unarchive` (`STORY-018`)
///
/// # Errors
/// Returns [`HttpError`] if parent org is still archived, project is public without step-up, or not archived.
pub async fn unarchive_project(
    State(state): State<AppState>,
    Path(project_id): Path<Uuid>,
    headers: HeaderMap,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let has_step_up = has_fresh_public_step_up(&headers);
    let outcome = state
        .command_service
        .execute_once(
            UnarchiveProjectCommand::new(
                project_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
                has_step_up,
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_lifecycle_cmd_error(e, &headers))?;
    Ok(no_store_json(StatusCode::OK, &outcome))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BulkUnarchiveBody {
    pub mode: BulkUnarchiveMode,
    #[serde(default)]
    pub project_ids: Vec<Uuid>,
}

/// `POST /manifesto/api/organizations/{organization_id}/projects/unarchive` (`STORY-018`)
///
/// # Errors
/// Returns [`HttpError`] if org is still archived or public project lacks step-up.
pub async fn bulk_unarchive_organization_projects(
    State(state): State<AppState>,
    Path(organization_id): Path<Uuid>,
    headers: HeaderMap,
    actor: AuthPrincipal,
    Json(body): Json<BulkUnarchiveBody>,
) -> Result<Response, HttpError> {
    let has_step_up = has_fresh_public_step_up(&headers);
    let outcome = state
        .command_service
        .execute_once(
            BulkUnarchiveOrgProjectsCommand::new(
                organization_id,
                body.mode,
                body.project_ids,
                actor.principal.subject,
                actor.principal.issuer.clone(),
                has_step_up,
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_lifecycle_cmd_error(e, &headers))?;
    Ok(no_store_json(StatusCode::OK, &outcome))
}

/// `GET /manifesto/api/projects/{project_id}/contributions` (`STORY-016`)
///
/// # Errors
/// Returns [`HttpError`] if storage fails.
pub async fn list_project_contributions(
    State(state): State<AppState>,
    Path(project_id): Path<Uuid>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let contributions = state
        .command_service
        .execute_once(
            ListProjectContributionsCommand::new(project_id),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "project_id": project_id, "contributions": contributions }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateContributionBody {
    pub kind: ContributionKind,
    #[serde(default)]
    pub parent_id: Option<Uuid>,
    #[serde(default)]
    pub author_display_label: Option<String>,
    #[serde(default)]
    pub co_author_user_ids: Vec<Uuid>,
    #[serde(default)]
    pub title: Option<String>,
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<CreateAttachmentPayload>,
}

/// `POST /manifesto/api/projects/{project_id}/contributions` (`STORY-016`)
///
/// # Errors
/// Returns [`HttpError`] on validation failure or storage unavailability.
pub async fn create_project_contribution(
    State(state): State<AppState>,
    Path(project_id): Path<Uuid>,
    actor: AuthPrincipal,
    Json(body): Json<CreateContributionBody>,
) -> Result<Response, HttpError> {
    let attachments =
        decode_attachment_payloads(body.attachments).map_err(|msg| HttpError::BadRequest {
            message: msg.to_owned(),
        })?;
    let created = state
        .command_service
        .execute_once(
            CreateProjectContributionCommand::new(CreateContributionInput {
                project_id,
                kind: body.kind,
                parent_id: body.parent_id,
                author_user_id: actor.principal.subject,
                author_issuer: actor.principal.issuer.clone(),
                author_display_label: body.author_display_label,
                co_author_user_ids: body.co_author_user_ids,
                title: body.title,
                body: body.body,
                attachments,
            }),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(StatusCode::CREATED, &created))
}

/// `POST /manifesto/api/projects/{project_id}/contributions/{contribution_id}/incorporate` (`STORY-016`)
///
/// # Errors
/// Returns [`HttpError::NotFound`] if the contribution does not exist or was erased.
pub async fn incorporate_project_contribution(
    State(state): State<AppState>,
    Path((project_id, contribution_id)): Path<(Uuid, Uuid)>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let updated = state
        .command_service
        .execute_once(
            IncorporateProjectContributionCommand::new(project_id, contribution_id),
            principal_context(&actor),
        )
        .await
        .map_err(error_mapper)?;
    Ok(no_store_json(StatusCode::OK, &updated))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InternalPrincipalReq {
    user_id: Uuid,
    issuer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InternalCancelTransferReq {
    initiator_user_id: Uuid,
    initiator_issuer: String,
    resource_id: Uuid,
    transfer_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InternalArchiveOrgReq {
    actor_user_id: Uuid,
    actor_issuer: String,
}

async fn parse_internal_json<T: serde::de::DeserializeOwned>(
    request: Request,
) -> Result<T, StatusCode> {
    if request.uri().query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let body = axum::body::to_bytes(request.into_body(), 4096)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)
}

/// Internal mTLS peer-SAN routes for standalone IAM and Hive calls into Manifesto (ADR 0104 / 0425).
pub fn internal_account_lifecycle_routes(
    usecase: Arc<ProjectLifecycleUseCase>,
    allowed_peer_sans: &[String],
) -> Router {
    let refs: Vec<&str> = allowed_peer_sans.iter().map(String::as_str).collect();
    Router::new()
        .route(
            "/manifesto/internal/account-lifecycle/v1/responsibilities",
            post(internal_responsibilities),
        )
        .route(
            "/manifesto/internal/account-lifecycle/v1/pending-transfers",
            post(internal_pending_transfers),
        )
        .route(
            "/manifesto/internal/account-lifecycle/v1/cancel-transfer",
            post(internal_cancel_transfer),
        )
        .route(
            "/manifesto/internal/account-lifecycle/v1/erasure",
            post(internal_erasure),
        )
        .route(
            "/manifesto/internal/account-lifecycle/v1/organizations/{organization_id}/archive-projects",
            post(internal_archive_org_projects),
        )
        .route_layer(PeerSanGuard::new(&refs))
        .with_state(usecase)
}

async fn internal_responsibilities(
    State(usecase): State<Arc<ProjectLifecycleUseCase>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalPrincipalReq = parse_internal_json(request).await?;
    let projects = usecase
        .assess_responsibilities(req.user_id, &req.issuer)
        .await
        .map_err(|e| map_domain_status(&e))?;
    let projected: Vec<serde_json::Value> = projects
        .into_iter()
        .map(|item| {
            let pending = item.pending_transfer.map(|t| {
                serde_json::json!({
                    "transfer_id": t.transfer_id,
                    "scope": "project",
                    "resource_id": t.project_id,
                    "resource_name": t.project_name,
                    "nominee_user_id": t.nominee_user_id,
                    "nominee_issuer": t.nominee_issuer,
                    "status": t.status,
                    "expires_at": t.expires_at,
                })
            });
            serde_json::json!({
                "scope": "project",
                "resource_id": item.project_id,
                "resource_name": item.project_name,
                "organization_id": item.organization_id,
                "archived": item.status == "archived",
                "blocking": item.blocking,
                "required_responsibility": item.required_responsibility,
                "covered_by_other_admin": false,
                "covered_by_org_inheritance": item.covered_by_org_inheritance,
                "requires_direct_project_transfer": item.requires_direct_project_transfer,
                "allowed_actions": item.allowed_actions,
                "eligible_successors": item.eligible_successors,
                "pending_transfer": pending,
            })
        })
        .collect();
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "items": projected }),
    ))
}

async fn internal_pending_transfers(
    State(usecase): State<Arc<ProjectLifecycleUseCase>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalPrincipalReq = parse_internal_json(request).await?;
    let transfers = usecase
        .list_pending_transfers_by_initiator(req.user_id, &req.issuer)
        .await
        .map_err(|e| map_domain_status(&e))?;
    let projected: Vec<serde_json::Value> = transfers
        .into_iter()
        .map(|t| {
            serde_json::json!({
                "transfer_id": t.transfer_id,
                "scope": "project",
                "resource_id": t.project_id,
                "resource_name": t.project_name,
                "nominee_user_id": t.nominee_user_id,
                "nominee_issuer": t.nominee_issuer,
                "status": t.status,
                "expires_at": t.expires_at,
            })
        })
        .collect();
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "transfers": projected }),
    ))
}

async fn internal_cancel_transfer(
    State(usecase): State<Arc<ProjectLifecycleUseCase>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalCancelTransferReq = parse_internal_json(request).await?;
    usecase
        .cancel_succession_transfer(
            req.resource_id,
            req.transfer_id,
            req.initiator_user_id,
            &req.initiator_issuer,
            true,
        )
        .await
        .map_err(|e| map_domain_status(&e))?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "cancelled": true }),
    ))
}

async fn internal_erasure(
    State(usecase): State<Arc<ProjectLifecycleUseCase>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalPrincipalReq = parse_internal_json(request).await?;
    usecase
        .apply_account_erasure(req.user_id, &req.issuer)
        .await
        .map_err(|e| map_domain_status(&e))?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "erased": true }),
    ))
}

async fn internal_archive_org_projects(
    State(usecase): State<Arc<ProjectLifecycleUseCase>>,
    Path(organization_id): Path<Uuid>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalArchiveOrgReq = parse_internal_json(request).await?;
    let disabled_project_ids = usecase
        .archive_organization_projects(organization_id, req.actor_user_id, &req.actor_issuer)
        .await
        .map_err(|e| map_domain_status(&e))?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "disabled_project_ids": disabled_project_ids }),
    ))
}
