use axum::{
    body::Bytes,
    extract::{FromRequest, Path, Query, Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Json, Response},
};
use hive_application::{
    AcceptInvitationCommand, CancelInvitationCommand, CreateInvitationCommand,
    CreateInvitationRequest, GetInvitationByTokenCommand, InvitationDetailsResponse,
    InvitationListResponse, InvitationResponse, ListInvitationsCommand, PaginationRequest,
};
use rustycog::command::{CommandContext, CommandError};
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
    if let Some(refusal) = hive_application::organization_admission::Refusal::from_command(error) {
        return HttpError::Application(refusal.into());
    }
    if let rustycog::command::CommandError::Business { code, .. } = error {
        if code == "invitation_not_found" {
            return HttpError::NotFound;
        }
        if code == hive_application::usecase::invitation::EMAIL_MISMATCH {
            return HttpError::EmailMismatchRequiresLinking;
        }
        if code == "invitation_unavailable" {
            return HttpError::InvitationUnavailable;
        }
        if matches!(
            code.as_str(),
            "PERMISSION_DENIED" | "PRINCIPAL_INVALID" | "PRINCIPAL_INCOMPATIBLE"
        ) {
            return HttpError::Forbidden;
        }
    }
    tracing::error!("Invitation command failed");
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
    headers: axum::http::HeaderMap,
    actor: AuthPrincipal,
    ValidatedJson(request): ValidatedJson<CreateInvitationRequest>,
) -> Result<Json<InvitationResponse>, HttpError> {
    crate::error::require_admin_role_step_up(&headers, &request.roles)?;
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
    crate::validate_query_params(&pagination)?;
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

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Acceptance {
    token: String,
}

fn invalid_submission() -> HttpError {
    HttpError::BadRequest {
        message: "Invalid invitation submission".into(),
    }
}

fn decode_submission(bytes: &[u8]) -> Result<String, HttpError> {
    // Serde also accepts positional arrays for named structs. Require an object
    // and deserialize it directly so duplicate token fields remain detectable.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(invalid_submission());
    }
    serde_json::from_slice::<Acceptance>(bytes)
        .map(|input| input.token)
        .map_err(|_| invalid_submission())
}

async fn read_submission(request: Request) -> Result<String, HttpError> {
    let headers = request.headers();
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"));
    if !json
        || headers.get_all(header::CONTENT_TYPE).iter().count() != 1
        || headers.contains_key(header::CONTENT_ENCODING)
        || request.uri().query().is_some()
    {
        return Err(invalid_submission());
    }
    // Bytes honors this route's DefaultBodyLimit even without Content-Length.
    // Never render a parser diagnostic: it may quote a private field or value.
    let bytes = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        Bytes::from_request(request, &()),
    )
    .await
    .map_err(|_| invalid_submission())?
    .map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            HttpError::PayloadTooLarge
        } else {
            invalid_submission()
        }
    })?;
    decode_submission(&bytes)
}

/// Submit a proof from the invitation page's URL fragment in the request body.
pub async fn accept_invitation_json(
    State(state): State<AppState>,
    actor: AuthPrincipal,
    request: Request,
) -> Response {
    dispatch_acceptance(state, actor, read_submission(request).await).await
}

