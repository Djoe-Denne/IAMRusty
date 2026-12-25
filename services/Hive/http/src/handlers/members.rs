use crate::error::HttpError;
use axum::{
    extract::{Path, Query, State},
    response::Json,
};
use hive_application::{
    AddMemberCommand, AddMemberRequest, GetMemberCommand, ListMembersCommand, MemberListResponse,
    MemberResponse, PaginationRequest, RemoveMemberCommand, UpdateMemberCommand,
    UpdateMemberRolesRequest,
};
use rustycog::command::CommandContext;
use rustycog::http::{AppState, AuthPrincipal, ValidatedJson};
use rustycog::permission::{PrincipalRef, ResourceId};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberPrincipalQuery {
    pub issuer: Option<String>,
}

fn target_issuer(
    actor: &AuthPrincipal,
    issuer: Option<&str>,
    user_id: Uuid,
) -> Result<String, HttpError> {
    let issuer = issuer.unwrap_or(&actor.principal.issuer);
    PrincipalRef::new(issuer, user_id).map_err(|_| HttpError::Forbidden)?;
    Ok(issuer.to_owned())
}

fn context(actor: &AuthPrincipal, operation: &str) -> CommandContext {
    CommandContext::new()
        .with_user_id(actor.principal.subject)
        .with_metadata("principal_issuer".into(), actor.principal.issuer.clone())
        .with_metadata("operation".into(), operation.into())
}

fn member_command_error(error: &rustycog::command::CommandError) -> HttpError {
    let code = match error {
        rustycog::command::CommandError::Business { code, .. } => code.as_str(),
        _ => "",
    };
    if code == "MEMBER_PRINCIPAL_AMBIGUOUS" {
        HttpError::Conflict {
            message: "MEMBER_PRINCIPAL_AMBIGUOUS".into(),
        }
    } else if matches!(
        code,
        "PERMISSION_DENIED" | "PRINCIPAL_INVALID" | "PRINCIPAL_INCOMPATIBLE"
    ) {
        HttpError::Forbidden
    } else {
        HttpError::Internal {
            message: "Membership operation failed".into(),
        }
    }
}

/// Add a target principal, independently of the authenticated actor.
///
/// # Errors
///
/// Returns an error if the target issuer is invalid or the membership command fails.
pub async fn add_member(
    State(state): State<AppState>,
    Path(organization_id): Path<ResourceId>,
    headers: axum::http::HeaderMap,
    actor: AuthPrincipal,
    ValidatedJson(request): ValidatedJson<AddMemberRequest>,
) -> Result<Json<MemberResponse>, HttpError> {
    crate::error::require_admin_role_step_up(&headers, &request.roles)?;
    target_issuer(&actor, request.issuer.as_deref(), request.user_id)?;
    let command = AddMemberCommand::new(
        organization_id.id(),
        &request,
        actor.principal.subject,
        actor.principal.issuer.clone(),
    );
    let result = state
        .command_service
        .execute(command, context(&actor, "add_member"))
        .await
        .map_err(|error| member_command_error(&error))?;
    Ok(Json(result))
}

/// Membership responses retain each issuer even when several share a UUID.
///
/// # Errors
///
/// Returns an error if the membership list command fails.
pub async fn list_members(
    State(state): State<AppState>,
    Path(organization_id): Path<ResourceId>,
    actor: AuthPrincipal,
    Query(pagination): Query<PaginationRequest>,
) -> Result<Json<MemberListResponse>, HttpError> {
    crate::validate_query_params(&pagination)?;
    let command = ListMembersCommand::new(
        organization_id.id(),
        pagination,
        Some(actor.principal.subject),
        actor.principal.issuer.clone(),
    );
    let result = state
        .command_service
        .execute(command, context(&actor, "list_members"))
        .await
        .map_err(|error| member_command_error(&error))?;
    Ok(Json(result))
}

/// An omitted target issuer means only the actor's exact issuer.
///
/// # Errors
///
/// Returns an error if the target issuer is invalid or the membership lookup fails.
pub async fn get_member(
    State(state): State<AppState>,
    Path((organization_id, user_id)): Path<(ResourceId, ResourceId)>,
    actor: AuthPrincipal,
    Query(target): Query<MemberPrincipalQuery>,
) -> Result<Json<MemberResponse>, HttpError> {
    let issuer = target_issuer(&actor, target.issuer.as_deref(), user_id.id())?;
    let command = GetMemberCommand::new(
        organization_id.id(),
        user_id.id(),
        Some(actor.principal.subject),
        actor.principal.issuer.clone(),
    )
    .with_target_issuer(issuer);
    let result = state
        .command_service
        .execute(command, context(&actor, "get_member"))
        .await
        .map_err(|error| member_command_error(&error))?;
    Ok(Json(result))
}

/// Delete only the selected principal, never every member sharing its UUID.
///
/// # Errors
///
/// Returns an error if the target issuer is invalid or the removal command fails.
pub async fn remove_member(
    State(state): State<AppState>,
    Path((organization_id, user_id)): Path<(ResourceId, ResourceId)>,
    actor: AuthPrincipal,
    Query(target): Query<MemberPrincipalQuery>,
) -> Result<Json<()>, HttpError> {
    let issuer = target_issuer(&actor, target.issuer.as_deref(), user_id.id())?;
    let command = RemoveMemberCommand::new(
        organization_id.id(),
        user_id.id(),
        actor.principal.subject,
        actor.principal.issuer.clone(),
    )
    .with_target_issuer(issuer);
    state
        .command_service
        .execute(command, context(&actor, "remove_member"))
        .await
        .map_err(|error| member_command_error(&error))?;
    Ok(Json(()))
}

