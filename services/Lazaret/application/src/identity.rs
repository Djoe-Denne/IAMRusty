//! Application service: enroll (CSR) then short dedicated session. Token ≠ authorization.

use std::sync::Arc;

use chrono::Utc;
use lazaret_domain::{
    authorization_from_session, AuthorizationDecision, BindingGrantSnapshotPort,
    CertificateAuthority, EnrollmentAttestation, EnrollmentStore, GrantFetchError, IdentityError,
    IssuedCertificate, SessionClaims, SessionProof, SessionTokenSigner, VerifiedClientCertificate,
    WorkloadAttestor, WorkloadIdentity, SESSION_AUDIENCE, SESSION_ISSUER,
};
use uuid::Uuid;

/// CSR enrollment command. The private key must stay on the workload.
pub struct EnrollCommand {
    /// PEM-encoded certificate signing request (never a private key).
    pub csr_pem: String,
    /// Workload identity from the client (revision/generation are not authoritative).
    pub identity: WorkloadIdentity,
    /// Project used to fetch the live binding snapshot.
    pub project_id: Uuid,
}

/// Hybrid identity application service.
pub struct IdentityService {
    ca: Arc<dyn CertificateAuthority>,
    signer: Arc<dyn SessionTokenSigner>,
    enrollments: Arc<dyn EnrollmentStore>,
    snapshots: Arc<dyn BindingGrantSnapshotPort>,
    session_ttl_minutes: u64,
    cert_ttl_hours: u64,
    legacy_admission: Option<Arc<dyn lazaret_domain::runtime::RuntimeAdmissionGuard>>,
    attestor: Option<Arc<dyn WorkloadAttestor>>,
}

impl IdentityService {
    /// Sign only after `RuntimeSessionService` has checked the live registry and
    /// cutover guard. Runtime TTL never exceeds five minutes or the certificate.
    pub(crate) fn sign_runtime_session(
        &self,
        identity: &WorkloadIdentity,
        certificate_expires_at_unix_ms: i64,
    ) -> Result<String, IdentityError> {
        let now = Utc::now().timestamp();
        let exp = now
            .saturating_add(300)
            .min(certificate_expires_at_unix_ms / 1000);
        if exp <= now {
            return Err(IdentityError::InvalidSession);
        }
        self.signer.sign(&SessionClaims {
            instance: identity.instance,
            binding: identity.binding,
            release: identity.release.clone(),
            generation: identity.generation,
            grant_revision: identity.grant_revision,
            aud: SESSION_AUDIENCE.to_owned(),
            iss: SESSION_ISSUER.to_owned(),
            exp,
            iat: now,
        })
    }

    /// Wire CA, dedicated session signer, enrollment store, and live snapshot port.
    #[must_use]
    pub fn new(
        ca: Arc<dyn CertificateAuthority>,
        signer: Arc<dyn SessionTokenSigner>,
        enrollments: Arc<dyn EnrollmentStore>,
        snapshots: Arc<dyn BindingGrantSnapshotPort>,
        session_ttl_minutes: u64,
        cert_ttl_hours: u64,
    ) -> Self {
        Self {
            ca,
            signer,
            enrollments,
            snapshots,
            session_ttl_minutes,
            cert_ttl_hours,
            legacy_admission: None,
            attestor: None,
        }
    }

    /// Attach mandatory cluster `TokenReview` + single-use operator nonce attestation (ADR 0010).
    #[must_use]
    pub fn with_attestor(mut self, attestor: Arc<dyn WorkloadAttestor>) -> Self {
        self.attestor = Some(attestor);
        self
    }

    /// Install a mandatory cluster workload attestor once at composition time.
    ///
    /// # Errors
    /// Returns [`IdentityError::InvalidIdentity`] if an attestor was already installed.
    pub fn install_attestor(
        &mut self,
        attestor: Arc<dyn WorkloadAttestor>,
    ) -> Result<(), IdentityError> {
        if self.attestor.is_some() {
            return Err(IdentityError::InvalidIdentity);
        }
        self.attestor = Some(attestor);
        Ok(())
    }

