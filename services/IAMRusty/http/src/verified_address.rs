//! Standalone-only, mutually authenticated Hive → IAM read. The monolith
//! receives the typed capability without registering a network route.

use axum::{
    extract::{DefaultBodyLimit, Extension, FromRequest, Request},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use iam_configuration::AppConfig;
use iam_domain::port::verified_address::VerifiedAddressAuthority;
use rustycog::{http::PeerClientCertificate, permission::PrincipalRef};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;
use x509_parser::extensions::GeneralName;

const PATH: &str = "/internal/verified-address/v1/check";

#[derive(Clone)]
pub struct AddressCheck {
    pub authority: Arc<dyn VerifiedAddressAuthority>,
    peer: Option<String>,
}

impl AddressCheck {
    pub(super) fn new(
        config: &AppConfig,
        authority: Arc<dyn VerifiedAddressAuthority>,
    ) -> Result<Self, &'static str> {
        let peer = config.verified_address_hive_san.clone();
        if let Some(san) = &peer {
            if !config.server.tls_enabled
                || config.server.tls_client_ca_path.trim().is_empty()
                || !crate::directory_enrollment::valid_dns_name(san)
                || san.eq_ignore_ascii_case("envoy-mesh")
                || san.eq_ignore_ascii_case(&config.auth.mesh.trusted_gateway_san)
                || config
                    .work_administration_hive_san
                    .as_ref()
                    .is_some_and(|other| other.eq_ignore_ascii_case(san))
                || config
                    .directory_enrollment
                    .http
                    .as_ref()
                    .is_some_and(|http| http.hive_client_san.eq_ignore_ascii_case(san))
            {
                return Err(
                    "Verified address checks require a dedicated Hive client DNS SAN and mTLS",
                );
            }
        }
        Ok(Self { authority, peer })
    }

    pub(super) fn standalone_router(&self) -> Router {
        if self.peer.is_none() {
            return Router::new();
        }
        Router::new().route(
            PATH,
            post(check)
                .layer::<_, std::convert::Infallible>(DefaultBodyLimit::max(2048))
                .layer(Extension(self.clone())),
        )
    }
}

fn matches_peer(der: &[u8], expected: &str) -> bool {
    if der.len() > 16 * 1024 {
        return false;
    }
    let Ok(([], leaf)) = x509_parser::parse_x509_certificate(der) else {
        return false;
    };
    let Ok(Some(san)) = leaf.subject_alternative_name() else {
        return false;
    };
    let validity = leaf.validity();
    let lifetime = validity
        .not_after
        .timestamp()
        .saturating_sub(validity.not_before.timestamp());
    validity.is_valid()
        && (1..=3600).contains(&lifetime)
        && matches!(san.value.general_names.as_slice(),
            [GeneralName::DNSName(name)] if name.eq_ignore_ascii_case(expected))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    challenge: Uuid,
    issuer: String,
    subject: Uuid,
    address: String,
}

#[derive(Serialize)]
struct Decision {
    challenge: Uuid,
    verified: bool,
}

