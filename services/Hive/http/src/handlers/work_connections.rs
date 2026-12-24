//! Browser-facing administration. No client-supplied actor, organization,
//! target endpoint or Test outcome crosses the private boundary.
use axum::{
    body::to_bytes,
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json,
};
use hive_application::command::work_connection::AdministerWorkConnections;
use hive_domain::port::work_connection::{Fact, Reference, TestOutcome, WorkReply, WorkRequest};
use rustycog::{
    command::{CommandContext, CommandError},
    http::{AppState, AuthPrincipal, RouteBuilder},
    permission::Permission,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use uuid::Uuid;

const BASE: &str = "/api/organizations/{organization_id}/work-connections";
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const MAX_SAFE_JS_INTEGER: u64 = (1_u64 << 53) - 1;
const MAX_SAFE_JS_CAS_VERSION: u64 = MAX_SAFE_JS_INTEGER - 1;
const MAX_SAFE_JS_SIGNED: i64 = (1_i64 << 53) - 1;

#[derive(Clone, Copy)]
enum Action {
    List,
    Get,
    Receipt,
    Issue,
    Withdraw,
    Create,
    Draft,
    Test,
    Finish,
    Enable,
    Suspend,
    Revoke,
    Rollback,
}

pub fn routes(builder: RouteBuilder) -> RouteBuilder {
    let mut builder = builder
        .route(
            BASE,
            get(dispatch)
                .layer(Extension(Action::List))
                .merge(post(dispatch).layer(Extension(Action::Create))),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "organization", "organization_id");
    for (path, action) in [
        ("/{connection_id}", Action::Get),
        ("/operations/{operation_id}", Action::Receipt),
        ("/references", Action::Issue),
        ("/references/{reference_id}/revoke", Action::Withdraw),
        ("/{connection_id}/revisions", Action::Draft),
        ("/{connection_id}/test", Action::Test),
        ("/{connection_id}/tests/{test_id}/finish", Action::Finish),
        ("/{connection_id}/enable", Action::Enable),
        ("/{connection_id}/suspend", Action::Suspend),
        ("/{connection_id}/revoke", Action::Revoke),
        ("/{connection_id}/rollback", Action::Rollback),
    ] {
        let method = match action {
            Action::Get | Action::Receipt => get(dispatch),
            _ => post(dispatch),
        };
        builder = builder
            .route(&format!("{BASE}{path}"), method.layer(Extension(action)))
            .authenticated()
            .with_permission_on_param(Permission::Admin, "organization", "organization_id");
    }
    builder
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    #[serde(rename = "organization_id")]
    organization: Uuid,
    #[serde(rename = "connection_id")]
    connection: Option<Uuid>,
    #[serde(rename = "operation_id")]
    operation: Option<Uuid>,
    #[serde(rename = "reference_id")]
    reference: Option<Uuid>,
    #[serde(rename = "test_id")]
    test: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    registration_id: Uuid,
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    label: String,
    configuration_version: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Issue {
    expires_at: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn object<T: DeserializeOwned>(body: &[u8]) -> Result<T, StatusCode> {
    if body.trim_ascii_start().first() != Some(&b'{') {
        return Err(BAD);
    }
    serde_json::from_slice(body).map_err(|_| BAD)
}

fn empty(body: &[u8]) -> Result<(), StatusCode> {
    if !body.is_empty() {
        object::<Empty>(body)?;
    }
    Ok(())
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str, StatusCode> {
    let mut values = headers.get_all(name).iter();
    let value = values.next().ok_or(BAD)?.to_str().map_err(|_| BAD)?;
    if values.next().is_some() {
        return Err(BAD);
    }
    Ok(value)
}

fn version(headers: &HeaderMap) -> Result<u64, StatusCode> {
    let raw = single(headers, "if-match")?
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or(BAD)?;
    let value = raw.parse::<u64>().map_err(|_| BAD)?;
    if value == 0 || value > MAX_SAFE_JS_CAS_VERSION || value.to_string() != raw {
        return Err(BAD);
    }
    Ok(value)
}

fn input(
    action: Action,
    scope: &Scope,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<WorkRequest, StatusCode> {
    if matches!(action, Action::List | Action::Get | Action::Receipt) {
        if !body.is_empty() {
            return Err(BAD);
        }
        return match action {
            Action::List => Ok(WorkRequest::List),
            Action::Receipt => Ok(WorkRequest::Receipt {
                operation_id: scope.operation.ok_or(BAD)?,
            }),
            _ => Ok(WorkRequest::Get {
                connection_id: scope.connection.ok_or(BAD)?,
            }),
        };
    }
    if !body.is_empty()
        && !single(headers, "content-type")?
            .split(';')
            .next()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(BAD);
    }
    let operation_id = Uuid::parse_str(single(headers, "idempotency-key")?).map_err(|_| BAD)?;
    if operation_id.is_nil() {
        return Err(BAD);
    }
    match action {
        Action::Create => {
            let Create {
                registration_id,
                label,
            } = object(body)?;
            Ok(WorkRequest::Create {
                operation_id,
                registration_id,
                label,
            })
        }
        Action::Issue => {
            let Issue { expires_at } = object(body)?;
            if expires_at <= 0 || expires_at > MAX_SAFE_JS_SIGNED {
                return Err(BAD);
            }
            Ok(WorkRequest::IssueReference {
                reference_id: operation_id,
                expires_at,
            })
        }
        Action::Withdraw => {
            empty(body)?;
            let reference_id = scope.reference.ok_or(BAD)?;
            if reference_id != operation_id {
                return Err(BAD);
            }
            Ok(WorkRequest::RevokeReference { reference_id })
        }
        _ => mutation(action, scope, operation_id, version(headers)?, body),
    }
}

fn mutation(
    action: Action,
    scope: &Scope,
    operation_id: Uuid,
    expected_version: u64,
    body: &[u8],
) -> Result<WorkRequest, StatusCode> {
    let connection_id = scope.connection.ok_or(BAD)?;
    let revision = || -> Result<u64, StatusCode> {
        let Revision { revision } = object(body)?;
        if revision == 0 || revision > MAX_SAFE_JS_INTEGER {
            return Err(BAD);
        }
        Ok(revision)
    };
    Ok(match action {
        Action::Draft => {
            let Draft {
                label,
                configuration_version,
            } = object(body)?;
            if configuration_version == 0 || configuration_version > MAX_SAFE_JS_INTEGER {
                return Err(BAD);
            }
            WorkRequest::Draft {
                operation_id,
                connection_id,
                expected_version,
                label,
                configuration_version,
            }
        }
        Action::Test => WorkRequest::Test {
            operation_id,
            connection_id,
            expected_version,
            revision: revision()?,
        },
        Action::Enable => WorkRequest::Enable {
            operation_id,
            connection_id,
            expected_version,
            revision: revision()?,
        },
        Action::Rollback => WorkRequest::Rollback {
            operation_id,
            connection_id,
            expected_version,
            revision: revision()?,
        },
        Action::Finish => {
            empty(body)?;
            WorkRequest::Finish {
                operation_id,
                connection_id,
                expected_version,
                test_id: scope.test.ok_or(BAD)?,
            }
        }
        Action::Suspend => {
            empty(body)?;
            WorkRequest::Suspend {
                operation_id,
                connection_id,
                expected_version,
            }
        }
        Action::Revoke => {
            empty(body)?;
            WorkRequest::Revoke {
                operation_id,
                connection_id,
                expected_version,
            }
        }
        _ => return Err(BAD),
    })
}

async fn dispatch(
    State(state): State<AppState>,
    Extension(action): Extension<Action>,
    Path(scope): Path<Scope>,
    actor: AuthPrincipal,
    request: Request,
) -> Result<Response, StatusCode> {
    let (parts, body) = request.into_parts();
    if parts.uri.query().is_some() {
        return Err(BAD);
    }
    let bytes = to_bytes(body, 4096).await.map_err(|_| BAD)?;
    let request = input(action, &scope, &parts.headers, &bytes)?;
    if !matches!(action, Action::List | Action::Get | Action::Receipt) {
        if let Some(resp) = crate::error::step_up_denial(
            &parts.headers,
            browser_session_proof::step_up::HighBlastRadiusAction::EnterpriseDirectoryMutation,
        ) {
            return Ok(resp);
        }
    }
    let command = AdministerWorkConnections::new(scope.organization, actor.principal, request);
    let result = state
        .command_service
        .execute_once(command, CommandContext::new())
        .await;
    if let Err(error) = &result {
        if let Some(response) = crate::organization_admission::command_refusal(error) {
            return Ok(response);
        }
    }
    let result = result.map_err(|error| match error {
        CommandError::Validation { .. } => BAD,
        CommandError::Authentication { .. } => StatusCode::FORBIDDEN,
        CommandError::Business { code, .. } if code == "work_connection_not_found" => {
            StatusCode::NOT_FOUND
        }
        CommandError::Business { code, .. } if code == "work_connection_conflict" => {
            StatusCode::CONFLICT
        }
        _ => StatusCode::SERVICE_UNAVAILABLE,
    })?;
    reply(action, &result)
}

fn json_numbers_are_js_safe(value: &Value) -> bool {
    match value {
        Value::Number(number) => number.as_u64().map_or_else(
            || {
                number.as_i64().is_some_and(|signed| {
                    (-MAX_SAFE_JS_SIGNED..=MAX_SAFE_JS_SIGNED).contains(&signed)
                })
            },
            |unsigned| unsigned <= MAX_SAFE_JS_INTEGER,
        ),
        Value::Array(items) => items.iter().all(json_numbers_are_js_safe),
        Value::Object(entries) => entries.values().all(json_numbers_are_js_safe),
        Value::Null | Value::Bool(_) | Value::String(_) => true,
    }
}

fn reply(action: Action, result: &WorkReply) -> Result<Response, StatusCode> {
    let status = match action {
        Action::Create | Action::Draft | Action::Rollback => StatusCode::CREATED,
        Action::Test => StatusCode::ACCEPTED,
        Action::Issue if matches!(result, WorkReply::Reference(Reference::Issued { .. })) => {
            StatusCode::CREATED
        }
        _ => StatusCode::OK,
    };
    let version = match result {
        WorkReply::Detail(detail) => Some(detail.version),
        WorkReply::Receipt(receipt) => Some(receipt.version),
        _ => None,
    };
    let payload = match (&action, result) {
        (Action::Finish, WorkReply::Receipt(receipt)) => {
            let Fact::TestFinished { outcome } = &receipt.fact else {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            };
            match outcome {
                TestOutcome::Passed => json!({"status":"verified"}),
                TestOutcome::Failed => json!({"status":"failed","reason":"verification_failed"}),
            }
        }
        _ => serde_json::to_value(result).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
    };
    if version.is_some_and(|v| v == 0 || v > MAX_SAFE_JS_INTEGER)
        || !json_numbers_are_js_safe(&payload)
    {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let mut response = (status, Json(payload)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(value) = version {
        let tag = HeaderValue::from_str(&format!("\"{value}\""))
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        response.headers_mut().insert(header::ETAG, tag);
    }
    Ok(response)
}

#[cfg(test)]
mod tests;
