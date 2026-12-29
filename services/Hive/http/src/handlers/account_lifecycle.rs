//! HTTP handlers for Hive organization archival, responsibilities, and 14-day succession transfers (ADR 0425).

use axum::{
    extract::{Path, Request, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use browser_session_proof::step_up::HighBlastRadiusAction;
use hive_application::command::account_lifecycle::{
    AcceptOrgSuccessionTransferCommand, ArchiveOrganizationCommand,
    AssessOrgResponsibilitiesCommand, CancelOrgSuccessionTransferCommand,
    CreateOrgSuccessionTransferCommand, CreateOrgSuccessionTransferRequest,
    DeclineOrgSuccessionTransferCommand, ListIncomingOrgTransfersCommand,
    UnarchiveOrganizationCommand,
};
use hive_application::usecase::account_lifecycle::OrganizationLifecycleUseCase;
use hive_domain::port::account_lifecycle::{CreateOrgSuccessionTransferInput, OrgLifecycleError};
use rustycog::command::{CommandContext, CommandError};
use rustycog::http::{AppState, AuthPrincipal, PeerSanGuard};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use crate::error::{require_step_up, HttpError};

fn principal_context(actor: &AuthPrincipal) -> CommandContext {
    CommandContext::new()
        .with_user_id(actor.principal.subject)
        .with_metadata("principal_issuer".into(), actor.principal.issuer.clone())
}

fn map_cmd_error(err: &CommandError) -> HttpError {
    match err {
        CommandError::Validation { message, .. } => HttpError::Validation {
            message: message.clone(),
        },
        CommandError::Authentication { .. } => HttpError::Forbidden,
        CommandError::Business { code, message } if code == "not_found" => {
            let _ = message;
            HttpError::NotFound
        }
        CommandError::Business { code, message }
            if code == "transfer_already_effective" || code == "lifecycle_conflict" =>
        {
            HttpError::Conflict {
                message: message.clone(),
            }
        }
        CommandError::Infrastructure { code, .. }
            if code == "cascade_unavailable" || code == "lifecycle_unavailable" =>
        {
            HttpError::InvitationUnavailable
        }
        _ => HttpError::Internal {
            message: err.to_string(),
        },
    }
}

const fn map_domain_status(err: &OrgLifecycleError) -> StatusCode {
    match err {
        OrgLifecycleError::NotFound => StatusCode::NOT_FOUND,
        OrgLifecycleError::PermissionDenied => StatusCode::FORBIDDEN,
        OrgLifecycleError::InvalidInput(_) => StatusCode::BAD_REQUEST,
        OrgLifecycleError::TransferAlreadyEffective | OrgLifecycleError::Conflict(_) => {
            StatusCode::CONFLICT
        }
        OrgLifecycleError::CascadeUnavailable | OrgLifecycleError::Unavailable => {
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

fn no_store_json<T: Serialize>(status: StatusCode, payload: &T) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(payload)).into_response()
}

/// `GET /hive/api/me/responsibilities`
///
/// # Errors
/// Returns [`HttpError`] if Hive storage is unavailable.
pub async fn get_my_organization_responsibilities(
    State(state): State<AppState>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let items = state
        .command_service
        .execute_once(
            AssessOrgResponsibilitiesCommand::new(
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_cmd_error(&e))?;
    let blocking_count = items.iter().filter(|item| item.blocking).count();
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({
            "service": "hive",
            "status": "ready",
            "blocking_count": blocking_count,
            "organizations": items,
        }),
    ))
}

/// `GET /hive/api/me/succession-transfers`
///
/// # Errors
/// Returns [`HttpError`] if Hive storage is unavailable.
pub async fn list_my_incoming_org_transfers(
    State(state): State<AppState>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let transfers = state
        .command_service
        .execute_once(
            ListIncomingOrgTransfersCommand::new(
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_cmd_error(&e))?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "transfers": transfers }),
    ))
}