async fn check(
    Extension(peer): Extension<AddressCheck>,
    request: Request,
) -> Result<Response, StatusCode> {
    let san = peer.peer.as_deref().ok_or(StatusCode::FORBIDDEN)?;
    let headers = request.headers();
    if headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::COOKIE)
        || headers.contains_key(header::ORIGIN)
        || headers.contains_key("x-iam-internal-token")
        || headers.contains_key("x-forwarded-client-cert")
        || headers
            .keys()
            .any(|name| name.as_str().starts_with("x-principal-"))
        || !request
            .extensions()
            .get::<PeerClientCertificate>()
            .is_some_and(|cert| matches_peer(&cert.der, san))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.uri().query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let Json(query) = tokio::time::timeout(
        Duration::from_secs(2),
        Json::<Query>::from_request(request, &()),
    )
    .await
    .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
    .map_err(|_| StatusCode::BAD_REQUEST)?;
    if query.challenge.is_nil() || query.subject.is_nil() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let principal =
        PrincipalRef::new(query.issuer, query.subject).map_err(|_| StatusCode::BAD_REQUEST)?;
    let verified = peer
        .authority
        .owns(&principal, &query.address)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let decision = Decision {
        challenge: query.challenge,
        verified,
    };
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(decision)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use iam_domain::port::verified_address::AddressLookupUnavailable;
    use tower::ServiceExt;

    struct NoLookup;

    #[async_trait::async_trait]
    impl VerifiedAddressAuthority for NoLookup {
        async fn owns(&self, _: &PrincipalRef, _: &str) -> Result<bool, AddressLookupUnavailable> {
            panic!("untrusted callers must not reach IAM")
        }
    }

    #[tokio::test]
    async fn no_public_or_header_only_path_to_address_ownership() {
        let mut config = AppConfig::default();
        let request = || {
            axum::http::Request::post(PATH)
                .header("x-forwarded-client-cert", "hive-address")
                .body(Body::empty())
                .unwrap()
        };
        let disabled = AddressCheck::new(&config, Arc::new(NoLookup)).unwrap();
        assert_eq!(
            disabled
                .standalone_router()
                .oneshot(request())
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        config.verified_address_hive_san = Some("hive-address".into());
        config.server.tls_enabled = false;
        assert!(AddressCheck::new(&config, Arc::new(NoLookup)).is_err());
        config.server.tls_enabled = true;
        config.server.tls_client_ca_path = "synthetic-ca".into();
        config.auth.mesh.trusted_gateway_san = "hive-address".into();
        assert!(AddressCheck::new(&config, Arc::new(NoLookup)).is_err());
        config.auth.mesh.trusted_gateway_san = "envoy-mesh".into();
        let enabled = AddressCheck::new(&config, Arc::new(NoLookup)).unwrap();
        assert_eq!(
            enabled
                .standalone_router()
                .oneshot(request())
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }

    struct FixedAuthority(Result<bool, AddressLookupUnavailable>);

    #[async_trait::async_trait]
    impl VerifiedAddressAuthority for FixedAuthority {
        async fn owns(&self, _: &PrincipalRef, _: &str) -> Result<bool, AddressLookupUnavailable> {
            self.0
        }
    }

    fn peer_cert(sans: Vec<String>, lifetime_secs: u64) -> PeerClientCertificate {
        let mut params = rcgen::CertificateParams::new(sans).unwrap();
        let start = std::time::SystemTime::now() - Duration::from_secs(60);
        params.not_before = start.into();
        params.not_after = (start + Duration::from_secs(lifetime_secs)).into();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        PeerClientCertificate {
            der: cert.der().to_vec(),
        }
    }

    fn enabled_check(authority: Arc<dyn VerifiedAddressAuthority>) -> AddressCheck {
        let mut config = AppConfig {
            verified_address_hive_san: Some("hive-address".into()),
            ..AppConfig::default()
        };
        config.server.tls_enabled = true;
        config.server.tls_client_ca_path = "synthetic-ca".into();
        config.auth.mesh.trusted_gateway_san = "envoy-mesh".into();
        AddressCheck::new(&config, authority).unwrap()
    }

    fn signed_request(
        uri: &str,
        cert: PeerClientCertificate,
        body: &serde_json::Value,
    ) -> axum::http::Request<Body> {
        let mut req = axum::http::Request::post(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        req.extensions_mut().insert(cert);
        req
    }

    #[test]
    fn matches_peer_validates_der_lifetime_and_san() {
        assert!(!matches_peer(&vec![0u8; 16 * 1024 + 1], "hive-address"));
        assert!(!matches_peer(b"not-a-certificate", "hive-address"));
        assert!(!matches_peer(&peer_cert(vec![], 1800).der, "hive-address"));
        assert!(!matches_peer(
            &peer_cert(vec!["hive-address".into()], 7200).der,
            "hive-address"
        ));
        assert!(!matches_peer(
            &peer_cert(vec!["other-service".into()], 1800).der,
            "hive-address"
        ));
        assert!(!matches_peer(
            &peer_cert(vec!["hive-address".into(), "extra".into()], 1800).der,
            "hive-address"
        ));
        let valid = peer_cert(vec!["hive-address".into()], 1800);
        assert!(matches_peer(&valid.der, "hive-address"));
        assert!(matches_peer(&valid.der, "HIVE-ADDRESS"));
    }

    #[tokio::test]
    async fn check_endpoint_enforces_peer_cert_query_payload_and_authority() {
        let cert = peer_cert(vec!["hive-address".into()], 1800);
        let challenge = Uuid::new_v4();
        let valid_body = serde_json::json!({
            "challenge": challenge,
            "issuer": "https://iam.example.test",
            "subject": Uuid::new_v4(),
            "address": "user@example.test",
        });

        for expected in [true, false] {
            let check = enabled_check(Arc::new(FixedAuthority(Ok(expected))));
            let response = check
                .standalone_router()
                .oneshot(signed_request(PATH, cert.clone(), &valid_body))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers().get(header::CACHE_CONTROL).unwrap(),
                "no-store"
            );
            let bytes = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(parsed["challenge"], challenge.to_string());
            assert_eq!(parsed["verified"], expected);
        }

        let check = enabled_check(Arc::new(FixedAuthority(Err(AddressLookupUnavailable))));
        let unavailable = check
            .standalone_router()
            .oneshot(signed_request(PATH, cert.clone(), &valid_body))
            .await
            .unwrap();
        assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);

        let check = enabled_check(Arc::new(FixedAuthority(Ok(true))));
        for (uri, body) in [
            (format!("{PATH}?extra=1"), valid_body.clone()),
            (
                PATH.to_string(),
                serde_json::json!({
                    "challenge": Uuid::nil(),
                    "issuer": "https://iam.example.test",
                    "subject": Uuid::new_v4(),
                    "address": "user@example.test",
                }),
            ),
            (
                PATH.to_string(),
                serde_json::json!({
                    "challenge": challenge,
                    "issuer": "",
                    "subject": Uuid::new_v4(),
                    "address": "user@example.test",
                }),
            ),
            (PATH.to_string(), serde_json::json!({"unexpected": true})),
        ] {
            let response = check
                .standalone_router()
                .oneshot(signed_request(&uri, cert.clone(), &body))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }

        let mut spoofed = signed_request(PATH, cert, &valid_body);
        spoofed
            .headers_mut()
            .insert("x-principal-sub", "spoofed".parse().unwrap());
        let response = check.standalone_router().oneshot(spoofed).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
}