async fn dispatch_acceptance(
    state: AppState,
    actor: AuthPrincipal,
    token: Result<String, HttpError>,
) -> Response {
    let result = match token {
        Ok(token) => {
            let context = invitation_context(&actor, "accept_invitation");
            let command = AcceptInvitationCommand::new(
                token,
                actor.principal.subject,
                actor.principal.issuer,
            );
            state
                .command_service
                .execute_once(command, context)
                .await
                .map(Json)
                .map_err(|error| match error {
                    CommandError::Validation { .. } => invalid_submission(),
                    other => invitation_command_error(&other),
                })
        }
        Err(error) => Err(error),
    };
    ([(header::CACHE_CONTROL, "no-store")], result).into_response()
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use rustycog::command::{Command, CommandError};
    use uuid::Uuid;

    #[test]
    fn acceptance_decodes_exactly_one_named_string_and_never_formats_it() {
        let proof = "private-submission-sentinel";
        let valid = format!(r#" {{ "token" : "{proof}" }} "#);
        let token = decode_submission(valid.as_bytes()).expect("single token object");
        assert_eq!(token, proof);
        let command = AcceptInvitationCommand::new(token, Uuid::new_v4(), "issuer");
        assert!(command.validate().is_ok());
        assert!(!format!("{command:?}").contains(proof));
        for invalid in [
            format!(r#"["{proof}"]"#),
            format!(r#"{{"token":"{proof}","\u0074oken":"second"}}"#),
            format!(r#"{{"token":"{proof}","{proof}":1}}"#),
            format!(r#"{{"token":"{proof}","issuer":"other"}}"#),
            format!(r#"{{"token":"{proof}","user_id":"other"}}"#),
            format!(r#"{{"token":{{"value":"{proof}"}}}}"#),
            format!(r#"{{"token":"{proof}"}} null"#),
        ] {
            let Err(error) = decode_submission(invalid.as_bytes()) else {
                panic!("unexpected acceptance of a noncanonical object");
            };
            assert!(!format!("{error:?}").contains(proof));
            assert!(!error.to_string().contains(proof));
        }
    }

    #[tokio::test]
    async fn ambiguous_or_encoded_bodies_never_reach_the_acceptance_command() {
        for (name, value) in [
            (header::CONTENT_TYPE, "application/json"),
            (header::CONTENT_ENCODING, "gzip"),
        ] {
            let request = axum::http::Request::post("/api/invitations/accept")
                .header(header::CONTENT_TYPE, "application/json")
                .header(name, value)
                .body(axum::body::Body::from(
                    r#"{"token":"private-submission-sentinel"}"#,
                ))
                .unwrap();
            assert!(matches!(
                read_submission(request).await,
                Err(HttpError::BadRequest { .. })
            ));
        }
    }

    #[test]
    fn acceptance_budget_is_distinct_from_ineligible_or_unavailable() {
        let limited =
            invitation_command_error(&CommandError::business("organization_rate_limited", "9"))
                .into_response();
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(limited.headers()["retry-after"], "9");
        assert_eq!(limited.headers()["cache-control"], "no-store");
        for (code, expected) in [
            (
                "organization_budget_unavailable",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            ("invitation_not_found", StatusCode::NOT_FOUND),
            ("PERMISSION_DENIED", StatusCode::FORBIDDEN),
        ] {
            let reply =
                invitation_command_error(&CommandError::business(code, "refused")).into_response();
            assert_eq!(reply.status(), expected);
            assert!(!reply.headers().contains_key("retry-after"));
        }
    }

    #[tokio::test]
    async fn create_invitation_requires_step_up_when_granting_admin() {
        use axum::extract::FromRequestParts;
        use axum::http::{HeaderMap, Request};
        use hive_application::dto::{MemberRole, MemberRolePermission};
        use rustycog::command::{CommandRegistry, GenericCommandService};
        use rustycog::http::{JwtPrincipal, UserIdExtractor};
        use rustycog::permission::{InMemoryPermissionChecker, PrincipalPolicy};
        use std::sync::Arc;
        use uuid::Uuid;

        let org_id = Uuid::new_v4();
        let state = State(AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            UserIdExtractor::from_resolved_secret("hive-invite-step-up").unwrap(),
            Arc::new(InMemoryPermissionChecker::new()),
        ));
        let (mut parts, ()) = Request::new(()).into_parts();
        parts.extensions.insert(JwtPrincipal {
            iss: "https://iam.example".into(),
            sub: Uuid::new_v4(),
            org: None,
        });
        parts.extensions.insert(Arc::new(
            PrincipalPolicy::new("https://iam.example", false).unwrap(),
        ));
        let actor = AuthPrincipal::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-principal-iss", "https://iam.example".parse().unwrap());
        let admin_req = CreateInvitationRequest {
            email: "admin@example.com".into(),
            roles: vec![MemberRole {
                organization_id: org_id,
                resource: "organization".into(),
                permissions: MemberRolePermission::Admin,
            }],
            message: None,
        };
        let denied = create_invitation(
            state.clone(),
            Path(ResourceId::new(org_id)),
            headers.clone(),
            actor.clone(),
            ValidatedJson(admin_req.clone()),
        )
        .await
        .expect_err("admin invite without step-up must fail");
        assert!(matches!(denied, HttpError::StepUpRequired(_)));

        let read_req = CreateInvitationRequest {
            email: "reader@example.com".into(),
            roles: vec![MemberRole {
                organization_id: org_id,
                resource: "organization".into(),
                permissions: MemberRolePermission::Read,
            }],
            message: None,
        };
        let non_admin = create_invitation(
            state.clone(),
            Path(ResourceId::new(org_id)),
            headers.clone(),
            actor.clone(),
            ValidatedJson(read_req),
        )
        .await
        .expect_err("empty registry");
        assert!(matches!(non_admin, HttpError::Internal { .. }));

        headers.insert(
            browser_session_proof::step_up::STEP_UP_VERIFIED_AT_HEADER,
            chrono::Utc::now().timestamp().to_string().parse().unwrap(),
        );
        let allowed = create_invitation(
            state,
            Path(ResourceId::new(org_id)),
            headers,
            actor,
            ValidatedJson(admin_req),
        )
        .await
        .expect_err("empty registry");
        assert!(matches!(allowed, HttpError::Internal { .. }));
    }
}
