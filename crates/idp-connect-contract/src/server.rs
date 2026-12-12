//! Axum 0.8 HMAC middleware and three POST handlers.
//!
//! HMAC `PATH` is the **full received path**, including `SERVICE_PREFIX`
//! (example: `/github-connect/v1/token`, not `/v1/token`). This middleware
//! reads [`axum::extract::OriginalUri`] so verification stays correct when the
//! router is nested under a prefix. Callers that do not nest may still apply
//! the layer: `OriginalUri` then equals the request path.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::{to_bytes, Body};
use axum::extract::{OriginalUri, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};

use crate::client::FederatedOAuthClient;
use crate::dto::{
    AuthorizeAuthenticationRequest, AuthorizeRequest, AuthorizeResponse,
    CompleteAuthorizationRequest, ProfileRequest, ProviderAuthentication, TokenRequest,
    AUTHORIZE_AUTHENTICATION_PATH, AUTHORIZE_PATH, COMPLETE_AUTHORIZATION_PATH, PROFILE_PATH,
    TOKEN_PATH,
};
use crate::hmac::{self, HmacKey, SIGNATURE_HEADER, TIMESTAMP_HEADER};

/// Combined state for HMAC + federated client handlers.
#[derive(Clone)]
pub struct ConnectState {
    /// Shared HMAC secret (never logged).
    pub hmac_key: HmacKey,
    /// Connector implementation.
    pub client: Arc<dyn FederatedOAuthClient>,
}

/// Router exposing `POST` `/v1/authorize`, `/v1/token`, `/v1/profile`.
///
/// Nest this under the service prefix (example: `/github-connect`). HMAC uses
/// the prefixed path via [`OriginalUri`].
pub fn router(state: ConnectState) -> Router {
    let hmac_key = state.hmac_key.clone();
    Router::new()
        .route(AUTHORIZE_PATH, post(handle_authorize))
        .route(TOKEN_PATH, post(handle_token))
        .route(PROFILE_PATH, post(handle_profile))
        .layer(middleware::from_fn_with_state(hmac_key, hmac_middleware))
        .with_state(state.client)
}

/// Router exposing only `POST` `/v2/authorize` and `/v2/complete`.
///
/// Nest this under the instance prefix. HMAC verifies the full [`OriginalUri`]
/// with this instance's key before JSON extraction or client calls. The v1
/// [`router`] remains separate; no legacy aliases or fallback are installed.
pub fn router_v2(state: ConnectState) -> Router {
    router_v2_with(state.hmac_key.clone(), state)
}

/// Owned v2 operations behind the shared HMAC and wire validation boundary.
#[async_trait]
pub trait V2Receiver: Send + Sync {
    /// # Errors
    /// Rejects requests that cannot be authorized by the configured instance.
    async fn authorize(
        &self,
        request: AuthorizeAuthenticationRequest,
    ) -> Result<AuthorizeResponse, crate::FederatedOAuthError>;

    /// # Errors
    /// Rejects unsuccessful or unavailable provider exchanges.
    async fn complete(
        &self,
        request: CompleteAuthorizationRequest,
    ) -> Result<ProviderAuthentication, crate::FederatedOAuthError>;
}

#[async_trait]
impl V2Receiver for ConnectState {
    async fn authorize(
        &self,
        request: AuthorizeAuthenticationRequest,
    ) -> Result<AuthorizeResponse, crate::FederatedOAuthError> {
        self.client.authorize_authentication(&request).await
    }

    async fn complete(
        &self,
        request: CompleteAuthorizationRequest,
    ) -> Result<ProviderAuthentication, crate::FederatedOAuthError> {
        self.client.complete_authorization(&request).await
    }
}

/// Install an instance-specific receiver without exposing the HMAC key to it.
pub fn router_v2_with(hmac_key: HmacKey, receiver: impl V2Receiver + 'static) -> Router {
    let receiver: Arc<dyn V2Receiver> = Arc::new(receiver);
    Router::new()
        .route(
            AUTHORIZE_AUTHENTICATION_PATH,
            post(handle_authorize_authentication),
        )
        .route(
            COMPLETE_AUTHORIZATION_PATH,
            post(handle_complete_authorization),
        )
        .route_layer(middleware::from_fn_with_state(hmac_key, hmac_middleware))
        .with_state(receiver)
}