    /// Revoke all enrolled certificates for a binding immediately (e.g. on Unbind/Suspended).
    ///
    /// # Errors
    /// Propagates durable enrollment store failures.
    pub async fn revoke_binding(&self, binding: Uuid) -> Result<(), IdentityError> {
        self.enrollments.revoke_binding(binding).await
    }

    /// Install once at composition time, before sharing the service. There is no
    /// disable/replace operation and no request-controlled mode selection.
    ///
    /// # Errors
    /// Returns [`IdentityError::InvalidIdentity`] if a guard is already installed.
    pub fn install_legacy_admission_guard(
        &mut self,
        guard: Arc<dyn lazaret_domain::runtime::RuntimeAdmissionGuard>,
    ) -> Result<(), IdentityError> {
        if self.legacy_admission.is_some() {
            return Err(IdentityError::InvalidIdentity);
        }
        self.legacy_admission = Some(guard);
        Ok(())
    }

    /// Shared enrollment registry (same Arc the event consumer must use).
    #[must_use]
    pub fn enrollment_store(&self) -> Arc<dyn EnrollmentStore> {
        self.enrollments.clone()
    }

    /// Issue a client certificate from a workload CSR after a live snapshot consult.
    ///
    /// Generation, grant revision, and binding come from the snapshot. `instance`
    /// and `release` stay on the client body.
    ///
    /// # Errors
    ///
    /// Returns [`IdentityError::PrivateKeyNotAccepted`] if private-key PEM is present,
    /// [`IdentityError::InvalidIdentity`] if the snapshot is missing or the binding
    /// does not match, [`IdentityError::ConsultFailed`] on transport failure,
    /// [`IdentityError::RegistryFull`] when the registry is at capacity,
    /// [`IdentityError::BindingAlreadyEnrolled`] when the binding is already enrolled,
    /// [`IdentityError::EnrollmentStore`] when the durable registry is unavailable,
    /// or CA errors.
    pub async fn enroll(&self, command: EnrollCommand) -> Result<IssuedCertificate, IdentityError> {
        self.enroll_attested(command, None).await
    }

    /// Issue a client certificate with explicit cluster workload attestation (ADR 0010).
    ///
    /// # Errors
    /// Returns [`IdentityError::AttestationRejected`] if an attestor is configured and
    /// attestation is missing, invalid, mismatched, or replayed.
    pub async fn enroll_attested(
        &self,
        command: EnrollCommand,
        attestation: Option<&EnrollmentAttestation>,
    ) -> Result<IssuedCertificate, IdentityError> {
        reject_private_key_material(&command.csr_pem)?;
        let preverified_attestation = if let Some(attestor) = &self.attestor {
            let attestation = attestation.ok_or_else(|| {
                IdentityError::AttestationRejected("missing workload enrollment attestation".into())
            })?;
            let verified = attestor.verify_token_only(attestation).await?;
            Some((attestor, attestation, verified))
        } else {
            None
        };
        if let Some(guard) = &self.legacy_admission {
            guard
                .require_legacy_identity(&command.identity)
                .await
                .map_err(IdentityError::RuntimeGuard)?;
        }
        let attested_mode = preverified_attestation.is_some();
        let reject_identity = || {
            if attested_mode {
                IdentityError::AttestationRejected("workload identity rejected".into())
            } else {
                IdentityError::InvalidIdentity
            }
        };
        let snapshot = self
            .snapshots
            .fetch(command.project_id, command.identity.binding, None)
            .await
            .map_err(|error| match error {
                GrantFetchError::NotFound => reject_identity(),
                GrantFetchError::Transport(_) => IdentityError::ConsultFailed,
            })?;
        if snapshot.component_id != command.identity.binding {
            return Err(reject_identity());
        }
        match snapshot.digest.as_deref() {
            Some(expected_digest) if command.identity.release != expected_digest => {
                return Err(reject_identity());
            }
            None if security_invariants::is_hardened_process_env() => {
                return Err(reject_identity());
            }
            _ => {}
        }
        if let Some((attestor, attestation, preverified)) = preverified_attestation {
            if preverified.is_some() {
                attestor
                    .consume_nonce_only(
                        snapshot.component_id,
                        snapshot.desired_generation,
                        attestation,
                    )
                    .await?;
            } else {
                attestor
                    .verify_and_consume(
                        snapshot.component_id,
                        snapshot.desired_generation,
                        attestation,
                    )
                    .await?;
            }
        }
        let identity = WorkloadIdentity::try_new(
            command.identity.instance,
            snapshot.component_id,
            command.identity.release,
            snapshot.desired_generation,
            snapshot.grant_revision,
        )?;
        if self.enrollments.binding_enrolled(identity.binding).await? {
            return Err(IdentityError::BindingAlreadyEnrolled);
        }
        let issued = self
            .ca
            .sign_csr(&command.csr_pem, self.cert_ttl_hours, identity.binding)?;
        let fingerprint = lazaret_domain::fingerprint_sha256(&issued.der);
        self.enrollments.put(fingerprint, identity).await?;
        Ok(issued)
    }

