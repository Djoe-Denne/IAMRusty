use super::{
    dual_bind_config, ephemeral_port, generate_pki, http_client, install_crypto, wait_until_ready,
    TestPki,
};
use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
    routing::{any, get, post},
    Extension, Json, Router,
};
use hive_configuration::{directory_enrollment::DirectoryEnrollmentHttpConfig, AppConfig};
use hive_domain::port::{
    repository::directory_enrollment::{EnrollmentError, IamFenceAcknowledgement},
    service::directory_enrollment::IamEnrollmentFence,
};
use hive_infra::iam::directory_enrollment::HttpIamEnrollmentFence;
use rustycog::http::{serve_router, PeerClientCertificate};
use std::path::Path;
use uuid::Uuid;

const PATH: &str = "/iam/internal/directory-enrollment/v1/close-s01";

#[tokio::test]
async fn enrollment_https_uses_verified_client_and_never_redirects_close() {
    install_crypto();
    let pki = generate_pki();
    let tls_port = ephemeral_port();
    let mut server = dual_bind_config(&pki, ephemeral_port(), tls_port, pki.client_ca_path.clone());
    server.tls_require_client_cert = true;
    let token = Uuid::new_v4().simple().to_string();
    let files = tempfile::tempdir().unwrap();
    let mut config = configuration(
        &pki,
        files.path(),
        &token,
        format!("http://127.0.0.1:{tls_port}"),
    );
    assert!(HttpIamEnrollmentFence::from_config(&config).is_err());
    config.directory_enrollment.http.as_mut().unwrap().origin =
        format!("https://127.0.0.1:{tls_port}");
    let mut reused = config.clone();
    reused.iam_service.api_key.clone_from(&token);
    assert!(HttpIamEnrollmentFence::from_config(&reused).is_err());
    let intent = IamFenceAcknowledgement {
        organization_id: Uuid::new_v4(),
        enrollment_id: Uuid::new_v4(),
        intent_fingerprint: [4; 32],
    };
    let router = Router::new()
        .route("/health", get(|| async { "ready" }))
        .route("/must-not-follow", any(|| async { StatusCode::CONFLICT }))
        .route(
            PATH,
            post(
                move |Extension(_): Extension<PeerClientCertificate>,
                      headers: HeaderMap,
                      Json(request): Json<IamFenceAcknowledgement>| async move {
                    if headers.contains_key("authorization")
                        || headers.contains_key("cookie")
                        || headers.contains_key("x-iam-internal-token")
                        || headers
                            .get("x-iam-directory-enrollment-token")
                            .is_none_or(|value| value != token.as_str())
                    {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    if request == intent {
                        Json(intent).into_response()
                    } else {
                        Redirect::temporary("/must-not-follow").into_response()
                    }
                },
            ),
        );
    let health = format!("http://127.0.0.1:{}/health", server.port);
    let handle = tokio::spawn(async move { serve_router(router, server).await });
    wait_until_ready(&handle, &http_client(), &health).await;
    let client = HttpIamEnrollmentFence::from_config(&config).unwrap();
    let echo = client.close_s01(intent).await;
    let changed = IamFenceAcknowledgement {
        enrollment_id: Uuid::new_v4(),
        ..intent
    };
    let redirect = client.close_s01(changed).await;
    handle.abort();
    let _ = handle.await;
    assert_eq!(echo, Ok(intent));
    assert_eq!(redirect, Err(EnrollmentError::Unavailable));
}

fn configuration(pki: &TestPki, files: &Path, token: &str, origin: String) -> AppConfig {
    let identity = files.join("enrollment-identity.pem");
    let token_file = files.join("enrollment-credential");
    std::fs::write(&identity, &pki.client_identity_pem).unwrap();
    std::fs::write(&token_file, token).unwrap();
    let mut config = AppConfig::default();
    config.directory_enrollment.enabled = true;
    config.directory_enrollment.http = Some(DirectoryEnrollmentHttpConfig {
        origin,
        link_token_file: None,
        identity_file: identity.to_string_lossy().into_owned(),
        iam_ca_file: pki.client_ca_path.clone(),
        token_file: token_file.to_string_lossy().into_owned(),
        timeout_seconds: 3,
    });
    config
}

#[test]
fn enrollment_rejects_an_oversized_identity_before_parsing() {
    let files = tempfile::tempdir().unwrap();
    let oversized = files.path().join("oversized-identity.pem");
    std::fs::write(&oversized, vec![b' '; 64 * 1024 + 1]).unwrap();
    let mut config = AppConfig::default();
    config.directory_enrollment.enabled = true;
    config.directory_enrollment.http = Some(DirectoryEnrollmentHttpConfig {
        origin: "https://127.0.0.1:443".into(),
        link_token_file: None,
        identity_file: oversized.to_string_lossy().into_owned(),
        iam_ca_file: String::new(),
        token_file: String::new(),
        timeout_seconds: 3,
    });
    assert_eq!(
        HttpIamEnrollmentFence::from_config(&config).err(),
        Some("Directory enrollment configuration exceeds its byte limit")
    );
}