/// Verifies `IdP` Connect HMAC, then forwards the (re-assembled) request.
///
/// Missing headers, a stale timestamp, a bad signature, or a non-UTF-8 body
/// all become `401`. Secrets, codes, and tokens are not logged.
///
/// # Errors
///
/// Returns [`StatusCode::UNAUTHORIZED`] when HMAC verification fails, or
/// [`StatusCode::PAYLOAD_TOO_LARGE`] when the body exceeds the buffer limit.
pub async fn hmac_middleware(
    State(key): State<HmacKey>,
    OriginalUri(uri): OriginalUri,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let method = request.method().as_str().to_owned();
    let path = uri.path().to_owned();
    let timestamp = parse_timestamp_header(request.headers())?;
    let signature = header_str(request.headers(), SIGNATURE_HEADER)?.to_owned();
    let now = hmac::unix_timestamp_secs().map_err(|_| StatusCode::UNAUTHORIZED)?;

    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 64 * 1024)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let body_str = std::str::from_utf8(&bytes).map_err(|_| StatusCode::UNAUTHORIZED)?;

    hmac::verify(
        key.as_bytes(),
        &method,
        &path,
        timestamp,
        body_str,
        &signature,
        now,
    )
    .map_err(|_| StatusCode::UNAUTHORIZED)?;

    let request = Request::from_parts(parts, Body::from(bytes));
    Ok(next.run(request).await)
}

fn header_str<'a>(
    headers: &'a axum::http::HeaderMap,
    name: &'static str,
) -> Result<&'a str, StatusCode> {
    headers
        .get(name)
        .ok_or(StatusCode::UNAUTHORIZED)?
        .to_str()
        .map_err(|_| StatusCode::UNAUTHORIZED)
}

fn parse_timestamp_header(headers: &axum::http::HeaderMap) -> Result<i64, StatusCode> {
    header_str(headers, TIMESTAMP_HEADER)?
        .parse()
        .map_err(|_| StatusCode::UNAUTHORIZED)
}

fn json_or_bad_gateway<T: serde::Serialize>(
    result: Result<T, crate::FederatedOAuthError>,
) -> Response {
    result.map_or_else(
        |_| StatusCode::BAD_GATEWAY.into_response(),
        |body| (StatusCode::OK, Json(body)).into_response(),
    )
}

async fn handle_authorize_authentication(
    State(receiver): State<Arc<dyn V2Receiver>>,
    Json(req): Json<AuthorizeAuthenticationRequest>,
) -> impl IntoResponse {
    if !req.valid_context() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    json_or_bad_gateway(receiver.authorize(req).await)
}

async fn handle_complete_authorization(
    State(receiver): State<Arc<dyn V2Receiver>>,
    Json(req): Json<CompleteAuthorizationRequest>,
) -> impl IntoResponse {
    if !req.valid_context() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    json_or_bad_gateway(receiver.complete(req).await)
}

async fn handle_authorize(
    State(client): State<Arc<dyn FederatedOAuthClient>>,
    Json(req): Json<AuthorizeRequest>,
) -> impl IntoResponse {
    let Ok(challenge) = req.pkce_challenge() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    json_or_bad_gateway(
        client
            .authorize_with_pkce(&req.redirect_uri, &req.state, challenge)
            .await,
    )
}

async fn handle_token(
    State(client): State<Arc<dyn FederatedOAuthClient>>,
    Json(req): Json<TokenRequest>,
) -> impl IntoResponse {
    if req
        .code_verifier
        .as_deref()
        .is_some_and(|verifier| !crate::dto::valid_pkce_verifier(verifier))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    json_or_bad_gateway(
        client
            .exchange_code_with_pkce(&req.code, &req.redirect_uri, req.code_verifier.as_deref())
            .await,
    )
}