    /// Issue a short session token for an enrolled, verified client certificate.
    ///
    /// # Errors
    ///
    /// Returns [`IdentityError::NotEnrolled`] when the certificate was not enrolled,
    /// or signing errors.
    pub async fn issue_session(
        &self,
        cert: &VerifiedClientCertificate,
    ) -> Result<String, IdentityError> {
        let identity = self
            .enrollments
            .get(&cert.fingerprint_sha256())
            .await
            .ok_or(IdentityError::NotEnrolled)?;
        if let Some(guard) = &self.legacy_admission {
            guard
                .require_legacy_identity(&identity)
                .await
                .map_err(IdentityError::RuntimeGuard)?;
        }
        let now = Utc::now().timestamp();
        let ttl_minutes =
            i64::try_from(self.session_ttl_minutes).map_err(|_| IdentityError::InvalidIdentity)?;
        let exp = now.saturating_add(ttl_minutes.saturating_mul(60));
        let claims = SessionClaims {
            instance: identity.instance,
            binding: identity.binding,
            release: identity.release,
            generation: identity.generation,
            grant_revision: identity.grant_revision,
            aud: SESSION_AUDIENCE.to_owned(),
            iss: SESSION_ISSUER.to_owned(),
            exp,
            iat: now,
        };
        self.signer.sign(&claims)
    }

    /// Verify a dedicated Lazaret session token (rejects IAM JWTs).
    ///
    /// # Errors
    ///
    /// Returns [`IdentityError::InvalidSession`] or [`IdentityError::UserClaimForbidden`].
    pub fn verify_session(&self, token: &str) -> Result<SessionProof, IdentityError> {
        let claims = self.signer.verify(token)?;
        reject_user_subject_claim(token)?;
        if claims.iss != SESSION_ISSUER || claims.aud != SESSION_AUDIENCE {
            return Err(IdentityError::InvalidSession);
        }
        let identity = WorkloadIdentity::try_new(
            claims.instance,
            claims.binding,
            claims.release,
            claims.generation,
            claims.grant_revision,
        )?;
        Ok(SessionProof {
            identity,
            audience: claims.aud,
            issuer: claims.iss,
            expires_at_unix: claims.exp,
        })
    }

    /// A crypto-valid session is never authorization.
    #[must_use]
    pub const fn authorization_from_session(&self, proof: &SessionProof) -> AuthorizationDecision {
        authorization_from_session(proof)
    }
}

fn reject_private_key_material(pem: &str) -> Result<(), IdentityError> {
    let upper = pem.to_ascii_uppercase();
    if upper.contains("PRIVATE KEY") {
        return Err(IdentityError::PrivateKeyNotAccepted);
    }
    Ok(())
}

fn reject_user_subject_claim(token: &str) -> Result<(), IdentityError> {
    let payload = token
        .split('.')
        .nth(1)
        .ok_or(IdentityError::InvalidSession)?;
    let decoded = decode_b64url(payload).ok_or(IdentityError::InvalidSession)?;
    let value: serde_json::Value =
        serde_json::from_slice(&decoded).map_err(|_| IdentityError::InvalidSession)?;
    if value.get("sub").is_some() {
        return Err(IdentityError::UserClaimForbidden);
    }
    Ok(())
}

