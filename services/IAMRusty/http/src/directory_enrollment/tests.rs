use super::{
    matches_peer, DirectoryEnrollment, EnrollmentPeer, CLOSE_PATH, MAX_BODY, TOKEN_HEADER,
};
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
async fn link_lookup_requires_its_own_action_credential_and_verified_peer() {
    let fence = Arc::new(Fence::default());
    let token = Uuid::new_v4().simple().to_string();
    let other = Uuid::new_v4().simple().to_string();
    let leaf = certificate(&[SAN]);
    let router = DirectoryEnrollment {
        fence: fence.clone(),
        peer: Some(Arc::new(EnrollmentPeer {
            san: SAN.to_owned(),
            leaf_sha256: Sha256::digest(&leaf).into(),
            token: other.clone(),
            link_token: Some(token.clone()),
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
    let link = |leaf, header, token| {
        let mut request = call(payload.clone(), leaf, header, token);
        *request.uri_mut() = super::LINK_PATH.parse().expect("fixed path");
        request
    };
    for denied in [
        link(None, super::LINK_HEADER, &token),
        link(Some(&leaf), TOKEN_HEADER, &other),
        link(Some(&leaf), super::LINK_HEADER, &other),
    ] {
        assert_eq!(
            router.clone().oneshot(denied).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(fence.0.load(Ordering::SeqCst), 0);
    let success = router
        .oneshot(link(Some(&leaf), super::LINK_HEADER, &token))
        .await
        .unwrap();
    assert_eq!(success.status(), StatusCode::OK);
    assert_eq!(success.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(fence.0.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn close_route_requires_its_exact_peer_and_credential_before_dispatch() {
    let fence = Arc::new(Fence::default());
    let token = Uuid::new_v4().simple().to_string();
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
    let valid = || call(body.clone(), Some(&dedicated), TOKEN_HEADER, &token);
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
            link_token: None,
            san: SAN.to_owned(),
            leaf_sha256: Sha256::digest(&dedicated).into(),
            token: token.clone(),
            fence: fence.clone(),
        })),
    }
    .standalone_router();
    for denied in [
        call(body.clone(), None, TOKEN_HEADER, &token),
        call(body.clone(), Some(&another_leaf), TOKEN_HEADER, &token),
        call(body.clone(), Some(&sign_in_leaf), TOKEN_HEADER, &token),
        call(body.clone(), Some(&gateway), TOKEN_HEADER, &token),
        call(
            body.clone(),
            Some(&dedicated),
            "x-iam-internal-token",
            &token,
        ),
        call(body.clone(), Some(&dedicated), TOKEN_HEADER, "wrong"),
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
        link_token: None,
        san: SAN.to_owned(),
        leaf_sha256: Sha256::digest(&multiple_sans).into(),
        token: Uuid::new_v4().simple().to_string(),
        fence: Arc::new(Fence::default()),
    };
    assert!(!matches_peer(&multiple_sans, &peer));
}

#[tokio::test(start_paused = true)]
async fn close_refuses_an_admitted_peer_with_an_incomplete_body() {
    let fence = Arc::new(Fence::default());
    let leaf = certificate(&[SAN]);
    let token = Uuid::new_v4().simple().to_string();
    let mut request = call(Vec::new(), Some(&leaf), TOKEN_HEADER, &token);
    *request.body_mut() = Body::new(IncompleteBody);
    let router = DirectoryEnrollment {
        fence: fence.clone(),
        peer: Some(Arc::new(EnrollmentPeer {
            link_token: None,
            san: SAN.to_owned(),
            leaf_sha256: Sha256::digest(&leaf).into(),
            token,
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
fn call(body: Vec<u8>, leaf: Option<&[u8]>, header_name: &str, token: &str) -> Request<Body> {
    let mut request = Request::post(CLOSE_PATH)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header_name, token)
        .body(Body::from(body))
        .unwrap();
    if let Some(leaf) = leaf {
        request
            .extensions_mut()
            .insert(PeerClientCertificate { der: leaf.to_vec() });
    }
    request
}
