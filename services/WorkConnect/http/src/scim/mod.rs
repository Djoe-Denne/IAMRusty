//! Private, workload-only SCIM routes. A validated secret selects the full binding.
mod wire;

use axum::{
    body::to_bytes,
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rustycog::command::{CommandContext, GenericCommandService};
use serde_json::json;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use uuid::Uuid;
use work_connect_application::command::ScimCommand;
use work_connect_domain::{
    digest, is_digest,
    provisioning::{
        scim::{Edit, Kind, Problem, Reply, Request as Operation, Write},
        Binding, DirectoryRevision,
    },
};

const CONTENT: &str = "application/scim+json";
const PREFIX: &str = "/work-connect/scim/v2";

/// Runtime binding with a digest of a dedicated random workload secret.
pub struct Registration {
    binding: Binding,
    verifier: String,
}

impl Registration {
    /// Accept only canonical encodings of a 256-bit credential.
    #[must_use]
    pub fn new(binding: Binding, token: &str) -> Option<Self> {
        is_digest(token).then(|| Self {
            binding,
            verifier: digest(token),
        })
    }
}

struct Service {
    commands: Arc<GenericCommandService>,
    origin: String,
    registrations: Vec<Registration>,
}

/// Build only the private provisioning routes for the configured sources.
pub fn router(
    commands: Arc<GenericCommandService>,
    origin: String,
    registrations: Vec<Registration>,
) -> Router {
    if registrations.is_empty() {
        return Router::new();
    }
    Router::new()
        .route("/scim/v2/{collection}", post(create))
        .route(
            "/scim/v2/{collection}/{id}",
            get(item).put(item).patch(item).delete(item),
        )
        .layer(middleware::from_fn(super::private_response))
        .with_state(Arc::new(Service {
            commands,
            origin,
            registrations,
        }))
}

async fn create(
    State(service): State<Arc<Service>>,
    Path(collection): Path<String>,
    request: Request,
) -> Response {
    service
        .serve(&collection, None, request)
        .await
        .unwrap_or_else(error)
}

async fn item(
    State(service): State<Arc<Service>>,
    Path((collection, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    service
        .serve(&collection, Some(&id), request)
        .await
        .unwrap_or_else(error)
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

impl Service {
    fn authorize(&self, headers: &HeaderMap) -> Result<Binding, Problem> {
        if headers.contains_key(header::COOKIE) || headers.contains_key(header::ORIGIN) {
            return Err(Problem::Denied);
        }
        let token = single(headers, "authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|v| is_digest(v))
            .ok_or(Problem::Denied)?;
        let verifier = digest(token);
        let mut selected = None;
        for registration in &self.registrations {
            if bool::from(registration.verifier.as_bytes().ct_eq(verifier.as_bytes())) {
                if selected.is_some() {
                    return Err(Problem::Denied);
                }
                selected = Some(registration.binding);
            }
        }
        selected.ok_or(Problem::Denied)
    }

    async fn serve(
        &self,
        collection: &str,
        id: Option<&str>,
        request: Request,
    ) -> Result<Response, Problem> {
        let binding = self.authorize(request.headers())?;
        if request.uri().query().is_some() {
            return Err(Problem::Invalid);
        }
        let kind = match collection {
            "Users" => Kind::User,
            "Groups" => Kind::Group,
            _ => return Err(Problem::Missing),
        };
        let operation = parse(binding, kind, id, request).await?;
        let reply = self
            .commands
            .execute_once(ScimCommand::new(binding, operation), CommandContext::new())
            .await
            .map_err(|_| Problem::Unavailable)??;
        self.respond(binding, collection, reply)
    }

    fn respond(
        &self,
        binding: Binding,
        collection: &str,
        reply: Reply,
    ) -> Result<Response, Problem> {
        let Some(record) = reply.record else {
            return Ok(StatusCode::NO_CONTENT.into_response());
        };
        let status = if reply.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        };
        let location = format!("{}{PREFIX}/{collection}/{}", self.origin, reply.id);
        let etag = version(binding, reply.id, reply.revision);
        let value = wire::resource(reply.id, record, &location, &etag);
        let mut response = (status, Json(value)).into_response();
        for (name, value) in [
            (header::LOCATION, location.as_str()),
            (header::ETAG, etag.as_str()),
            (header::CONTENT_TYPE, CONTENT),
        ] {
            response.headers_mut().insert(
                name,
                HeaderValue::from_str(value).map_err(|_| Problem::Unavailable)?,
            );
        }
        Ok(response)
    }
}

fn version(binding: Binding, id: Uuid, revision: DirectoryRevision) -> String {
    format!("W/\"{}-{id}-{}\"", binding.epoch.0, revision.0)
}

fn precondition(
    headers: &HeaderMap,
    binding: Binding,
    id: Uuid,
) -> Result<DirectoryRevision, Problem> {
    let etag = single(headers, "if-match").ok_or(Problem::Stale)?;
    let revision = etag
        .strip_suffix('"')
        .and_then(|s| s.rsplit_once('-'))
        .and_then(|(_, n)| n.parse().ok())
        .map(DirectoryRevision)
        .ok_or(Problem::Stale)?;
    if version(binding, id, revision) != etag {
        return Err(Problem::Stale);
    }
    Ok(revision)
}

async fn parse(
    binding: Binding,
    kind: Kind,
    id: Option<&str>,
    request: Request,
) -> Result<Operation, Problem> {
    let (parts, body) = request.into_parts();
    let id = id.map(wire::uuid).transpose()?;
    if parts.method == Method::GET {
        return Ok(Operation::Read(kind, id.ok_or(Problem::Invalid)?));
    }
    if parts.method != Method::DELETE
        && !single(&parts.headers, "content-type")
            .and_then(|v| v.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(CONTENT))
    {
        return Err(Problem::Invalid);
    }
    let operation = wire::uuid(single(&parts.headers, "idempotency-key").ok_or(Problem::Invalid)?)?;
    let bytes = to_bytes(body, 64 * 1024)
        .await
        .map_err(|_| Problem::Invalid)?;
    let change = if let Some(id) = id {
        let expected = precondition(&parts.headers, binding, id)?;
        let edit = match parts.method {
            Method::PUT => Edit::Replace(wire::record(kind, &bytes)?),
            Method::PATCH => Edit::Patch(wire::changes(&bytes)?),
            Method::DELETE if bytes.is_empty() => Edit::Delete,
            _ => return Err(Problem::Invalid),
        };
        Write::Modify {
            kind,
            id,
            expected,
            edit,
        }
    } else {
        if parts.headers.contains_key(header::IF_MATCH) {
            return Err(Problem::Invalid);
        }
        Write::Create(wire::record(kind, &bytes)?)
    };
    Ok(Operation::Write(operation, change))
}

fn error(problem: Problem) -> Response {
    let status = match problem {
        Problem::Denied => StatusCode::UNAUTHORIZED,
        Problem::Missing => StatusCode::NOT_FOUND,
        Problem::Invalid => StatusCode::BAD_REQUEST,
        Problem::Conflict => StatusCode::CONFLICT,
        Problem::Stale => StatusCode::PRECONDITION_FAILED,
        Problem::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    };
    let value =
        json!({"schemas":["urn:ietf:params:scim:api:messages:2.0:Error"],"status":status.as_str()});
    let mut response = (status, Json(value)).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(CONTENT));
    if status == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}