/// Update target roles without replacing its authority with the actor's authority.
///
/// # Errors
///
/// Returns an error if the target issuer is invalid or the role update command fails.
pub async fn update_member(
    State(state): State<AppState>,
    Path((organization_id, user_id)): Path<(ResourceId, ResourceId)>,
    headers: axum::http::HeaderMap,
    actor: AuthPrincipal,
    ValidatedJson(request): ValidatedJson<UpdateMemberRolesRequest>,
) -> Result<Json<MemberResponse>, HttpError> {
    crate::error::require_admin_role_step_up(&headers, &request.roles)?;
    target_issuer(&actor, request.issuer.as_deref(), user_id.id())?;
    let command = UpdateMemberCommand::new(
        organization_id.id(),
        user_id.id(),
        &request,
        actor.principal.subject,
        actor.principal.issuer.clone(),
    );
    let result = state
        .command_service
        .execute(command, context(&actor, "update_member"))
        .await
        .map_err(|error| member_command_error(&error))?;
    Ok(Json(result))
}

#[cfg(test)]
mod principal_error_tests {
    use super::*;
    use axum::response::IntoResponse;

    #[test]
    fn member_principal_ambiguity_is_conflict_without_identity_echo() {
        let error = rustycog::command::CommandError::business(
            "MEMBER_PRINCIPAL_AMBIGUOUS",
            "private-identity",
        );
        let mapped = member_command_error(&error);
        match &mapped {
            HttpError::Conflict { message } => assert_eq!(message, "MEMBER_PRINCIPAL_AMBIGUOUS"),
            _ => panic!("ambiguous target must map to conflict"),
        }
        assert_eq!(
            mapped.into_response().status(),
            axum::http::StatusCode::CONFLICT
        );
        let untrusted_text = rustycog::command::CommandError::business(
            "member_failed",
            "MEMBER_PRINCIPAL_AMBIGUOUS private-identity",
        );
        assert_eq!(
            member_command_error(&untrusted_text)
                .into_response()
                .status(),
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    async fn test_actor() -> AuthPrincipal {
        use axum::extract::FromRequestParts;
        use axum::http::Request;
        use rustycog::http::JwtPrincipal;
        use rustycog::permission::PrincipalPolicy;
        use std::sync::Arc;

        let (mut parts, ()) = Request::new(()).into_parts();
        parts.extensions.insert(JwtPrincipal {
            iss: "https://iam.example".into(),
            sub: Uuid::new_v4(),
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
    async fn add_and_update_member_require_step_up_for_admin_role_elevation() {
        use axum::http::HeaderMap;
        use hive_application::dto::{MemberRole, MemberRolePermission};
        use rustycog::command::{CommandRegistry, GenericCommandService};
        use rustycog::http::UserIdExtractor;
        use rustycog::permission::InMemoryPermissionChecker;
        use std::sync::Arc;

        let org_id = Uuid::new_v4();
        let target_id = Uuid::new_v4();
        let state = State(AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            UserIdExtractor::from_resolved_secret("hive-step-up-test").unwrap(),
            Arc::new(InMemoryPermissionChecker::new()),
        ));
        let actor = test_actor().await;
        let mut principal_headers = HeaderMap::new();
        principal_headers.insert("x-principal-iss", "https://iam.example".parse().unwrap());
        let admin_roles = vec![MemberRole {
            organization_id: org_id,
            resource: "organization".into(),
            permissions: MemberRolePermission::Admin,
        }];

        let add_err = add_member(
            state.clone(),
            Path(ResourceId::new(org_id)),
            principal_headers.clone(),
            actor.clone(),
            ValidatedJson(AddMemberRequest {
                user_id: target_id,
                issuer: None,
                roles: admin_roles.clone(),
            }),
        )
        .await
        .expect_err("admin add without step-up must fail");
        assert!(matches!(add_err, HttpError::StepUpRequired(_)));

        let upd_err = update_member(
            state.clone(),
            Path((ResourceId::new(org_id), ResourceId::new(target_id))),
            principal_headers.clone(),
            actor.clone(),
            ValidatedJson(UpdateMemberRolesRequest {
                issuer: None,
                roles: admin_roles.clone(),
            }),
        )
        .await
        .expect_err("admin update without step-up must fail");
        assert!(matches!(upd_err, HttpError::StepUpRequired(_)));

        let mut fresh_headers = principal_headers;
        fresh_headers.insert(
            browser_session_proof::step_up::STEP_UP_VERIFIED_AT_HEADER,
            chrono::Utc::now().timestamp().to_string().parse().unwrap(),
        );
        let add_passed = add_member(
            state.clone(),
            Path(ResourceId::new(org_id)),
            fresh_headers.clone(),
            actor.clone(),
            ValidatedJson(AddMemberRequest {
                user_id: target_id,
                issuer: None,
                roles: admin_roles.clone(),
            }),
        )
        .await
        .expect_err("empty registry");
        assert!(matches!(add_passed, HttpError::Internal { .. }));

        let upd_passed = update_member(
            state,
            Path((ResourceId::new(org_id), ResourceId::new(target_id))),
            fresh_headers,
            actor,
            ValidatedJson(UpdateMemberRolesRequest {
                issuer: None,
                roles: admin_roles,
            }),
        )
        .await
        .expect_err("empty registry");
        assert!(matches!(upd_passed, HttpError::Internal { .. }));
    }
}