/// `POST /hive/api/organizations/{organization_id}/archive`
///
/// # Errors
/// Returns [`HttpError`] on missing step-up, missing org, or unavailable Manifesto cascade.
pub async fn archive_organization(
    State(state): State<AppState>,
    Path(organization_id): Path<Uuid>,
    headers: HeaderMap,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    require_step_up(&headers, HighBlastRadiusAction::DeleteOrArchiveOrganization)?;
    let outcome = state
        .command_service
        .execute_once(
            ArchiveOrganizationCommand::new(
                organization_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_cmd_error(&e))?;
    Ok(no_store_json(StatusCode::OK, &outcome))
}

/// `POST /hive/api/organizations/{organization_id}/unarchive`
///
/// # Errors
/// Returns [`HttpError`] on missing step-up or missing organization.
pub async fn unarchive_organization(
    State(state): State<AppState>,
    Path(organization_id): Path<Uuid>,
    headers: HeaderMap,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    require_step_up(&headers, HighBlastRadiusAction::DeleteOrArchiveOrganization)?;
    let outcome = state
        .command_service
        .execute_once(
            UnarchiveOrganizationCommand::new(
                organization_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_cmd_error(&e))?;
    Ok(no_store_json(StatusCode::OK, &outcome))
}

/// `POST /hive/api/organizations/{organization_id}/succession-transfers`
///
/// # Errors
/// Returns [`HttpError`] on missing step-up, permission denial, conflict, or validation failure.
pub async fn create_org_succession_transfer(
    State(state): State<AppState>,
    Path(organization_id): Path<Uuid>,
    headers: HeaderMap,
    actor: AuthPrincipal,
    Json(body): Json<CreateOrgSuccessionTransferRequest>,
) -> Result<Response, HttpError> {
    require_step_up(&headers, HighBlastRadiusAction::ElevateOrganizationRole)?;
    let created = state
        .command_service
        .execute_once(
            CreateOrgSuccessionTransferCommand::new(CreateOrgSuccessionTransferInput {
                organization_id,
                initiator_user_id: actor.principal.subject,
                initiator_issuer: actor.principal.issuer.clone(),
                nominee_user_id: body.nominee_user_id,
                nominee_issuer: body.nominee_issuer,
                nominee_email: body.nominee_email,
                target_role: body.target_role,
            }),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_cmd_error(&e))?;
    Ok(no_store_json(StatusCode::CREATED, &created))
}

/// `POST /hive/api/organizations/{organization_id}/succession-transfers/{transfer_id}/cancel`
///
/// # Errors
/// Returns [`HttpError::Conflict`] if already accepted, or [`HttpError::NotFound`].
pub async fn cancel_org_succession_transfer(
    State(state): State<AppState>,
    Path((organization_id, transfer_id)): Path<(Uuid, Uuid)>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    state
        .command_service
        .execute_once(
            CancelOrgSuccessionTransferCommand::new(
                organization_id,
                transfer_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
                false,
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_cmd_error(&e))?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "transfer_id": transfer_id, "status": "cancelled" }),
    ))
}

