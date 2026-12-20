//! Private listener for Hive. Certificate material is supplied exclusively by
//! the TLS listener, never by forwarded request headers.

use axum::{
    body::to_bytes,
    extract::{Request, State},
    http::{header, StatusCode},
    middleware,
    routing::post,
    Json, Router,
};
use rustycog::http::PeerClientCertificate;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use work_connect_application::command::DirectoryControl;
use work_connect_domain::{
    digest, is_digest,
    provisioning::{administration::Reply, Reason},
};

const TOKEN: &str = "x-work-directory-control";

#[cfg(test)]
mod tests;

/// Hashes only. The client certificate must also verify against the private CA.
pub struct Peer {
    leaf: [u8; 32],
    verifier: String,
}

impl Peer {
    /// Reject missing pins and malformed workload credentials.
    #[must_use]
    pub fn new(leaf: [u8; 32], token: &str) -> Option<Self> {
        (leaf != [0; 32] && is_digest(token)).then(|| Self {
            leaf,
            verifier: digest(token),
        })
    }

    fn accepts(&self, request: &Request) -> bool {
        let headers = request.headers();
        let Some(cert) = request.extensions().get::<PeerClientCertificate>() else {
            return false;
        };
        if cert.der.is_empty()
            || cert.der.len() > 16384
            || headers.contains_key(header::COOKIE)
            || headers.contains_key(header::AUTHORIZATION)
            || headers.contains_key(header::ORIGIN)
            || headers.get_all(TOKEN).iter().count() != 1
        {
            return false;
        }
        let Some(token) = headers
            .get(TOKEN)
            .and_then(|v| v.to_str().ok())
            .filter(|v| is_digest(v))
        else {
            return false;
        };
        let pin: [u8; 32] = Sha256::digest(&cert.der).into();
        bool::from(self.leaf.ct_eq(&pin) & self.verifier.as_bytes().ct_eq(digest(token).as_bytes()))
    }
}

/// Private route registered on the standalone listener only.
pub fn router(control: DirectoryControl, peer: Arc<Peer>) -> Router {
    Router::new()
        .route("/internal/directory/v1/control", post(dispatch))
        .layer(middleware::from_fn(super::private_response))
        .with_state((control, peer))
}

async fn dispatch(
    State((control, peer)): State<(DirectoryControl, Arc<Peer>)>,
    request: Request,
) -> Result<Json<Reply>, StatusCode> {
    if !peer.accepts(&request) {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.uri().query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let data = tokio::time::timeout(Duration::from_secs(3), to_bytes(request.into_body(), 4096))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let input = serde_json::from_slice(&data).map_err(|_| StatusCode::BAD_REQUEST)?;
    control
        .execute(input)
        .await
        .map(Json)
        .map_err(|error| match error {
            Reason::Denied => StatusCode::FORBIDDEN,
            Reason::Invalid(_) => StatusCode::BAD_REQUEST,
            Reason::Conflict | Reason::Stale => StatusCode::CONFLICT,
            Reason::Unavailable | Reason::Incomplete(_) => StatusCode::SERVICE_UNAVAILABLE,
        })
}