async fn handle_profile(
    State(client): State<Arc<dyn FederatedOAuthClient>>,
    Json(req): Json<ProfileRequest>,
) -> impl IntoResponse {
    json_or_bad_gateway(client.user_profile(&req.access_token).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{AuthorizeResponse, ProviderTokens, ProviderUserProfile};
    use crate::error::FederatedOAuthError;
    use crate::hmac::{sign, unix_timestamp_secs};
    use async_trait::async_trait;
    use axum::http::StatusCode;
    use axum_test::TestServer;

    struct StubClient;

    #[async_trait]
    impl FederatedOAuthClient for StubClient {
        async fn authorize(
            &self,
            _redirect_uri: &str,
            _state: &str,
        ) -> Result<AuthorizeResponse, FederatedOAuthError> {
            Ok(AuthorizeResponse {
                authorization_url: "https://idp.example/authorize".into(),
                scope: "read:user".into(),
            })
        }

        async fn exchange_code(
            &self,
            _code: &str,
            _redirect_uri: &str,
        ) -> Result<ProviderTokens, FederatedOAuthError> {
            Ok(ProviderTokens {
                access_token: "tok".into(),
                refresh_token: None,
                expires_in: Some(3600),
            })
        }

        async fn user_profile(
            &self,
            _access_token: &str,
        ) -> Result<ProviderUserProfile, FederatedOAuthError> {
            Ok(ProviderUserProfile {
                id: "42".into(),
                username: "alice".into(),
                email: None,
                avatar_url: None,
                email_verified: false,
            })
        }
    }

    fn signed_server() -> (TestServer, HmacKey) {
        let key = HmacKey::new(b"server-test-secret");
        let inner = router(ConnectState {
            hmac_key: key.clone(),
            client: Arc::new(StubClient),
        });
        let app = Router::new().nest("/github-connect", inner);
        let server = TestServer::new(app).expect("test server");
        (server, key)
    }

    fn post_signed(
        server: &TestServer,
        key: &HmacKey,
        path: &str,
        hmac_path: &str,
        body: &str,
    ) -> axum_test::TestRequest {
        let now = unix_timestamp_secs().expect("clock");
        let sig = sign(key.as_bytes(), "POST", hmac_path, now, body).expect("sign");
        server
            .post(path)
            .add_header(TIMESTAMP_HEADER, now.to_string())
            .add_header(SIGNATURE_HEADER, sig)
            .content_type("application/json")
            .bytes(axum::body::Bytes::from(body.to_owned()))
    }

    #[tokio::test]
    async fn nested_router_verifies_hmac_against_prefixed_path() {
        let (server, key) = signed_server();
        let body = r#"{"code":"x","redirect_uri":"https://app.example/cb"}"#;

        let ok = post_signed(
            &server,
            &key,
            "/github-connect/v1/token",
            "/github-connect/v1/token",
            body,
        )
        .await;
        ok.assert_status_ok();
        let tokens: ProviderTokens = ok.json();
        assert_eq!(tokens.access_token, "tok");

        let bare = post_signed(&server, &key, "/github-connect/v1/token", "/v1/token", body).await;
        bare.assert_status(StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn missing_hmac_headers_are_unauthorized() {
        let (server, _key) = signed_server();
        let response = server
            .post("/github-connect/v1/token")
            .content_type("application/json")
            .bytes(axum::body::Bytes::from_static(
                br#"{"code":"x","redirect_uri":"https://app.example/cb"}"#,
            ))
            .await;
        response.assert_status(StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn old_receiver_adapter_cannot_ignore_requested_pkce() {
        let (server, key) = signed_server();
        let challenge = "a".repeat(43);
        let authorize = format!(
            r#"{{"redirect_uri":"https://app.example/cb","state":"opaque","code_challenge":"{challenge}","code_challenge_method":"S256"}}"#
        );
        post_signed(
            &server,
            &key,
            "/github-connect/v1/authorize",
            "/github-connect/v1/authorize",
            &authorize,
        )
        .await
        .assert_status(StatusCode::BAD_GATEWAY);
        let token = format!(
            r#"{{"code":"opaque","redirect_uri":"https://app.example/cb","code_verifier":"{challenge}"}}"#
        );
        post_signed(
            &server,
            &key,
            "/github-connect/v1/token",
            "/github-connect/v1/token",
            &token,
        )
        .await
        .assert_status(StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn malformed_pkce_wire_is_rejected_before_adapter() {
        let (server, key) = signed_server();
        let challenge = "a".repeat(43);
        for extras in [
            format!(r#", "code_challenge":"{challenge}""#),
            format!(r#", "code_challenge":"{challenge}","code_challenge_method":"plain""#),
            r#", "code_challenge_method":"S256""#.to_string(),
        ] {
            let authorize =
                format!(r#"{{"redirect_uri":"https://app.example/cb","state":"opaque"{extras}}}"#);
            post_signed(
                &server,
                &key,
                "/github-connect/v1/authorize",
                "/github-connect/v1/authorize",
                &authorize,
            )
            .await
            .assert_status(StatusCode::BAD_REQUEST);
        }
        let token =
            r#"{"code":"opaque","redirect_uri":"https://app.example/cb","code_verifier":"short"}"#;
        post_signed(
            &server,
            &key,
            "/github-connect/v1/token",
            "/github-connect/v1/token",
            token,
        )
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    }
}