/// `POST /hive/api/succession-transfers/{transfer_id}/accept`
///
/// # Errors
/// Returns [`HttpError`] if the transfer is missing, expired, or no longer pending.
pub async fn accept_org_succession_transfer(
    State(state): State<AppState>,
    Path(transfer_id): Path<Uuid>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    let accepted = state
        .command_service
        .execute_once(
            AcceptOrgSuccessionTransferCommand::new(
                transfer_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_cmd_error(&e))?;
    Ok(no_store_json(StatusCode::OK, &accepted))
}

/// `POST /hive/api/succession-transfers/{transfer_id}/decline`
///
/// # Errors
/// Returns [`HttpError`] if the transfer is missing or no longer pending.
pub async fn decline_org_succession_transfer(
    State(state): State<AppState>,
    Path(transfer_id): Path<Uuid>,
    actor: AuthPrincipal,
) -> Result<Response, HttpError> {
    state
        .command_service
        .execute_once(
            DeclineOrgSuccessionTransferCommand::new(
                transfer_id,
                actor.principal.subject,
                actor.principal.issuer.clone(),
            ),
            principal_context(&actor),
        )
        .await
        .map_err(|e| map_cmd_error(&e))?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "transfer_id": transfer_id, "status": "declined" }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InternalPrincipalRequest {
    user_id: Uuid,
    issuer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InternalCancelTransferRequest {
    initiator_user_id: Uuid,
    initiator_issuer: String,
    resource_id: Uuid,
    transfer_id: Uuid,
}

#[derive(Clone)]
struct InternalLifecycleState {
    usecase: Arc<OrganizationLifecycleUseCase>,
}

async fn read_internal_json<T: serde::de::DeserializeOwned>(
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

/// Internal mTLS peer-SAN routes consumed by standalone `IAMRusty` (ADR 0104 / 0425).
pub fn internal_account_lifecycle_routes(
    usecase: Arc<OrganizationLifecycleUseCase>,
    allowed_peer_san: &str,
) -> Router {
    let state = InternalLifecycleState { usecase };
    let guard = PeerSanGuard::new(&[allowed_peer_san]);
    Router::new()
        .route(
            "/hive/internal/account-lifecycle/v1/responsibilities",
            post(internal_responsibilities),
        )
        .route(
            "/hive/internal/account-lifecycle/v1/pending-transfers",
            post(internal_pending_transfers),
        )
        .route(
            "/hive/internal/account-lifecycle/v1/cancel-transfer",
            post(internal_cancel_transfer),
        )
        .route(
            "/hive/internal/account-lifecycle/v1/erasure",
            post(internal_erasure),
        )
        .route_layer(guard)
        .with_state(state)
}

async fn internal_responsibilities(
    State(state): State<InternalLifecycleState>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalPrincipalRequest = read_internal_json(request).await?;
    let items = state
        .usecase
        .assess_responsibilities(req.user_id, &req.issuer)
        .await
        .map_err(|e| map_domain_status(&e))?;
    let projected: Vec<serde_json::Value> = items
        .into_iter()
        .map(|item| {
            let pending = item.pending_transfer.map(|t| {
                serde_json::json!({
                    "transfer_id": t.transfer_id,
                    "scope": "organization",
                    "resource_id": t.organization_id,
                    "resource_name": t.organization_name,
                    "nominee_user_id": t.nominee_user_id,
                    "nominee_issuer": t.nominee_issuer,
                    "status": t.status,
                    "expires_at": t.expires_at,
                })
            });
            serde_json::json!({
                "scope": "organization",
                "resource_id": item.organization_id,
                "resource_name": item.organization_name,
                "organization_id": item.organization_id,
                "archived": item.archived,
                "blocking": item.blocking,
                "required_responsibility": item.required_responsibility,
                "covered_by_other_admin": item.covered_by_other_admin,
                "covered_by_org_inheritance": false,
                "requires_direct_project_transfer": false,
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
    State(state): State<InternalLifecycleState>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalPrincipalRequest = read_internal_json(request).await?;
    let transfers = state
        .usecase
        .list_pending_transfers_by_initiator(req.user_id, &req.issuer)
        .await
        .map_err(|e| map_domain_status(&e))?;
    let projected: Vec<serde_json::Value> = transfers
        .into_iter()
        .map(|t| {
            serde_json::json!({
                "transfer_id": t.transfer_id,
                "scope": "organization",
                "resource_id": t.organization_id,
                "resource_name": t.organization_name,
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
    State(state): State<InternalLifecycleState>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalCancelTransferRequest = read_internal_json(request).await?;
    state
        .usecase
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
    State(state): State<InternalLifecycleState>,
    request: Request,
) -> Result<Response, StatusCode> {
    let req: InternalPrincipalRequest = read_internal_json(request).await?;
    state
        .usecase
        .apply_account_erasure(req.user_id, &req.issuer)
        .await
        .map_err(|e| map_domain_status(&e))?;
    Ok(no_store_json(
        StatusCode::OK,
        &serde_json::json!({ "erased": true }),
    ))
}