fn decode_b64url(input: &str) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    URL_SAFE_NO_PAD
        .decode(input)
        .ok()
        .or_else(|| base64::engine::general_purpose::URL_SAFE.decode(input).ok())
}

#[cfg(test)]
mod attestation_tests {
    use super::{EnrollCommand, IdentityService};
    use async_trait::async_trait;
    use lazaret_domain::{
        AttestedWorkload, BindingGrantSnapshot, BindingGrantSnapshotPort, CertificateAuthority,
        EnrollmentAttestation, EnrollmentStore, GrantFetchError, IdentityError, IssuedCertificate,
        SessionClaims, SessionTokenSigner, WorkloadAttestor, WorkloadIdentity,
    };
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    struct StubCa;
    impl CertificateAuthority for StubCa {
        fn sign_csr(
            &self,
            _csr: &str,
            _ttl: u64,
            _b: Uuid,
        ) -> Result<IssuedCertificate, IdentityError> {
            Ok(IssuedCertificate {
                pem: "PEM".into(),
                der: vec![1, 2, 3],
            })
        }
    }

    struct StubSigner;
    impl SessionTokenSigner for StubSigner {
        fn sign(&self, _claims: &SessionClaims) -> Result<String, IdentityError> {
            Ok("tok".into())
        }
        fn verify(&self, _token: &str) -> Result<SessionClaims, IdentityError> {
            Err(IdentityError::InvalidSession)
        }
    }

    #[derive(Default)]
    struct StubStore(Mutex<HashMap<String, WorkloadIdentity>>);
    #[async_trait]
    impl EnrollmentStore for StubStore {
        async fn put(&self, fp: String, id: WorkloadIdentity) -> Result<(), IdentityError> {
            self.0.lock().expect("lock").insert(fp, id);
            Ok(())
        }
        async fn get(&self, fp: &str) -> Option<WorkloadIdentity> {
            self.0.lock().expect("lock").get(fp).cloned()
        }
        async fn binding_enrolled(&self, b: Uuid) -> Result<bool, IdentityError> {
            Ok(self
                .0
                .lock()
                .expect("lock")
                .values()
                .any(|v| v.binding == b))
        }
        async fn revoke_binding(&self, b: Uuid) -> Result<(), IdentityError> {
            self.0.lock().expect("lock").retain(|_, v| v.binding != b);
            Ok(())
        }
    }

    struct StubSnapshots {
        binding: Uuid,
        digest: Option<String>,
    }
    #[async_trait]
    impl BindingGrantSnapshotPort for StubSnapshots {
        async fn fetch(
            &self,
            project_id: Uuid,
            _b: Uuid,
            _principal: Option<Uuid>,
        ) -> Result<BindingGrantSnapshot, GrantFetchError> {
            Ok(BindingGrantSnapshot {
                project_id,
                component_id: self.binding,
                project_status: "active".into(),
                component_status: "active".into(),
                source: "managed".into(),
                digest: self.digest.clone(),
                desired_generation: 2,
                observed_generation: 2,
                grant_revision: 1,
                declared: vec![],
                consents: vec![],
                principal: None,
            })
        }
    }

    struct StubAttestor(bool);
    #[async_trait]
    impl WorkloadAttestor for StubAttestor {
        async fn verify_and_consume(
            &self,
            _b: Uuid,
            _g: i64,
            a: &EnrollmentAttestation,
        ) -> Result<AttestedWorkload, IdentityError> {
            if !self.0 {
                return Err(IdentityError::AttestationRejected("denied".into()));
            }
            Ok(AttestedWorkload {
                namespace: "apparatus-plugins".into(),
                service_account: "runner".into(),
                pod_uid: a.pod_uid,
            })
        }
    }

