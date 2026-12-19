//! Standalone-only RPC; TLS peer and action credential are both mandatory.

use axum::{
    extract::{DefaultBodyLimit, Extension, FromRequest, Request},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iam_configuration::AppConfig;
use iam_domain::port::directory_enrollment::{CloseS01, CloseS01Error, DirectoryEnrollmentFence};
use rustycog::http::PeerClientCertificate;
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, sync::Arc, time::Duration};
use x509_parser::extensions::GeneralName;

use crate::rate_limit::constant_time_token_eq;

const TOKEN_HEADER: &str = "x-iam-directory-enrollment-token";
const CLOSE_PATH: &str = "/internal/directory-enrollment/v1/close-s01";
const MAX_BODY: usize = 512;
const BODY_TIMEOUT: Duration = Duration::from_secs(2);

pub struct DirectoryEnrollment {
    pub(crate) fence: Arc<dyn DirectoryEnrollmentFence>,
    peer: Option<Arc<EnrollmentPeer>>,
}

struct EnrollmentPeer {
    san: String,
    leaf_sha256: [u8; 32],
    token: String,
    fence: Arc<dyn DirectoryEnrollmentFence>,
}

impl DirectoryEnrollment {
    pub(crate) fn new(
        config: &AppConfig,
        fence: Arc<dyn DirectoryEnrollmentFence>,
    ) -> Result<Self, &'static str> {
        let peer = config
            .directory_enrollment
            .http
            .as_ref()
            .map(|http| {
                let san = &http.hive_client_san;
                if !config.server.tls_enabled
                    || config.server.tls_client_ca_path.trim().is_empty()
                    || !valid_dns_name(san)
                    || san.eq_ignore_ascii_case(&config.auth.mesh.trusted_gateway_san)
                    || config
                        .work_administration_hive_san
                        .as_ref()
                        .is_some_and(|other| san.eq_ignore_ascii_case(other))
                {
                    return Err("Directory enrollment requires its own verified Hive DNS SAN");
                }
                let token = read_token(&http.token_file)?;
                if constant_time_token_eq(
                    token.as_bytes(),
                    config.internal_service_token.trim().as_bytes(),
                ) {
                    return Err("Directory enrollment requires its own workload credential");
                }
                Ok(Arc::new(EnrollmentPeer {
                    san: san.clone(),
                    leaf_sha256: decode_pin(&http.hive_client_leaf_sha256)?,
                    token,
                    fence: fence.clone(),
                }))
            })
            .transpose()?;
        Ok(Self { fence, peer })
    }

    pub(crate) fn standalone_router(&self) -> Router {
        let router = Router::new();
        if let Some(peer) = &self.peer {
            router.route(
                CLOSE_PATH,
                post(close)
                    .layer::<_, std::convert::Infallible>(DefaultBodyLimit::max(MAX_BODY))
                    .layer(Extension(peer.clone())),
            )
        } else {
            router
        }
    }
}

fn decode_pin(pin: &str) -> Result<[u8; 32], &'static str> {
    const INVALID_PIN: &str = "Invalid directory enrollment leaf certificate pin";
    if pin.len() != 43 {
        return Err(INVALID_PIN);
    }
    URL_SAFE_NO_PAD
        .decode(pin)
        .map_err(|_| INVALID_PIN)?
        .try_into()
        .map_err(|_| INVALID_PIN)
}

fn matches_peer(der: &[u8], peer: &EnrollmentPeer) -> bool {
    if der.len() > 16 * 1024 || !constant_time_token_eq(&Sha256::digest(der), &peer.leaf_sha256) {
        return false;
    }
    let Ok(([], leaf)) = x509_parser::parse_x509_certificate(der) else {
        return false;
    };
    let Ok(Some(san)) = leaf.subject_alternative_name() else {
        return false;
    };
    matches!(
        san.value.general_names.as_slice(),
        [GeneralName::DNSName(name)] if name.eq_ignore_ascii_case(&peer.san)
    )
}

fn valid_dns_name(san: &str) -> bool {
    san.len() <= 253
        && san.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn read_token(path: &str) -> Result<String, &'static str> {
    let mut raw = String::new();
    File::open(path)
        .and_then(|file| file.take(259).read_to_string(&mut raw))
        .map_err(|_| "Directory enrollment credential unavailable")?;
    let token = raw.trim_end_matches(['\r', '\n']);
    if raw.len() > 258
        || !(32..=256).contains(&token.len())
        || !token.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err("Invalid directory enrollment credential");
    }
    Ok(token.to_owned())
}

async fn close(
    Extension(peer): Extension<Arc<EnrollmentPeer>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let headers = request.headers();
    if headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::COOKIE)
        || headers.contains_key("x-iam-internal-token")
        || headers.get_all(TOKEN_HEADER).iter().count() != 1
        || !request
            .extensions()
            .get::<PeerClientCertificate>()
            .is_some_and(|certificate| matches_peer(&certificate.der, &peer))
        || !headers
            .get(TOKEN_HEADER)
            .is_some_and(|value| constant_time_token_eq(value.as_bytes(), peer.token.as_bytes()))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.uri().query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let Json(intent) =
        tokio::time::timeout(BODY_TIMEOUT, Json::<CloseS01>::from_request(request, &()))
            .await
            .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
            .map_err(|_| StatusCode::BAD_REQUEST)?;
    let ack = peer
        .fence
        .close_s01(intent)
        .await
        .map_err(|error| match error {
            CloseS01Error::Invalid => StatusCode::BAD_REQUEST,
            CloseS01Error::Conflict => StatusCode::CONFLICT,
            CloseS01Error::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        })?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(ack)).into_response())
}

#[cfg(test)]
mod tests;
