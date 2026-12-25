//! Enrollment and session handlers. No IAM `.authenticated()` middleware.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::Extension;
use axum::http::StatusCode;
use axum::Json;
use lazaret_application::runtime::RuntimeSessionService;
use lazaret_application::{EnrollCommand, IdentityService};
use lazaret_domain::{
    EnrollmentNonceRegistrar, IdentityError, VerifiedClientCertificate, WorkloadIdentity,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{IdentityHttpError, SessionHttpError};

const MAX_OPERATOR_NONCE_TTL_SECS: u64 = 600;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterEnrollmentNonceRequest {
    pub nonce: String,
    pub binding: Uuid,
    pub generation: i64,
    pub pod_uid: Uuid,
    pub ttl_secs: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnrollRequest {
    csr_pem: String,
    instance: Uuid,
    binding: Uuid,
    release: String,
    generation: i64,
    grant_revision: i64,
    project_id: Uuid,
    #[serde(default)]
    attestation: Option<lazaret_domain::EnrollmentAttestation>,
}

#[derive(Serialize)]
pub struct EnrollResponse {
    /// PEM client certificate issued by the platform CA.
    pub certificate_pem: String,
}

#[derive(Serialize)]
pub struct SessionResponse {
    /// Dedicated Lazaret session token (not an IAM JWT).
    pub session_token: String,
}

/// `POST /enroll` — CSR from the workload, no IAM auth.
pub async fn enroll(
    Extension(identity): Extension<Arc<IdentityService>>,
    Json(raw): Json<serde_json::Value>,
) -> Result<Json<EnrollResponse>, IdentityHttpError> {
    reject_private_key_fields(&raw)?;
    let req: EnrollRequest = serde_json::from_value(raw)
        .map_err(|_| IdentityHttpError::bad_request("invalid enroll body"))?;
    if req.csr_pem.len() > 16 * 1024 || req.release.len() > 256 {
        return Err(IdentityHttpError::bad_request("invalid enroll body"));
    }
    let identity_fields = WorkloadIdentity::try_new(
        req.instance,
        req.binding,
        req.release,
        req.generation,
        req.grant_revision,
    )?;
    let issued = identity
        .enroll_attested(
            EnrollCommand {
                csr_pem: req.csr_pem,
                identity: identity_fields,
                project_id: req.project_id,
            },
            req.attestation.as_ref(),
        )
        .await?;
    Ok(Json(EnrollResponse {
        certificate_pem: issued.pem,
    }))
}

/// `POST /internal/enrollment-nonces` — mTLS operator registration of a single-use nonce.
pub async fn register_enrollment_nonce(
    Extension(nonces): Extension<Arc<dyn EnrollmentNonceRegistrar>>,
    Json(req): Json<RegisterEnrollmentNonceRequest>,
) -> Result<StatusCode, IdentityHttpError> {
    if req.binding.is_nil()
        || req.pod_uid.is_nil()
        || req.ttl_secs == 0
        || req.ttl_secs > MAX_OPERATOR_NONCE_TTL_SECS
    {
        return Err(IdentityHttpError::bad_request("invalid enrollment nonce"));
    }
    nonces
        .issue_nonce(
            &req.nonce,
            req.binding,
            req.generation,
            req.pod_uid,
            Duration::from_secs(req.ttl_secs),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /session` — requires `Extension<VerifiedClientCertificate>` (mTLS equivalent).
pub async fn session(
    Extension(identity): Extension<Arc<IdentityService>>,
    cert: Option<Extension<VerifiedClientCertificate>>,
    runtime: Option<Extension<Arc<RuntimeSessionService>>>,
) -> Result<Json<SessionResponse>, SessionHttpError> {
    let Some(Extension(cert)) = cert else {
        return Err(IdentityError::MissingClientCertificate.into());
    };
    let session_token = match runtime {
        Some(Extension(service)) => service
            .issue_session(&cert)
            .await
            .map_err(SessionHttpError::from)?,
        None => identity.issue_session(&cert).await?,
    };
    Ok(Json(SessionResponse { session_token }))
}

fn reject_private_key_fields(value: &serde_json::Value) -> Result<(), IdentityHttpError> {
    let Some(obj) = value.as_object() else {
        return Err(IdentityHttpError::bad_request("invalid enroll body"));
    };
    for key in obj.keys() {
        if key.to_ascii_lowercase().contains("private") {
            return Err(IdentityHttpError::from(
                IdentityError::PrivateKeyNotAccepted,
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod request_bounds {
    use super::*;

    #[test]
    fn enrollment_rejects_undeclared_fields_before_certificate_processing() {
        let mut body = serde_json::json!({
            "csr_pem": "synthetic", "instance": Uuid::new_v4(), "binding": Uuid::new_v4(),
            "release": "test", "generation": 1, "grant_revision": 1, "project_id": Uuid::new_v4()
        });
        assert!(serde_json::from_value::<EnrollRequest>(body.clone()).is_ok());
        body["unexpected"] = serde_json::json!(true);
        assert!(serde_json::from_value::<EnrollRequest>(body).is_err());
    }

    #[test]
    fn enrollment_accepts_optional_attestation_and_maps_unauthorized_errors() {
        use axum::response::IntoResponse;
        let body = serde_json::json!({
            "csr_pem": "synthetic", "instance": Uuid::new_v4(), "binding": Uuid::new_v4(),
            "release": "test", "generation": 1, "grant_revision": 1, "project_id": Uuid::new_v4(),
            "attestation": {
                "sa_token": "projected.jwt.value",
                "operator_nonce": "0123456789abcdef0123456789abcdef",
                "pod_uid": Uuid::new_v4()
            }
        });
        let parsed = serde_json::from_value::<EnrollRequest>(body).expect("attested request");
        assert!(parsed.attestation.is_some());
        for err in [
            IdentityError::AttestationRejected("bad".into()),
            IdentityError::CertificateRevoked,
        ] {
            let resp = IdentityHttpError::from(err).into_response();
            assert_eq!(resp.status(), axum::http::StatusCode::UNAUTHORIZED);
        }
    }
}
