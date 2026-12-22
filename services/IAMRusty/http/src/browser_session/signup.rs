//! Email registration adapter: pending proof only, never authenticated output.
use super::{
    browser_body, cookies, invalid_request, object_body, request_proof, unavailable,
    BrowserHttpContext, BrowserOperation, BrowserRejection, ReferenceKind,
};
use axum::{
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignupBody {
    email: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UsernameBody {
    username: String,
}

pub(super) async fn start(
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let context = context.as_ref().ok_or_else(unavailable)?;
    let source = context.source(&request)?;
    let (headers, bytes) = browser_body(request).await?;
    let body: SignupBody = object_body(&bytes)?;
    crate::validation::validate_email_format(&body.email).map_err(|_| invalid_request())?;
    crate::validation::validate_strong_password(&body.password).map_err(|_| invalid_request())?;
    let (reference, proof) = request_proof(&headers, BrowserOperation::Signup)?;
    let limiter_email = body.email.clone();
    context
        .service
        .signup(&reference, proof, body.email, body.password, || async {
            context
                .limiter
                .admit_browser_password(source, &limiter_email)
                .await
                .map_err(super::guard::admission_error)
        })
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"state":"username_required"})),
    )
        .into_response())
}

pub(super) async fn complete(
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let context = context.as_ref().ok_or_else(unavailable)?;
    let (headers, bytes) = browser_body(request).await?;
    let body: UsernameBody = object_body(&bytes)?;
    let (reference, proof) = request_proof(&headers, BrowserOperation::SignupComplete)?;
    context
        .service
        .complete_signup(&reference, proof, body.username)
        .await?;
    let mut response = (
        StatusCode::ACCEPTED,
        Json(json!({"state":"verification_required"})),
    )
        .into_response();
    cookies::set(&mut response, ReferenceKind::Pending, "", 0)?;
    Ok(response)
}
