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

#[cfg(test)]
mod tests {
    use super::{
        internal_account_lifecycle_routes, internal_cancel_transfer, internal_erasure,
        internal_pending_transfers, internal_responsibilities, map_cmd_error, map_domain_status,
        InternalLifecycleState,
    };
    use async_trait::async_trait;
    use axum::body::{to_bytes, Body};
    use axum::extract::{Request, State};
    use axum::http::StatusCode;
    use chrono::{DateTime, Utc};
    use hive_application::usecase::account_lifecycle::OrganizationLifecycleUseCase;
    use hive_domain::port::account_lifecycle::{
        CreateOrgSuccessionTransferInput, ManifestoOrgArchiveClient, OrgLifecycleError,
        OrgPendingTransfer, OrgResponsibilityItem, OrgSuccessionCandidate, OrgTransferRole,
        OrganizationLifecycleRepository,
    };
    use rustycog::command::CommandError;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use tower::ServiceExt as _;
    use uuid::Uuid;

    struct StubRepo {
        fail: bool,
    }

    #[async_trait]
    impl OrganizationLifecycleRepository for StubRepo {
        async fn assess_responsibilities(
            &self,
            _: Uuid,
            iss: &str,
        ) -> Result<Vec<OrgResponsibilityItem>, OrgLifecycleError> {
            if self.fail {
                return Err(OrgLifecycleError::Unavailable);
            }
            let org_id = Uuid::new_v4();
            Ok(vec![OrgResponsibilityItem {
                organization_id: org_id,
                organization_name: "Acme".into(),
                archived: false,
                blocking: true,
                required_responsibility: "owner".into(),
                covered_by_other_admin: false,
                allowed_actions: vec!["transfer_owner".into()],
                eligible_successors: Vec::new(),
                pending_transfer: Some(OrgPendingTransfer {
                    transfer_id: Uuid::new_v4(),
                    organization_id: org_id,
                    organization_name: "Acme".into(),
                    nominee_user_id: Uuid::new_v4(),
                    nominee_issuer: iss.to_owned(),
                    target_role: OrgTransferRole::Owner,
                    status: "pending".into(),
                    expires_at: Utc::now(),
                }),
            }])
        }
        async fn list_pending_transfers_by_initiator(
            &self,
            _: Uuid,
            iss: &str,
        ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
            if self.fail {
                return Err(OrgLifecycleError::Unavailable);
            }
            Ok(vec![OrgPendingTransfer {
                transfer_id: Uuid::new_v4(),
                organization_id: Uuid::new_v4(),
                organization_name: "Acme".into(),
                nominee_user_id: Uuid::new_v4(),
                nominee_issuer: iss.to_owned(),
                target_role: OrgTransferRole::Admin,
                status: "pending".into(),
                expires_at: Utc::now(),
            }])
        }
        async fn list_incoming_transfers_for_nominee(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
            Ok(Vec::new())
        }
        async fn organization_exists(&self, _: Uuid) -> Result<bool, OrgLifecycleError> {
            Ok(true)
        }
        async fn archive_organization(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<DateTime<Utc>, OrgLifecycleError> {
            Ok(Utc::now())
        }
        async fn unarchive_organization(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<(), OrgLifecycleError> {
            Ok(())
        }
        async fn create_succession_transfer(
            &self,
            _: CreateOrgSuccessionTransferInput,
        ) -> Result<OrgPendingTransfer, OrgLifecycleError> {
            Err(OrgLifecycleError::Unavailable)
        }
        async fn cancel_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<(), OrgLifecycleError> {
            if self.fail {
                Err(OrgLifecycleError::TransferAlreadyEffective)
            } else {
                Ok(())
            }
        }
        async fn accept_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<OrgPendingTransfer, OrgLifecycleError> {
            Err(OrgLifecycleError::Unavailable)
        }
        async fn decline_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<(), OrgLifecycleError> {
            Ok(())
        }
        async fn apply_account_erasure(&self, _: Uuid, _: &str) -> Result<(), OrgLifecycleError> {
            if self.fail {
                Err(OrgLifecycleError::Unavailable)
            } else {
                Ok(())
            }
        }
        async fn is_organization_archived(&self, _: Uuid) -> Result<bool, OrgLifecycleError> {
            Ok(false)
        }
        async fn list_active_admins(
            &self,
            _: Uuid,
        ) -> Result<Vec<OrgSuccessionCandidate>, OrgLifecycleError> {
            Ok(Vec::new())
        }
    }

    struct StubCascade;

    #[async_trait]
    impl ManifestoOrgArchiveClient for StubCascade {
        async fn archive_organization_projects(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<Uuid>, OrgLifecycleError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn maps_all_cmd_and_domain_error_statuses() {
        let _ = map_cmd_error(&CommandError::validation("bad", "bad"));
        let _ = map_cmd_error(&CommandError::authentication("deny", "deny"));
        let _ = map_cmd_error(&CommandError::business("not_found", "nf"));
        let _ = map_cmd_error(&CommandError::business("transfer_already_effective", "c"));
        let _ = map_cmd_error(&CommandError::infrastructure("cascade_unavailable", "u"));
        let _ = map_cmd_error(&CommandError::business("other", "o"));

        assert_eq!(
            map_domain_status(&OrgLifecycleError::NotFound),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            map_domain_status(&OrgLifecycleError::PermissionDenied),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            map_domain_status(&OrgLifecycleError::InvalidInput("x".into())),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            map_domain_status(&OrgLifecycleError::TransferAlreadyEffective),
            StatusCode::CONFLICT
        );
        assert_eq!(
            map_domain_status(&OrgLifecycleError::Conflict("x".into())),
            StatusCode::CONFLICT
        );
        assert_eq!(
            map_domain_status(&OrgLifecycleError::CascadeUnavailable),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            map_domain_status(&OrgLifecycleError::Unavailable),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn internal_lifecycle_routes_reject_missing_mtls_and_serve_all_endpoints() {
        let uc = Arc::new(OrganizationLifecycleUseCase::new(
            Arc::new(StubRepo { fail: false }),
            Arc::new(StubCascade),
        ));
        let router = internal_account_lifecycle_routes(uc.clone(), "iam.local");
        let unauth = Request::builder()
            .method("POST")
            .uri("/hive/internal/account-lifecycle/v1/erasure")
            .body(Body::from("{}"))
            .expect("req");
        assert_eq!(
            router.oneshot(unauth).await.expect("resp").status(),
            StatusCode::FORBIDDEN
        );

        let state = InternalLifecycleState { usecase: uc };
        let principal =
            json!({ "user_id": Uuid::new_v4(), "issuer": "https://iam.test" }).to_string();

        let bad_query = Request::builder()
            .uri("/x?foo=bar")
            .body(Body::from(principal.clone()))
            .expect("req");
        assert_eq!(
            internal_responsibilities(State(state.clone()), bad_query)
                .await
                .unwrap_err(),
            StatusCode::BAD_REQUEST
        );

        let r1 = internal_responsibilities(
            State(state.clone()),
            Request::builder()
                .body(Body::from(principal.clone()))
                .expect("req"),
        )
        .await
        .expect("resp");
        assert_eq!(r1.status(), StatusCode::OK);
        let b1: Value =
            serde_json::from_slice(&to_bytes(r1.into_body(), 4096).await.expect("body"))
                .expect("json");
        assert_eq!(b1["items"].as_array().expect("items").len(), 1);

        let r2 = internal_pending_transfers(
            State(state.clone()),
            Request::builder()
                .body(Body::from(principal.clone()))
                .expect("req"),
        )
        .await
        .expect("resp");
        assert_eq!(r2.status(), StatusCode::OK);

        let cancel_body = json!({
            "initiator_user_id": Uuid::new_v4(),
            "initiator_issuer": "https://iam.test",
            "resource_id": Uuid::new_v4(),
            "transfer_id": Uuid::new_v4(),
        })
        .to_string();
        let r3 = internal_cancel_transfer(
            State(state.clone()),
            Request::builder()
                .body(Body::from(cancel_body.clone()))
                .expect("req"),
        )
        .await
        .expect("resp");
        assert_eq!(r3.status(), StatusCode::OK);

        let r4 = internal_erasure(
            State(state),
            Request::builder()
                .body(Body::from(principal.clone()))
                .expect("req"),
        )
        .await
        .expect("resp");
        assert_eq!(r4.status(), StatusCode::OK);

        let fail_state = InternalLifecycleState {
            usecase: Arc::new(OrganizationLifecycleUseCase::new(
                Arc::new(StubRepo { fail: true }),
                Arc::new(StubCascade),
            )),
        };
        assert_eq!(
            internal_cancel_transfer(
                State(fail_state),
                Request::builder()
                    .body(Body::from(cancel_body))
                    .expect("req")
            )
            .await
            .unwrap_err(),
            StatusCode::CONFLICT
        );
    }
}