    #[tokio::test]
    async fn attested_enrollment_enforces_attestor_and_supports_revocation() {
        let binding = Uuid::new_v4();
        let project = Uuid::new_v4();
        let store = Arc::new(StubStore::default());
        let svc = IdentityService::new(
            Arc::new(StubCa),
            Arc::new(StubSigner),
            store.clone(),
            Arc::new(StubSnapshots {
                binding,
                digest: Some("r1".into()),
            }),
            5,
            1,
        )
        .with_attestor(Arc::new(StubAttestor(true)));
        let mk_cmd = || EnrollCommand {
            csr_pem: "CSR".into(),
            identity: WorkloadIdentity::try_new(Uuid::new_v4(), binding, "r1".into(), 2, 1)
                .expect("id"),
            project_id: project,
        };
        assert!(matches!(
            svc.enroll(mk_cmd()).await,
            Err(IdentityError::AttestationRejected(_))
        ));
        let att = EnrollmentAttestation {
            sa_token: "jwt".into(),
            operator_nonce: "nonce".into(),
            pod_uid: Uuid::new_v4(),
        };
        assert!(svc.enroll_attested(mk_cmd(), Some(&att)).await.is_ok());
        assert!(store.binding_enrolled(binding).await.expect("check"));
        svc.revoke_binding(binding).await.expect("revoke");
        assert!(!store.binding_enrolled(binding).await.expect("revoked"));
        let denied = IdentityService::new(
            Arc::new(StubCa),
            Arc::new(StubSigner),
            store,
            Arc::new(StubSnapshots {
                binding,
                digest: Some("r1".into()),
            }),
            5,
            1,
        )
        .with_attestor(Arc::new(StubAttestor(false)));
        assert!(matches!(
            denied.enroll_attested(mk_cmd(), Some(&att)).await,
            Err(IdentityError::AttestationRejected(_))
        ));
    }

    #[test]
    fn install_attestor_succeeds_once_and_rejects_replacement() {
        let binding = Uuid::new_v4();
        let mut svc = IdentityService::new(
            Arc::new(StubCa),
            Arc::new(StubSigner),
            Arc::new(StubStore::default()),
            Arc::new(StubSnapshots {
                binding,
                digest: None,
            }),
            5,
            1,
        );
        assert!(svc.install_attestor(Arc::new(StubAttestor(true))).is_ok());
        assert!(matches!(
            svc.install_attestor(Arc::new(StubAttestor(true))),
            Err(IdentityError::InvalidIdentity)
        ));
    }

    #[tokio::test]
    async fn enrollment_rejects_forged_release_digest_mismatch() {
        let binding = Uuid::new_v4();
        let project = Uuid::new_v4();
        let expected = "sha256:98ba747fc572de29d76dfd08f92537782bf0353b652adcace10200020ee560cf";
        let forged = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
        let svc = IdentityService::new(
            Arc::new(StubCa),
            Arc::new(StubSigner),
            Arc::new(StubStore::default()),
            Arc::new(StubSnapshots {
                binding,
                digest: Some(expected.into()),
            }),
            5,
            1,
        );
        let bad_cmd = EnrollCommand {
            csr_pem: "CSR".into(),
            identity: WorkloadIdentity::try_new(Uuid::new_v4(), binding, forged.into(), 2, 1)
                .expect("forged id"),
            project_id: project,
        };
        assert!(matches!(
            svc.enroll(bad_cmd).await,
            Err(IdentityError::InvalidIdentity)
        ));
        let ok_cmd = EnrollCommand {
            csr_pem: "CSR".into(),
            identity: WorkloadIdentity::try_new(Uuid::new_v4(), binding, expected.into(), 2, 1)
                .expect("expected id"),
            project_id: project,
        };
        assert!(svc.enroll(ok_cmd).await.is_ok());

        let unpinned = IdentityService::new(
            Arc::new(StubCa),
            Arc::new(StubSigner),
            Arc::new(StubStore::default()),
            Arc::new(StubSnapshots {
                binding,
                digest: None,
            }),
            5,
            1,
        );
        let unpinned_cmd = EnrollCommand {
            csr_pem: "CSR".into(),
            identity: WorkloadIdentity::try_new(Uuid::new_v4(), binding, expected.into(), 2, 1)
                .expect("unpinned id"),
            project_id: project,
        };
        if security_invariants::is_hardened_process_env() {
            assert!(matches!(
                unpinned.enroll(unpinned_cmd).await,
                Err(IdentityError::InvalidIdentity)
            ));
        }
    }

