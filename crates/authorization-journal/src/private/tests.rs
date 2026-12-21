use super::*;
use axum::body::Body;
use rustycog::http::PeerClientCertificate;

struct TestVerifier;

impl PeerVerifier for TestVerifier {
    fn identify(&self, peer: &PeerClientCertificate) -> Option<Role> {
        match peer.der.as_slice() {
            [1] => Some(Role::Sentinel),
            [2] => Some(Role::Manifesto),
            _ => None,
        }
    }
}

fn request(peer: Option<u8>) -> Request {
    let mut request = Request::builder()
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .unwrap();
    if let Some(byte) = peer {
        request
            .extensions_mut()
            .insert(PeerClientCertificate { der: vec![byte] });
    }
    request
}

#[test]
fn replay_identity_cannot_acknowledge_and_projection_identity_cannot_read_proofs() {
    let sentinel = request(Some(1));
    let reader = request(Some(2));
    assert!(admitted(&sentinel, &TestVerifier, Role::Sentinel));
    assert!(admitted(&reader, &TestVerifier, Role::Manifesto));
    assert!(!admitted(&reader, &TestVerifier, Role::Sentinel));
    assert!(!admitted(&sentinel, &TestVerifier, Role::Manifesto));
    for peer in [None, Some(3)] {
        assert!(!admitted(&request(peer), &TestVerifier, Role::Sentinel));
    }
}

#[test]
fn user_and_forwarded_credentials_never_supply_workload_authority() {
    for header in [
        "cookie",
        "authorization",
        "origin",
        "x-principal-sub",
        "x-principal-iss",
    ] {
        let mut incoming = request(Some(1));
        incoming
            .headers_mut()
            .insert(header, "synthetic".parse().unwrap());
        assert!(!admitted(&incoming, &TestVerifier, Role::Sentinel));
    }
}

#[test]
fn origins_are_private_https_origins_only() {
    for invalid in [
        "http://hive.example",
        "https://a@hive.example",
        "https://hive.example/private",
        "https://hive.example/?next=other",
        "https://hive.example/#project",
        "https://127.0.0.1",
    ] {
        assert!(origin(invalid).is_err());
    }
    assert!(origin("https://hive.example:9443").is_ok());
}
