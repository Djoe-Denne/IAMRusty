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

#[cfg(test)]
mod tests {
    use super::{
        internal_account_lifecycle_routes, internal_archive_org_projects, internal_cancel_transfer,
        internal_erasure, internal_pending_transfers, internal_responsibilities, map_domain_status,
        map_lifecycle_cmd_error,
    };
    use async_trait::async_trait;
    use axum::body::{to_bytes, Body};
    use axum::extract::{Path, Request, State};
    use axum::http::{HeaderMap, StatusCode};
    use browser_session_proof::step_up::STEP_UP_VERIFIED_AT_HEADER;
    use chrono::Utc;
    use manifesto_application::usecase::account_lifecycle::ProjectLifecycleUseCase;
    use manifesto_domain::port::repository::account_lifecycle::{
        ArchivedOrgProjectItem, BulkProjectTransferOutcome, BulkUnarchiveMode,
        BulkUnarchiveOutcome, CreateContributionInput, CreateProjectSuccessionTransferInput,
        CustodyPurgeBatch, PrivateMaterialAuthorEntry, ProjectContributionView,
        ProjectLifecycleError, ProjectLifecycleRepository, ProjectPendingTransfer,
        ProjectResponsibilityItem, ProjectSuccessionCandidate, UnarchiveProjectOutcome,
    };
    use rustycog::command::CommandError;
    use rustycog::permission::PrincipalPolicy;
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use tower::ServiceExt as _;
    use uuid::Uuid;

    struct StubRepo {
        fail: bool,
    }