    struct CountingSnapshots {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        binding: Uuid,
    }

    #[async_trait]
    impl BindingGrantSnapshotPort for CountingSnapshots {
        async fn fetch(
            &self,
            project_id: Uuid,
            _component_id: Uuid,
            _principal: Option<Uuid>,
        ) -> Result<BindingGrantSnapshot, GrantFetchError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(BindingGrantSnapshot {
                project_id,
                component_id: self.binding,
                project_status: "active".into(),
                component_status: "active".into(),
                source: "managed".into(),
                digest: Some("sha256:expected".into()),
                desired_generation: 2,
                observed_generation: 2,
                grant_revision: 1,
                declared: vec![],
                consents: vec![],
                principal: None,
            })
        }
    }

    struct SplitAttestor {
        token_ok: bool,
    }

    #[async_trait]
    impl WorkloadAttestor for SplitAttestor {
        async fn verify_token_only(
            &self,
            att: &EnrollmentAttestation,
        ) -> Result<Option<AttestedWorkload>, IdentityError> {
            if !self.token_ok {
                return Err(IdentityError::AttestationRejected("bad token".into()));
            }
            Ok(Some(AttestedWorkload {
                namespace: "apparatus-plugins".into(),
                service_account: "runner".into(),
                pod_uid: att.pod_uid,
            }))
        }
        async fn consume_nonce_only(
            &self,
            _: Uuid,
            _: i64,
            att: &EnrollmentAttestation,
        ) -> Result<AttestedWorkload, IdentityError> {
            Ok(AttestedWorkload {
                namespace: "apparatus-plugins".into(),
                service_account: "runner".into(),
                pod_uid: att.pod_uid,
            })
        }
        async fn verify_and_consume(
            &self,
            _: Uuid,
            _: i64,
            _: &EnrollmentAttestation,
        ) -> Result<AttestedWorkload, IdentityError> {
            Err(IdentityError::AttestationRejected("unused".into()))
        }
    }

    #[tokio::test]
    async fn enroll_attested_verifies_token_before_fetching_snapshots_and_hides_oracle(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let binding = Uuid::new_v4();
        let svc = IdentityService::new(
            Arc::new(StubCa),
            Arc::new(StubSigner),
            Arc::new(StubStore::default()),
            Arc::new(CountingSnapshots {
                calls: calls.clone(),
                binding,
            }),
            5,
            1,
        )
        .with_attestor(Arc::new(SplitAttestor { token_ok: false }));
        let att = EnrollmentAttestation {
            sa_token: "bad".into(),
            operator_nonce: "nonce".into(),
            pod_uid: Uuid::new_v4(),
        };
        let cmd = || {
            Ok::<_, IdentityError>(EnrollCommand {
                csr_pem: "CSR".into(),
                identity: WorkloadIdentity::try_new(
                    Uuid::new_v4(),
                    binding,
                    "sha256:wrong".into(),
                    2,
                    1,
                )?,
                project_id: Uuid::new_v4(),
            })
        };
        assert!(matches!(
            svc.enroll_attested(cmd()?, None).await,
            Err(IdentityError::AttestationRejected(_))
        ));
        assert!(matches!(
            svc.enroll_attested(cmd()?, Some(&att)).await,
            Err(IdentityError::AttestationRejected(_))
        ));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "unauthenticated/invalid attestation must never query Manifesto"
        );

        let ok_svc = IdentityService::new(
            Arc::new(StubCa),
            Arc::new(StubSigner),
            Arc::new(StubStore::default()),
            Arc::new(CountingSnapshots {
                calls: calls.clone(),
                binding,
            }),
            5,
            1,
        )
        .with_attestor(Arc::new(SplitAttestor { token_ok: true }));
        assert!(matches!(
            ok_svc.enroll_attested(cmd()?, Some(&att)).await,
            Err(IdentityError::AttestationRejected(_))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        Ok(())
    }
}
