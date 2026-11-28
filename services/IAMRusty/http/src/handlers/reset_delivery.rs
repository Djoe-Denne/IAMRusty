//! Dedicated, event-ID-only reset delivery capability.

use std::{sync::Arc, time::Duration};

use axum::{
    extract::{rejection::JsonRejection, Extension},
    http::{HeaderMap, StatusCode},
    Json,
};
use iam_domain::{
    entity::events::reset_delivery::{
        ResetDeliveryClaim, ResetDeliveryCompletion, ResetDeliveryGrant, ResetDeliveryResult,
        RESET_DELIVERY_TOKEN_HEADER,
    },
    port::ResetDeliveryAuthority,
};

use crate::rate_limit::constant_time_token_eq;

pub struct ResetDeliveryCapability {
    token: String,
    authority: Arc<dyn ResetDeliveryAuthority>,
}

impl ResetDeliveryCapability {
    /// # Errors
    ///
    /// Rejects invalid tokens or reuse of a broader/different capability.
    pub fn new(
        token: String,
        broad_token: &str,
        checkpoint_token: Option<&str>,
        authority: Arc<dyn ResetDeliveryAuthority>,
    ) -> Result<Self, &'static str> {
        if token.len() < 32 || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err("reset delivery capability requires at least 32 visible ASCII bytes");
        }
        if token == broad_token || checkpoint_token == Some(token.as_str()) {
            return Err("reset delivery capability must be dedicated");
        }
        Ok(Self { token, authority })
    }

    fn authorize(&self, headers: &HeaderMap) -> bool {
        let presented = headers
            .get(RESET_DELIVERY_TOKEN_HEADER)
            .map_or(&[][..], |value| value.as_bytes());
        constant_time_token_eq(presented, self.token.as_bytes())
    }
}

pub async fn claim(
    Extension(capability): Extension<Option<Arc<ResetDeliveryCapability>>>,
    headers: HeaderMap,
    request: Result<Json<ResetDeliveryClaim>, JsonRejection>,
) -> Result<Json<ResetDeliveryGrant>, StatusCode> {
    let capability = capability
        .filter(|cap| cap.authorize(&headers))
        .ok_or(StatusCode::FORBIDDEN)?;
    let Json(request) = request.map_err(|_| StatusCode::BAD_REQUEST)?;
    let granted = tokio::time::timeout(
        Duration::from_secs(3),
        capability
            .authority
            .claim(request.event_id, request.attempt_id),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(ResetDeliveryGrant { granted }))
}

pub async fn complete(
    Extension(capability): Extension<Option<Arc<ResetDeliveryCapability>>>,
    headers: HeaderMap,
    request: Result<Json<ResetDeliveryCompletion>, JsonRejection>,
) -> Result<Json<ResetDeliveryResult>, StatusCode> {
    let capability = capability
        .filter(|cap| cap.authorize(&headers))
        .ok_or(StatusCode::FORBIDDEN)?;
    let Json(request) = request.map_err(|_| StatusCode::BAD_REQUEST)?;
    let retry = tokio::time::timeout(
        Duration::from_secs(3),
        capability
            .authority
            .complete(request.event_id, request.attempt_id, request.outcome),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(ResetDeliveryResult { retry }))
}