    #[async_trait]
    impl ProjectLifecycleRepository for StubRepo {
        async fn list_user_organization_ids(
            &self,
            _: Uuid,
        ) -> Result<Vec<Uuid>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn assess_responsibilities(
            &self,
            _: Uuid,
            iss: &str,
            _: &BTreeMap<Uuid, Vec<ProjectSuccessionCandidate>>,
        ) -> Result<Vec<ProjectResponsibilityItem>, ProjectLifecycleError> {
            if self.fail {
                return Err(ProjectLifecycleError::Unavailable);
            }
            let pid = Uuid::new_v4();
            Ok(vec![ProjectResponsibilityItem {
                project_id: pid,
                project_name: "Alpha".into(),
                owner_type: "personal".into(),
                organization_id: None,
                status: "active".into(),
                archive_reason: None,
                blocking: true,
                required_responsibility: "owner".into(),
                covered_by_org_inheritance: false,
                requires_direct_project_transfer: true,
                allowed_actions: vec!["transfer_owner".into()],
                eligible_successors: Vec::new(),
                pending_transfer: Some(ProjectPendingTransfer {
                    transfer_id: Uuid::new_v4(),
                    project_id: pid,
                    project_name: "Alpha".into(),
                    organization_id: None,
                    nominee_user_id: Uuid::new_v4(),
                    nominee_issuer: iss.to_owned(),
                    status: "pending".into(),
                    expires_at: Utc::now(),
                }),
            }])
        }
        async fn list_pending_transfers_by_initiator(
            &self,
            _: Uuid,
            iss: &str,
        ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
            Ok(vec![ProjectPendingTransfer {
                transfer_id: Uuid::new_v4(),
                project_id: Uuid::new_v4(),
                project_name: "Alpha".into(),
                organization_id: None,
                nominee_user_id: Uuid::new_v4(),
                nominee_issuer: iss.to_owned(),
                status: "pending".into(),
                expires_at: Utc::now(),
            }])
        }
        async fn list_incoming_transfers_for_nominee(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn create_succession_transfer(
            &self,
            _: CreateProjectSuccessionTransferInput,
        ) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
            Err(ProjectLifecycleError::Unavailable)
        }
        async fn create_bulk_succession_transfers(
            &self,
            _: &[Uuid],
            _: Uuid,
            _: &str,
            _: Uuid,
            _: &str,
            _: Option<&str>,
        ) -> Result<BulkProjectTransferOutcome, ProjectLifecycleError> {
            Err(ProjectLifecycleError::Unavailable)
        }
        async fn cancel_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<(), ProjectLifecycleError> {
            if self.fail {
                Err(ProjectLifecycleError::TransferAlreadyEffective)
            } else {
                Ok(())
            }
        }
        async fn accept_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
            Err(ProjectLifecycleError::Unavailable)
        }
        async fn decline_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<(), ProjectLifecycleError> {
            Ok(())
        }
        async fn archive_organization_projects(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<Uuid>, ProjectLifecycleError> {
            Ok(vec![Uuid::new_v4()])
        }
        async fn list_archived_org_projects(
            &self,
            _: Uuid,
        ) -> Result<Vec<ArchivedOrgProjectItem>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn project_unarchive_meta(
            &self,
            _: Uuid,
        ) -> Result<Option<(String, Option<Uuid>, String)>, ProjectLifecycleError> {
            Ok(None)
        }
        async fn unarchive_project(
            &self,
            pid: Uuid,
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<UnarchiveProjectOutcome, ProjectLifecycleError> {
            Ok(UnarchiveProjectOutcome {
                project_id: pid,
                status: "active".into(),
                visibility: "private".into(),
            })
        }
        async fn unarchive_organization_projects(
            &self,
            oid: Uuid,
            _: BulkUnarchiveMode,
            _: &[Uuid],
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<BulkUnarchiveOutcome, ProjectLifecycleError> {
            Ok(BulkUnarchiveOutcome {
                organization_id: oid,
                unarchived_project_ids: Vec::new(),
                skipped_independent_project_ids: Vec::new(),
            })
        }
        async fn list_contributions(
            &self,
            _: Uuid,
        ) -> Result<Vec<ProjectContributionView>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn create_contribution(
            &self,
            _: CreateContributionInput,
        ) -> Result<ProjectContributionView, ProjectLifecycleError> {
            Err(ProjectLifecycleError::Unavailable)
        }
        async fn incorporate_contribution(
            &self,
            _: Uuid,
            _: Uuid,
        ) -> Result<ProjectContributionView, ProjectLifecycleError> {
            Err(ProjectLifecycleError::Unavailable)
        }
        async fn record_private_material_authors(
            &self,
            _: &[PrivateMaterialAuthorEntry],
        ) -> Result<(), ProjectLifecycleError> {
            Ok(())
        }
        async fn is_private_material_erased(
            &self,
            _: Uuid,
            _: Uuid,
        ) -> Result<bool, ProjectLifecycleError> {
            Ok(false)
        }
        async fn list_unerased_private_materials(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<CustodyPurgeBatch>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn mark_private_materials_erased(
            &self,
            _: Uuid,
            _: Uuid,
            _: &[Uuid],
        ) -> Result<(), ProjectLifecycleError> {
            Ok(())
        }
        async fn apply_account_erasure(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<(), ProjectLifecycleError> {
            if self.fail {
                Err(ProjectLifecycleError::Unavailable)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn maps_manifesto_cmd_and_domain_errors() {
        let empty = HeaderMap::new();
        let _ = map_lifecycle_cmd_error(
            CommandError::business("public_step_up_required", "need"),
            &empty,
        );
        let mut fresh = HeaderMap::new();
        fresh.insert(
            STEP_UP_VERIFIED_AT_HEADER,
            Utc::now().timestamp().to_string().parse().expect("hdr"),
        );
        let _ = map_lifecycle_cmd_error(
            CommandError::business("public_step_up_required", "need"),
            &fresh,
        );
        let _ = map_lifecycle_cmd_error(CommandError::business("not_found", "nf"), &empty);

        assert_eq!(
            map_domain_status(&ProjectLifecycleError::NotFound),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            map_domain_status(&ProjectLifecycleError::PermissionDenied),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            map_domain_status(&ProjectLifecycleError::PublicReopenRequiresStepUp),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            map_domain_status(&ProjectLifecycleError::InvalidInput("x".into())),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            map_domain_status(&ProjectLifecycleError::ParentOrganizationArchived),
            StatusCode::CONFLICT
        );
        assert_eq!(
            map_domain_status(&ProjectLifecycleError::TransferAlreadyEffective),
            StatusCode::CONFLICT
        );
        assert_eq!(
            map_domain_status(&ProjectLifecycleError::Conflict("x".into())),
            StatusCode::CONFLICT
        );
        assert_eq!(
            map_domain_status(&ProjectLifecycleError::Unavailable),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    fn json_req(body: String) -> Request {
        Request::builder().body(Body::from(body)).expect("req")
    }

    #[tokio::test]
    async fn internal_manifesto_lifecycle_routes_enforce_mtls_and_serve_all_endpoints() {
        let policy = Arc::new(PrincipalPolicy::new("https://iam.test", false).expect("policy"));
        let uc = Arc::new(ProjectLifecycleUseCase::new(
            Arc::new(StubRepo { fail: false }),
            policy.clone(),
            None,
            None,
        ));
        let router = internal_account_lifecycle_routes(uc.clone(), &["iam.local".into()]);
        let unauth = Request::builder()
            .method("POST")
            .uri("/manifesto/internal/account-lifecycle/v1/erasure")
            .body(Body::from("{}"))
            .expect("req");
        assert_eq!(
            router.oneshot(unauth).await.expect("resp").status(),
            StatusCode::FORBIDDEN
        );

        let principal =
            json!({ "user_id": Uuid::new_v4(), "issuer": "https://iam.test" }).to_string();
        let bad_q = Request::builder()
            .uri("/x?q=1")
            .body(Body::from(principal.clone()))
            .expect("req");
        assert_eq!(
            internal_responsibilities(State(uc.clone()), bad_q)
                .await
                .unwrap_err(),
            StatusCode::BAD_REQUEST
        );
        let r1 = internal_responsibilities(State(uc.clone()), json_req(principal.clone()))
            .await
            .expect("r1");
        let b1: Value =
            serde_json::from_slice(&to_bytes(r1.into_body(), 4096).await.expect("b")).expect("j");
        assert_eq!(b1["items"].as_array().expect("arr").len(), 1);

        let r2 = internal_pending_transfers(State(uc.clone()), json_req(principal.clone()))
            .await
            .expect("r2");
        assert_eq!(r2.status(), StatusCode::OK);

        let cancel = json!({
            "initiator_user_id": Uuid::new_v4(),
            "initiator_issuer": "https://iam.test",
            "resource_id": Uuid::new_v4(),
            "transfer_id": Uuid::new_v4()
        })
        .to_string();
        let r3 = internal_cancel_transfer(State(uc.clone()), json_req(cancel.clone()))
            .await
            .expect("r3");
        assert_eq!(r3.status(), StatusCode::OK);

        let r4 = internal_erasure(State(uc.clone()), json_req(principal))
            .await
            .expect("r4");
        assert_eq!(r4.status(), StatusCode::OK);

        let arch_body =
            json!({ "actor_user_id": Uuid::new_v4(), "actor_issuer": "https://iam.test" })
                .to_string();
        let r5 =
            internal_archive_org_projects(State(uc), Path(Uuid::new_v4()), json_req(arch_body))
                .await
                .expect("r5");
        assert_eq!(r5.status(), StatusCode::OK);

        let fail_uc = Arc::new(ProjectLifecycleUseCase::new(
            Arc::new(StubRepo { fail: true }),
            policy,
            None,
            None,
        ));
        assert_eq!(
            internal_cancel_transfer(State(fail_uc), json_req(cancel))
                .await
                .unwrap_err(),
            StatusCode::CONFLICT
        );
    }
}
