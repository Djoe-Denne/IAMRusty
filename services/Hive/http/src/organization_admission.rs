//! Inner route layer: `RustyCog` authenticates and checks the named organization first.

use axum::{
    extract::{Path, Request},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::MethodRouter,
    Json,
};
use hive_application::{
    organization_admission::{Operation, Refusal, SharedBudget},
    ApiErrorResponse, ApplicationError,
};
use rustycog::{command::CommandError, http::AuthPrincipal};
use serde::Deserialize;
use uuid::Uuid;

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
struct Parent {
    organization_id: Uuid,
}

/// Mount inside the permission layer, never on a collection or token-only route.
pub fn scoped<S: Clone + Send + Sync + 'static>(route: MethodRouter<S>) -> MethodRouter<S> {
    route.route_layer(middleware::from_fn(admit))
}

async fn admit(
    _: AuthPrincipal,
    Path(parent): Path<Parent>,
    request: Request,
    next: Next,
) -> Response {
    let Some(budget) = request.extensions().get::<SharedBudget>().cloned() else {
        return refusal(Refusal::Unavailable);
    };
    let operation = if request.method() == Method::GET || request.method() == Method::HEAD {
        Operation::Read
    } else {
        Operation::Write
    };
    match budget.charge(parent.organization_id, operation).await {
        Ok(()) => next.run(request).await,
        Err(error) => refusal(error),
    }
}

pub fn command_refusal(error: &CommandError) -> Option<Response> {
    Refusal::from_command(error).map(refusal)
}

pub fn refusal(error: Refusal) -> Response {
    let status = match error {
        Refusal::Exhausted(_) => StatusCode::TOO_MANY_REQUESTS,
        Refusal::Missing => StatusCode::NOT_FOUND,
        Refusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    };
    let body = ApiErrorResponse::from(ApplicationError::OrganizationAdmission(error));
    let mut response = (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response();
    if let Refusal::Exhausted(n) = error {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(n.clamp(1, 60)));
    }
    response
}
