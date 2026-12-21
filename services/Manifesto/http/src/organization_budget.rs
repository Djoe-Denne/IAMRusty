//! Guard a project after its `RustyCog` permission check. The writer resolves
//! ownership; neither a nested ID nor a request-supplied organization is used.

use axum::{
    extract::{Path, Request},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::MethodRouter,
    Json,
};
use manifesto_application::organization_budget::{Operation, Refusal, Scope, SharedBudget};
use rustycog::http::{AuthUser, OptionalAuthPrincipal};
use serde::Deserialize;
use uuid::Uuid;

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
struct Parent {
    project_id: Uuid,
}

pub fn scoped<S: Clone + Send + Sync + 'static>(route: MethodRouter<S>) -> MethodRouter<S> {
    route.route_layer(middleware::from_fn(required))
}

pub fn optional_read<S: Clone + Send + Sync + 'static>(route: MethodRouter<S>) -> MethodRouter<S> {
    route.route_layer(middleware::from_fn(optional))
}

async fn required(
    _: AuthUser,
    Path(parent): Path<Parent>,
    request: Request,
    next: Next,
) -> Response {
    charge(parent, request, next).await
}

async fn optional(
    caller: OptionalAuthPrincipal,
    Path(parent): Path<Parent>,
    request: Request,
    next: Next,
) -> Response {
    if caller.principal.is_none() {
        return next.run(request).await;
    }
    charge(parent, request, next).await
}

async fn charge(parent: Parent, request: Request, next: Next) -> Response {
    let Some(budget) = request.extensions().get::<SharedBudget>().cloned() else {
        return refusal(Refusal::Unavailable);
    };
    let operation = if request.method() == Method::GET || request.method() == Method::HEAD {
        Operation::Read
    } else {
        Operation::Write
    };
    match budget
        .charge(Scope::Project(parent.project_id), operation)
        .await
    {
        Ok(()) => next.run(request).await,
        Err(error) => refusal(error),
    }
}

pub fn refusal(error: Refusal) -> Response {
    let status = match error {
        Refusal::Exhausted(_) => StatusCode::TOO_MANY_REQUESTS,
        Refusal::Missing => StatusCode::NOT_FOUND,
        Refusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    };
    let body = Json(serde_json::json!({"error": error.to_string()}));
    let mut response = (status, [(header::CACHE_CONTROL, "no-store")], body).into_response();
    if let Refusal::Exhausted(n) = error {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(n.clamp(1, 60)));
    }
    response
}
