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
    token: Option<String>,
    authority: Arc<dyn ResetDeliveryAuthority>,
}

impl ResetDeliveryCapability {
    /// Construct a reset-delivery capability authorized exclusively by verified mTLS peer SAN.
    #[must_use]
    pub fn new_mtls_only(authority: Arc<dyn ResetDeliveryAuthority>) -> Self {
        Self {
            token: None,
            authority,
        }
    }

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
        Ok(Self {
            token: Some(token),
            authority,
        })
    }

    fn authorize(&self, headers: &HeaderMap, mtls_admitted: bool) -> bool {
        if mtls_admitted {
            return true;
        }
        let Some(expected) = self.token.as_deref() else {
            return false;
        };
        let mut values = headers.get_all(RESET_DELIVERY_TOKEN_HEADER).iter();
        let Some(first) = values.next() else {
            return false;
        };
        if values.next().is_some() {
            return false;
        }
        constant_time_token_eq(first.as_bytes(), expected.as_bytes())
    }
}

pub async fn claim(
    Extension(capability): Extension<Option<Arc<ResetDeliveryCapability>>>,
    admitted: Option<Extension<crate::MtlsAdmitted>>,
    headers: HeaderMap,
    request: Result<Json<ResetDeliveryClaim>, JsonRejection>,
) -> Result<Json<ResetDeliveryGrant>, StatusCode> {
    let capability = capability
        .filter(|cap| cap.authorize(&headers, admitted.is_some()))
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
    admitted: Option<Extension<crate::MtlsAdmitted>>,
    headers: HeaderMap,
    request: Result<Json<ResetDeliveryCompletion>, JsonRejection>,
) -> Result<Json<ResetDeliveryResult>, StatusCode> {
    let capability = capability
        .filter(|cap| cap.authorize(&headers, admitted.is_some()))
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        body::Body,
        http::{header::CONTENT_TYPE, Request, StatusCode},
        routing::post,
        Extension, Router,
    };
    use iam_domain::{
        entity::events::reset_delivery::{
            ResetDeliveryOutcome, RESET_DELIVERY_CLAIM_PATH, RESET_DELIVERY_COMPLETE_PATH,
            RESET_DELIVERY_TOKEN_HEADER,
        },
        error::DomainError,
        port::ResetDeliveryAuthority,
    };
    use serde_json::{json, Value};
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::{claim, complete, ResetDeliveryCapability};

    const FIXTURE_TOKEN: &str = "isolated-reset-delivery-capability-for-tests";

    struct UnavailableAuthority;

    #[async_trait::async_trait]
    impl ResetDeliveryAuthority for UnavailableAuthority {
        async fn claim(&self, _: Uuid, _: Uuid) -> Result<bool, DomainError> {
            Err(DomainError::RepositoryError("fixture unavailable".into()))
        }

        async fn complete(
            &self,
            _: Uuid,
            _: Uuid,
            _: ResetDeliveryOutcome,
        ) -> Result<bool, DomainError> {
            Err(DomainError::RepositoryError("fixture unavailable".into()))
        }
    }

    #[test]
    fn capability_cannot_be_weak_or_shared_with_another_internal_api() {
        let authority = Arc::new(UnavailableAuthority);
        for (token, broad, checkpoint) in [
            ("too-short", "", None),
            (FIXTURE_TOKEN, FIXTURE_TOKEN, None),
            (FIXTURE_TOKEN, "", Some(FIXTURE_TOKEN)),
        ] {
            assert!(ResetDeliveryCapability::new(
                token.to_owned(),
                broad,
                checkpoint,
                authority.clone()
            )
            .is_err());
        }
    }

    async fn request(app: &Router, path: &str, token: &str, body: &Value) -> StatusCode {
        app.clone()
            .oneshot(
                Request::post(path)
                    .header(CONTENT_TYPE, "application/json")
                    .header(RESET_DELIVERY_TOKEN_HEADER, token)
                    .body(Body::from(body.to_string()))
                    .expect("fixture request"),
            )
            .await
            .expect("fixture router")
            .status()
    }

    #[tokio::test]
    async fn neither_endpoint_confuses_refusal_or_writer_failure_with_success() {
        let capability = ResetDeliveryCapability::new(
            FIXTURE_TOKEN.to_owned(),
            "",
            None,
            Arc::new(UnavailableAuthority),
        )
        .expect("valid fixture capability");
        let app = Router::new()
            .route(RESET_DELIVERY_CLAIM_PATH, post(claim))
            .route(RESET_DELIVERY_COMPLETE_PATH, post(complete))
            .layer(Extension(Some(Arc::new(capability))));
        let event_id = Uuid::new_v4();
        let attempt_id = Uuid::new_v4();
        for (path, valid_body) in [
            (
                RESET_DELIVERY_CLAIM_PATH,
                json!({ "event_id": event_id, "attempt_id": attempt_id }),
            ),
            (
                RESET_DELIVERY_COMPLETE_PATH,
                json!({ "event_id": event_id, "attempt_id": attempt_id, "outcome": "unknown" }),
            ),
        ] {
            assert_eq!(
                request(&app, path, "wrong-credential", &json!({})).await,
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                request(&app, path, FIXTURE_TOKEN, &json!({})).await,
                StatusCode::BAD_REQUEST
            );
            assert_eq!(
                request(&app, path, FIXTURE_TOKEN, &valid_body).await,
                StatusCode::SERVICE_UNAVAILABLE
            );
            let dup = Request::post(path)
                .header(CONTENT_TYPE, "application/json")
                .header(RESET_DELIVERY_TOKEN_HEADER, FIXTURE_TOKEN)
                .header(RESET_DELIVERY_TOKEN_HEADER, FIXTURE_TOKEN)
                .body(Body::from(valid_body.to_string()))
                .expect("duplicate header request");
            assert_eq!(
                app.clone().oneshot(dup).await.expect("router").status(),
                StatusCode::FORBIDDEN
            );
        }
    }

    #[test]
    fn mtls_only_capability_requires_admitted_marker() {
        let cap = ResetDeliveryCapability::new_mtls_only(Arc::new(UnavailableAuthority));
        let headers = super::HeaderMap::new();
        assert!(!cap.authorize(&headers, false));
        assert!(cap.authorize(&headers, true));
    }
}
