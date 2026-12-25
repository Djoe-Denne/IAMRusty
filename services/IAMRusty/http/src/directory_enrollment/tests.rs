use super::{matches_peer, DirectoryEnrollment, EnrollmentPeer, CLOSE_PATH, MAX_BODY};
use async_trait::async_trait;
use axum::{
    body::{to_bytes, Body, Bytes, HttpBody},
    http::{header, Request, StatusCode},
};
use iam_domain::port::directory_enrollment::{CloseS01, CloseS01Error, DirectoryEnrollmentFence};
use rustycog::http::PeerClientCertificate;
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll},
};
use tower::ServiceExt as _;
use uuid::Uuid;

const SAN: &str = "hive-enrollment.example.invalid";
const OTHER_SAN: &str = "hive-work-administration.example.invalid";

#[derive(Default)]
struct Fence(AtomicUsize);

#[async_trait]
impl DirectoryEnrollmentFence for Fence {
    async fn confirmed_link(
        &self,
        _: super::LinkLookup,
    ) -> Result<Option<iam_domain::port::directory_enrollment::LinkEvidence>, CloseS01Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }

    async fn close_s01(&self, intent: CloseS01) -> Result<CloseS01, CloseS01Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(intent)
    }
}

#[tokio::test]
async fn link_lookup_requires_verified_pinned_peer_and_rejects_static_headers() {
    let fence = Arc::new(Fence::default());
    let leaf = certificate(&[SAN]);
    let router = DirectoryEnrollment {
        fence: fence.clone(),
        peer: Some(Arc::new(EnrollmentPeer {
            san: SAN.to_owned(),
            leaf_sha256: Sha256::digest(&leaf).into(),
            link_enabled: true,
            fence: fence.clone(),
        })),
    }
    .standalone_router();
    let lookup = super::LinkLookup {
        organization_id: Uuid::new_v4(),
        enrollment_id: Uuid::new_v4(),
        connection_id: Uuid::new_v4(),
        provider_issuer: "https://provider.example".into(),
        issuer: "https://iam.example".into(),
        subject: Uuid::new_v4(),
    };
    let payload = serde_json::to_vec(&lookup).expect("fixture query");
    let link = |leaf, extra: Option<(&str, &str)>| {
        let mut request = call(payload.clone(), leaf, extra);
        *request.uri_mut() = super::LINK_PATH.parse().expect("fixed path");
        request
    };
    for denied in [
        link(None, None),
        link(Some(&leaf), Some(("x-iam-directory-link-token", "legacy"))),
        link(
            Some(&leaf),
            Some(("x-iam-directory-enrollment-token", "legacy")),
        ),
        link(Some(&leaf), Some(("x-iam-internal-token", "legacy"))),
    ] {
        assert_eq!(
            router.clone().oneshot(denied).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(fence.0.load(Ordering::SeqCst), 0);
    let success = router.oneshot(link(Some(&leaf), None)).await.unwrap();
    assert_eq!(success.status(), StatusCode::OK);
    assert_eq!(success.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(fence.0.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn close_route_requires_exact_pinned_peer_and_rejects_static_headers() {
    let fence = Arc::new(Fence::default());
    let intent = CloseS01 {
        organization_id: Uuid::new_v4(),
        enrollment_id: Uuid::new_v4(),
        intent_fingerprint: [4; 32],
    };
    let absent = DirectoryEnrollment {
        fence: fence.clone(),
        peer: None,
    };
    let body = serde_json::to_vec(&intent).unwrap();
    let dedicated = certificate(&[SAN]);
    let another_leaf = certificate(&[SAN]);
    let sign_in_leaf = certificate(&[OTHER_SAN]);
    let gateway = certificate(&["envoy-mesh"]);
    let valid = || call(body.clone(), Some(&dedicated), None);
    assert_eq!(
        absent
            .standalone_router()
            .oneshot(valid())
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let router = DirectoryEnrollment {
        fence: fence.clone(),
        peer: Some(Arc::new(EnrollmentPeer {
            link_enabled: false,
            san: SAN.to_owned(),
            leaf_sha256: Sha256::digest(&dedicated).into(),
            fence: fence.clone(),
        })),
    }
    .standalone_router();
    for denied in [
        call(body.clone(), None, None),
        call(body.clone(), Some(&another_leaf), None),
        call(body.clone(), Some(&sign_in_leaf), None),
        call(body.clone(), Some(&gateway), None),
        call(
            body.clone(),
            Some(&dedicated),
            Some(("x-iam-internal-token", "legacy")),
        ),
        call(
            body.clone(),
            Some(&dedicated),
            Some(("x-iam-directory-enrollment-token", "legacy")),
        ),
    ] {
        assert_eq!(
            router.clone().oneshot(denied).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    let mut browser = valid();
    browser
        .headers_mut()
        .insert(header::COOKIE, "browser=fixture".parse().unwrap());
    assert_eq!(
        router.clone().oneshot(browser).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let mut bearer = valid();
    bearer
        .headers_mut()
        .insert(header::AUTHORIZATION, "Bearer fixture".parse().unwrap());
    assert_eq!(
        router.clone().oneshot(bearer).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let mut oversized = valid();
    *oversized.body_mut() = Body::from(vec![b' '; MAX_BODY + 1]);
    assert_eq!(
        router.clone().oneshot(oversized).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(fence.0.load(Ordering::SeqCst), 0);
    let accepted = router.oneshot(valid()).await.unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);
    assert_eq!(accepted.headers()[header::CACHE_CONTROL], "no-store");
    let reply = to_bytes(accepted.into_body(), MAX_BODY).await.unwrap();
    assert_eq!(serde_json::from_slice::<CloseS01>(&reply).unwrap(), intent);
    assert_eq!(fence.0.load(Ordering::SeqCst), 1);
}

#[test]
fn a_pinned_leaf_must_still_have_only_the_dedicated_san() {
    let multiple_sans = certificate(&[SAN, OTHER_SAN]);
    let peer = EnrollmentPeer {
        link_enabled: false,
        san: SAN.to_owned(),
        leaf_sha256: Sha256::digest(&multiple_sans).into(),
        fence: Arc::new(Fence::default()),
    };
    assert!(!matches_peer(&multiple_sans, &peer));
}

#[tokio::test(start_paused = true)]
async fn close_refuses_an_admitted_peer_with_an_incomplete_body() {
    let fence = Arc::new(Fence::default());
    let leaf = certificate(&[SAN]);
    let mut request = call(Vec::new(), Some(&leaf), None);
    *request.body_mut() = Body::new(IncompleteBody);
    let router = DirectoryEnrollment {
        fence: fence.clone(),
        peer: Some(Arc::new(EnrollmentPeer {
            link_enabled: false,
            san: SAN.to_owned(),
            leaf_sha256: Sha256::digest(&leaf).into(),
            fence: fence.clone(),
        })),
    }
    .standalone_router();
    let response = router.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    assert_eq!(fence.0.load(Ordering::SeqCst), 0);
}

struct IncompleteBody;

impl HttpBody for IncompleteBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        Poll::Pending
    }
}

fn certificate(dns_names: &[&str]) -> Vec<u8> {
    rcgen::generate_simple_self_signed(
        dns_names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>(),
    )
    .unwrap()
    .cert
    .der()
    .to_vec()
}

// Inject the marker installed by RustyCog after TLS validation. This is
// a route gate test, not evidence that a TLS handshake occurred.
fn call(body: Vec<u8>, leaf: Option<&[u8]>, extra: Option<(&str, &str)>) -> Request<Body> {
    let mut builder = Request::post(CLOSE_PATH).header(header::CONTENT_TYPE, "application/json");
    if let Some((name, value)) = extra {
        builder = builder.header(name, value);
    }
    let mut request = builder.body(Body::from(body)).unwrap();
    if let Some(leaf) = leaf {
        request
            .extensions_mut()
            .insert(PeerClientCertificate { der: leaf.to_vec() });
    }
    request
}

#[test]
fn directory_enrollment_new_enforces_mtls_and_unique_san() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use iam_configuration::{directory_enrollment::DirectoryEnrollmentHttpConfig, AppConfig};

    let fence = Arc::new(Fence::default());
    assert!(DirectoryEnrollment::new(&AppConfig::default(), fence.clone()).is_ok());

    let pin = URL_SAFE_NO_PAD.encode([7u8; 32]);
    let mut cfg = AppConfig::default();
    cfg.server.tls_enabled = false;
    cfg.directory_enrollment.http = Some(DirectoryEnrollmentHttpConfig {
        hive_client_san: SAN.into(),
        hive_client_leaf_sha256: pin.clone(),
        token_file: None,
        link_token_file: None,
        link_enabled: true,
    });
    assert!(DirectoryEnrollment::new(&cfg, fence.clone()).is_err());

    cfg.server.tls_enabled = true;
    cfg.server.tls_client_ca_path = "/app/certs/ca.crt".into();
    cfg.auth.mesh.trusted_gateway_san = "envoy-mesh".into();
    cfg.work_administration_hive_san = Some(SAN.into());
    assert!(DirectoryEnrollment::new(&cfg, fence.clone()).is_err());

    cfg.work_administration_hive_san = Some(OTHER_SAN.into());
    let enrollment = DirectoryEnrollment::new(&cfg, fence).expect("valid enrollment config");
    assert!(enrollment.peer.is_some());
}
