//! Cluster `TokenReview` + single-use operator nonce attestation for `POST /lazaret/enroll`
//! (STORY-040.05 E1 / ADR 0010 closure).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use lazaret_domain::{
    AttestedWorkload, EnrollmentAttestation, EnrollmentNonceRegistrar, IdentityError,
    WorkloadAttestor,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

/// Maximum reviewer bearer token file size read per `TokenReview` request (16 KiB).
const MAX_REVIEWER_TOKEN_BYTES: u64 = 16 * 1024;

/// Source for the `TokenReview` reviewer bearer token.
enum ReviewerTokenSource {
    Inline(Zeroizing<String>),
    File(PathBuf),
}

impl ReviewerTokenSource {
    fn read(&self) -> Result<Zeroizing<String>, IdentityError> {
        match self {
            Self::Inline(token) => {
                if token.trim().is_empty() {
                    return Err(IdentityError::AttestationRejected(
                        "TokenReview reviewer bearer token is empty".into(),
                    ));
                }
                Ok(token.clone())
            }
            Self::File(path) => {
                let meta = std::fs::metadata(path).map_err(|_| {
                    IdentityError::AttestationRejected(
                        "TokenReview reviewer bearer token file unavailable".into(),
                    )
                })?;
                if meta.len() > MAX_REVIEWER_TOKEN_BYTES {
                    return Err(IdentityError::AttestationRejected(
                        "TokenReview reviewer bearer token file exceeds size limit".into(),
                    ));
                }
                let raw = std::fs::read_to_string(path).map_err(|_| {
                    IdentityError::AttestationRejected(
                        "TokenReview reviewer bearer token file read failed".into(),
                    )
                })?;
                let trimmed = raw.trim().to_owned();
                if trimmed.is_empty() {
                    return Err(IdentityError::AttestationRejected(
                        "TokenReview reviewer bearer token file is empty".into(),
                    ));
                }
                Ok(Zeroizing::new(trimmed))
            }
        }
    }
}

/// Projected `ServiceAccount` token audience required by `POST /lazaret/enroll`.
pub const LAZARET_ENROLL_AUDIENCE: &str = "lazaret-enroll";
/// Maximum TTL for an operator-issued single-use enrollment nonce (10 minutes).
pub const MAX_NONCE_TTL: Duration = Duration::from_secs(600);

/// Decoded cluster `TokenReview` verification result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenReviewOutcome {
    pub authenticated: bool,
    pub namespace: String,
    pub service_account: String,
    pub pod_uid: Option<Uuid>,
    pub audiences: Vec<String>,
}

/// Abstract cluster `TokenReview` transport (HTTPS control-plane API in production, double in tests).
#[async_trait]
pub trait TokenReviewClient: Send + Sync {
    /// Submit a `TokenReview` for `token` and `audience`.
    ///
    /// # Errors
    /// Returns [`IdentityError::AttestationRejected`] on transport or parse failure.
    async fn review(
        &self,
        token: &str,
        audience: &str,
    ) -> Result<TokenReviewOutcome, IdentityError>;
}

/// Production HTTP `TokenReview` client pinned to an operator-configured HTTPS review endpoint.
pub struct HttpTokenReviewClient {
    endpoint: String,
    api_version: String,
    pod_uid_extra_key: String,
    reviewer_bearer: ReviewerTokenSource,
    client: reqwest::Client,
}

#[derive(Serialize)]
struct TokenReviewRequest<'a> {
    #[serde(rename = "apiVersion")]
    api_version: &'a str,
    kind: &'static str,
    spec: TokenReviewSpec<'a>,
}

#[derive(Serialize)]
struct TokenReviewSpec<'a> {
    token: &'a str,
    audiences: [&'a str; 1],
}

#[derive(Deserialize)]
struct TokenReviewResponse {
    status: Option<TokenReviewStatus>,
}

#[derive(Deserialize)]
struct TokenReviewStatus {
    #[serde(default)]
    authenticated: bool,
    #[serde(default)]
    audiences: Vec<String>,
    user: Option<TokenReviewUser>,
}

#[derive(Deserialize)]
struct TokenReviewUser {
    #[serde(default)]
    username: String,
    #[serde(default)]
    extra: HashMap<String, Vec<String>>,
}

impl HttpTokenReviewClient {
    /// Construct a `TokenReview` client pinned to an explicit HTTPS review endpoint
    /// with an inline reviewer bearer token.
    ///
    /// # Errors
    /// Returns [`IdentityError::AttestationRejected`] if the endpoint is not HTTPS or fields are empty.
    pub fn new(
        token_review_endpoint: impl AsRef<str>,
        api_version: impl Into<String>,
        pod_uid_extra_key: impl Into<String>,
        reviewer_bearer: impl Into<String>,
        client: reqwest::Client,
    ) -> Result<Self, IdentityError> {
        Self::build(
            token_review_endpoint.as_ref(),
            api_version.into(),
            pod_uid_extra_key.into(),
            ReviewerTokenSource::Inline(Zeroizing::new(reviewer_bearer.into())),
            client,
        )
    }

    /// Construct a `TokenReview` client that reloads its projected `ServiceAccount`
    /// bearer token from `token_file` on every request so 1-hour projected token
    /// rotations never cause enrollment outages.
    ///
    /// # Errors
    /// Returns [`IdentityError::AttestationRejected`] if the endpoint is not HTTPS, fields are empty,
    /// or `token_file` cannot be read at startup.
    pub fn new_with_token_file(
        token_review_endpoint: impl AsRef<str>,
        api_version: impl Into<String>,
        pod_uid_extra_key: impl Into<String>,
        token_file: PathBuf,
        client: reqwest::Client,
    ) -> Result<Self, IdentityError> {
        let source = ReviewerTokenSource::File(token_file);
        // Validate readability upfront so misconfigured paths fail closed at boot.
        let _ = source.read()?;
        Self::build(
            token_review_endpoint.as_ref(),
            api_version.into(),
            pod_uid_extra_key.into(),
            source,
            client,
        )
    }

    fn build(
        token_review_endpoint: &str,
        api_version: String,
        pod_uid_extra_key: String,
        reviewer_bearer: ReviewerTokenSource,
        client: reqwest::Client,
    ) -> Result<Self, IdentityError> {
        let endpoint = token_review_endpoint.trim();
        if !endpoint.starts_with("https://")
            || api_version.trim().is_empty()
            || pod_uid_extra_key.trim().is_empty()
        {
            return Err(IdentityError::AttestationRejected(
                "TokenReview endpoint must use HTTPS with explicit api_version and pod_uid key"
                    .into(),
            ));
        }
        Ok(Self {
            endpoint: endpoint.to_owned(),
            api_version,
            pod_uid_extra_key,
            reviewer_bearer,
            client,
        })
    }
}

#[async_trait]
impl TokenReviewClient for HttpTokenReviewClient {
    async fn review(
        &self,
        token: &str,
        audience: &str,
    ) -> Result<TokenReviewOutcome, IdentityError> {
        let bearer = self.reviewer_bearer.read()?;
        let payload = TokenReviewRequest {
            api_version: &self.api_version,
            kind: "TokenReview",
            spec: TokenReviewSpec {
                token,
                audiences: [audience],
            },
        };
        let mut resp = self
            .client
            .post(&self.endpoint)
            .bearer_auth(bearer.as_str())
            .json(&payload)
            .send()
            .await
            .map_err(|_| IdentityError::AttestationRejected("TokenReview request failed".into()))?;
        if !resp.status().is_success() {
            return Err(IdentityError::AttestationRejected(
                "TokenReview returned non-success status".into(),
            ));
        }
        let mut raw = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| {
            IdentityError::AttestationRejected("TokenReview response read failed".into())
        })? {
            if raw.len().saturating_add(chunk.len()) > 65_536 {
                return Err(IdentityError::AttestationRejected(
                    "TokenReview response exceeded size limit".into(),
                ));
            }
            raw.extend_from_slice(&chunk);
        }
        let body: TokenReviewResponse = serde_json::from_slice(&raw).map_err(|_| {
            IdentityError::AttestationRejected("invalid TokenReview response".into())
        })?;
        let status = body.status.ok_or_else(|| {
            IdentityError::AttestationRejected("TokenReview missing status".into())
        })?;
        let user = status.user.unwrap_or_else(|| TokenReviewUser {
            username: String::new(),
            extra: HashMap::new(),
        });
        let (namespace, service_account) = parse_sa_username(&user.username);
        let pod_uid = user
            .extra
            .get(&self.pod_uid_extra_key)
            .and_then(|vals| vals.first())
            .and_then(|raw| Uuid::parse_str(raw).ok());
        Ok(TokenReviewOutcome {
            authenticated: status.authenticated,
            namespace,
            service_account,
            pod_uid,
            audiences: status.audiences,
        })
    }
}

fn parse_sa_username(username: &str) -> (String, String) {
    let mut parts = username.split(':');
    match (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) {
        (Some("system"), Some("serviceaccount"), Some(ns), Some(sa), None) => {
            (ns.to_owned(), sa.to_owned())
        }
        _ => (String::new(), String::new()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct IssuedNonce {
    binding: Uuid,
    generation: i64,
    pod_uid: Uuid,
    expires_at: Instant,
}

/// Maximum pending operator enrollment nonces held in memory simultaneously.
pub const MAX_PENDING_NONCES: usize = 4096;

/// Bounded single-use nonce registry written by `apparatus-operator` and consumed by Lazaret.
#[derive(Default)]
pub struct OperatorNonceStore {
    entries: Mutex<HashMap<[u8; 32], IssuedNonce>>,
}

impl OperatorNonceStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a single-use enrollment nonce bound to `(binding, generation, pod_uid)`.
    ///
    /// # Errors
    /// Rejects empty/oversized nonces, TTLs exceeding [`MAX_NONCE_TTL`], or store saturation.
    pub fn issue(
        &self,
        nonce: &str,
        binding: Uuid,
        generation: i64,
        pod_uid: Uuid,
        ttl: Duration,
    ) -> Result<(), IdentityError> {
        if nonce.len() < 16 || nonce.len() > 256 || ttl.is_zero() || ttl > MAX_NONCE_TTL {
            return Err(IdentityError::AttestationRejected(
                "invalid operator nonce parameters".into(),
            ));
        }
        let digest: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
        let now = Instant::now();
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        map.retain(|_, v| v.expires_at > now);
        if !map.contains_key(&digest) && map.len() >= MAX_PENDING_NONCES {
            return Err(IdentityError::AttestationRejected(
                "operator nonce store at capacity".into(),
            ));
        }
        map.insert(
            digest,
            IssuedNonce {
                binding,
                generation,
                pod_uid,
                expires_at: now + ttl,
            },
        );
        drop(map);
        Ok(())
    }

    /// Atomically validate and consume a single-use nonce for `(binding, generation, pod_uid)`.
    ///
    /// # Errors
    /// Returns [`IdentityError::AttestationRejected`] if unknown, expired, mismatched, or replayed.
    pub fn consume(
        &self,
        nonce: &str,
        binding: Uuid,
        generation: i64,
        pod_uid: Uuid,
    ) -> Result<(), IdentityError> {
        let digest: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
        let now = Instant::now();
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = map.remove(&digest);
        drop(map);
        let Some(entry) = removed else {
            return Err(IdentityError::AttestationRejected(
                "unknown or replayed operator nonce".into(),
            ));
        };
        if entry.expires_at <= now
            || entry.binding != binding
            || entry.generation != generation
            || entry.pod_uid != pod_uid
        {
            return Err(IdentityError::AttestationRejected(
                "expired or mismatched operator nonce binding".into(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl EnrollmentNonceRegistrar for OperatorNonceStore {
    async fn issue_nonce(
        &self,
        nonce: &str,
        binding: Uuid,
        generation: i64,
        pod_uid: Uuid,
        ttl: Duration,
    ) -> Result<(), IdentityError> {
        self.issue(nonce, binding, generation, pod_uid, ttl)
    }
}

/// Async single-use nonce consumption port (in-memory in tests, Postgres in production).
#[async_trait]
pub trait NonceStore: EnrollmentNonceRegistrar {
    /// Atomically validate and consume a single-use nonce for `(binding, generation, pod_uid)`.
    ///
    /// # Errors
    /// Returns [`IdentityError::AttestationRejected`] if unknown, expired, mismatched, or replayed.
    async fn consume_nonce(
        &self,
        nonce: &str,
        binding: Uuid,
        generation: i64,
        pod_uid: Uuid,
    ) -> Result<(), IdentityError>;
}

#[async_trait]
impl NonceStore for OperatorNonceStore {
    async fn consume_nonce(
        &self,
        nonce: &str,
        binding: Uuid,
        generation: i64,
        pod_uid: Uuid,
    ) -> Result<(), IdentityError> {
        self.consume(nonce, binding, generation, pod_uid)
    }
}

/// Durable PostgreSQL-backed single-use nonce store safe across restarts and replicas.
#[derive(Clone)]
pub struct PostgresOperatorNonceStore {
    db: Arc<sea_orm::DatabaseConnection>,
}

impl PostgresOperatorNonceStore {
    #[must_use]
    pub fn from_arc(db: &Arc<sea_orm::DatabaseConnection>) -> Self {
        Self { db: Arc::clone(db) }
    }
}

#[async_trait]
impl EnrollmentNonceRegistrar for PostgresOperatorNonceStore {
    async fn issue_nonce(
        &self,
        nonce: &str,
        binding: Uuid,
        generation: i64,
        pod_uid: Uuid,
        ttl: Duration,
    ) -> Result<(), IdentityError> {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        if nonce.len() < 16 || nonce.len() > 256 || ttl.is_zero() || ttl > MAX_NONCE_TTL {
            return Err(IdentityError::AttestationRejected(
                "invalid operator nonce parameters".into(),
            ));
        }
        let digest = Sha256::digest(nonce.as_bytes()).to_vec();
        let ttl_secs = i64::try_from(ttl.as_secs().max(1)).unwrap_or(600);
        let expires_at = chrono::Utc::now() + chrono::Duration::seconds(ttl_secs);
        let rejected =
            || IdentityError::AttestationRejected("operator nonce store unavailable".into());
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "DELETE FROM apparatus_enrollment_nonces WHERE expires_at <= now()",
                [],
            ))
            .await
            .map_err(|_| rejected())?;
        let count_row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT COUNT(*)::bigint AS cnt FROM apparatus_enrollment_nonces",
                [],
            ))
            .await
            .map_err(|_| rejected())?
            .ok_or_else(rejected)?;
        let count: i64 = count_row.try_get("", "cnt").map_err(|_| rejected())?;
        if count >= i64::try_from(MAX_PENDING_NONCES).unwrap_or(4096) {
            return Err(IdentityError::AttestationRejected(
                "operator nonce store at capacity".into(),
            ));
        }
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO apparatus_enrollment_nonces (nonce_digest, binding_id, generation, pod_uid, expires_at)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (nonce_digest) DO UPDATE
                 SET binding_id = EXCLUDED.binding_id,
                     generation = EXCLUDED.generation,
                     pod_uid = EXCLUDED.pod_uid,
                     expires_at = EXCLUDED.expires_at",
                [
                    digest.into(),
                    binding.into(),
                    generation.into(),
                    pod_uid.into(),
                    expires_at.into(),
                ],
            ))
            .await
            .map_err(|_| rejected())?;
        Ok(())
    }
}

#[async_trait]
impl NonceStore for PostgresOperatorNonceStore {
    async fn consume_nonce(
        &self,
        nonce: &str,
        binding: Uuid,
        generation: i64,
        pod_uid: Uuid,
    ) -> Result<(), IdentityError> {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        let digest = Sha256::digest(nonce.as_bytes()).to_vec();
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "DELETE FROM apparatus_enrollment_nonces
                 WHERE nonce_digest = $1
                 RETURNING binding_id, generation, pod_uid, expires_at > now() AS fresh",
                [digest.into()],
            ))
            .await
            .map_err(|_| {
                IdentityError::AttestationRejected("operator nonce store unavailable".into())
            })?
            .ok_or_else(|| {
                IdentityError::AttestationRejected("unknown or replayed operator nonce".into())
            })?;
        let row_binding: Uuid = row
            .try_get("", "binding_id")
            .map_err(|_| IdentityError::AttestationRejected("invalid nonce row".into()))?;
        let row_gen: i64 = row
            .try_get("", "generation")
            .map_err(|_| IdentityError::AttestationRejected("invalid nonce row".into()))?;
        let row_pod: Uuid = row
            .try_get("", "pod_uid")
            .map_err(|_| IdentityError::AttestationRejected("invalid nonce row".into()))?;
        let fresh: bool = row
            .try_get("", "fresh")
            .map_err(|_| IdentityError::AttestationRejected("invalid nonce row".into()))?;
        if !fresh || row_binding != binding || row_gen != generation || row_pod != pod_uid {
            return Err(IdentityError::AttestationRejected(
                "expired or mismatched operator nonce binding".into(),
            ));
        }
        Ok(())
    }
}

/// Production ADR-0010 workload attestor pairing cluster `TokenReview` with operator nonces.
pub struct ClusterWorkloadAttestor {
    expected_namespace: String,
    expected_service_account: Option<String>,
    audience: String,
    reviewer: Arc<dyn TokenReviewClient>,
    nonces: Arc<dyn NonceStore>,
}

impl ClusterWorkloadAttestor {
    #[must_use]
    pub fn new(
        expected_namespace: impl Into<String>,
        reviewer: Arc<dyn TokenReviewClient>,
        nonces: Arc<OperatorNonceStore>,
    ) -> Self {
        Self::with_nonce_store(expected_namespace, reviewer, nonces)
    }

    /// Construct with any durable or in-memory [`NonceStore`].
    #[must_use]
    pub fn with_nonce_store(
        expected_namespace: impl Into<String>,
        reviewer: Arc<dyn TokenReviewClient>,
        nonces: Arc<dyn NonceStore>,
    ) -> Self {
        Self {
            expected_namespace: expected_namespace.into(),
            expected_service_account: None,
            audience: LAZARET_ENROLL_AUDIENCE.to_owned(),
            reviewer,
            nonces,
        }
    }

    /// Pin enrollment attestation to one explicit workload `ServiceAccount` name.
    #[must_use]
    pub fn with_expected_service_account(mut self, service_account: impl Into<String>) -> Self {
        let sa = service_account.into();
        let trimmed = sa.trim();
        self.expected_service_account = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        self
    }
}

impl ClusterWorkloadAttestor {
    async fn verify_token_review(
        &self,
        attestation: &EnrollmentAttestation,
    ) -> Result<AttestedWorkload, IdentityError> {
        if attestation.sa_token.trim().is_empty()
            || attestation.sa_token.len() > 8192
            || attestation.pod_uid.is_nil()
        {
            return Err(IdentityError::AttestationRejected(
                "malformed enrollment attestation".into(),
            ));
        }
        let review = self
            .reviewer
            .review(&attestation.sa_token, &self.audience)
            .await?;
        let sa_matches = self
            .expected_service_account
            .as_deref()
            .is_none_or(|expected| review.service_account == expected);
        if !review.authenticated
            || review.namespace != self.expected_namespace
            || review.service_account.is_empty()
            || !sa_matches
            || !review.audiences.iter().any(|a| a == &self.audience)
            || review.pod_uid != Some(attestation.pod_uid)
        {
            return Err(IdentityError::AttestationRejected(
                "TokenReview identity mismatch or unauthenticated token".into(),
            ));
        }
        Ok(AttestedWorkload {
            namespace: review.namespace,
            service_account: review.service_account,
            pod_uid: attestation.pod_uid,
        })
    }
}

#[async_trait]
impl WorkloadAttestor for ClusterWorkloadAttestor {
    async fn verify_token_only(
        &self,
        attestation: &EnrollmentAttestation,
    ) -> Result<Option<AttestedWorkload>, IdentityError> {
        self.verify_token_review(attestation).await.map(Some)
    }

    async fn consume_nonce_only(
        &self,
        binding: Uuid,
        generation: i64,
        attestation: &EnrollmentAttestation,
    ) -> Result<AttestedWorkload, IdentityError> {
        self.nonces
            .consume_nonce(
                &attestation.operator_nonce,
                binding,
                generation,
                attestation.pod_uid,
            )
            .await?;
        Ok(AttestedWorkload {
            namespace: self.expected_namespace.clone(),
            service_account: self.expected_service_account.clone().unwrap_or_default(),
            pod_uid: attestation.pod_uid,
        })
    }

    async fn verify_and_consume(
        &self,
        binding: Uuid,
        generation: i64,
        attestation: &EnrollmentAttestation,
    ) -> Result<AttestedWorkload, IdentityError> {
        let verified = self.verify_token_review(attestation).await?;
        self.nonces
            .consume_nonce(
                &attestation.operator_nonce,
                binding,
                generation,
                attestation.pod_uid,
            )
            .await?;
        Ok(verified)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClusterWorkloadAttestor, OperatorNonceStore, TokenReviewClient, TokenReviewOutcome,
        LAZARET_ENROLL_AUDIENCE,
    };
    use async_trait::async_trait;
    use lazaret_domain::{EnrollmentAttestation, IdentityError, WorkloadAttestor};
    use std::sync::Arc;
    use std::time::Duration;
    use uuid::Uuid;

    struct StubReviewer(TokenReviewOutcome);

    #[async_trait]
    impl TokenReviewClient for StubReviewer {
        async fn review(
            &self,
            _token: &str,
            _audience: &str,
        ) -> Result<TokenReviewOutcome, IdentityError> {
            Ok(self.0.clone())
        }
    }

    #[tokio::test]
    async fn verifies_once_and_rejects_replay_and_mismatched_pod() {
        let pod_uid = Uuid::new_v4();
        let binding = Uuid::new_v4();
        let nonces = Arc::new(OperatorNonceStore::new());
        let nonce_val = "operator-nonce-0123456789abcdef";
        nonces
            .issue(nonce_val, binding, 3, pod_uid, Duration::from_secs(60))
            .expect("issue nonce");

        let reviewer = Arc::new(StubReviewer(TokenReviewOutcome {
            authenticated: true,
            namespace: "apparatus-plugins".into(),
            service_account: "plugin-runner".into(),
            pod_uid: Some(pod_uid),
            audiences: vec![LAZARET_ENROLL_AUDIENCE.into()],
        }));
        let attestor = ClusterWorkloadAttestor::new("apparatus-plugins", reviewer, nonces.clone());

        // Wrong pod UID fails before consuming nonce.
        let wrong_pod = EnrollmentAttestation {
            sa_token: "projected.jwt.fixture".into(),
            operator_nonce: nonce_val.into(),
            pod_uid: Uuid::new_v4(),
        };
        assert!(attestor
            .verify_and_consume(binding, 3, &wrong_pod)
            .await
            .is_err());

        // Valid attestation succeeds once.
        let valid = EnrollmentAttestation {
            sa_token: "projected.jwt.fixture".into(),
            operator_nonce: nonce_val.into(),
            pod_uid,
        };
        let attested = attestor
            .verify_and_consume(binding, 3, &valid)
            .await
            .expect("valid attestation");
        assert_eq!(attested.pod_uid, pod_uid);
        assert_eq!(attested.namespace, "apparatus-plugins");

        // Replay of the exact same nonce fails closed.
        assert!(attestor
            .verify_and_consume(binding, 3, &valid)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn rejects_http_review_endpoint_bad_sa_usernames_and_invalid_nonces() {
        use super::{parse_sa_username, HttpTokenReviewClient};
        let client = reqwest::Client::new();
        assert!(HttpTokenReviewClient::new(
            "http://insecure.local/tokenreviews",
            "auth.cluster/v1",
            "pod-uid",
            "tok",
            client.clone()
        )
        .is_err());
        assert!(HttpTokenReviewClient::new(
            "https://apiserver.local:6443/tokenreviews",
            "auth.cluster/v1",
            "pod-uid",
            "tok",
            client
        )
        .is_ok());
        assert_eq!(
            parse_sa_username("system:serviceaccount:apparatus-plugins:runner"),
            ("apparatus-plugins".into(), "runner".into())
        );
        assert_eq!(
            parse_sa_username("not-a-sa"),
            (String::new(), String::new())
        );

        let nonces = Arc::new(OperatorNonceStore::new());
        let (b, p) = (Uuid::new_v4(), Uuid::new_v4());
        assert!(nonces
            .issue("short", b, 1, p, Duration::from_secs(10))
            .is_err());
        assert!(nonces
            .issue("0123456789abcdef", b, 1, p, Duration::ZERO)
            .is_err());
        nonces
            .issue("0123456789abcdef", b, 1, p, Duration::from_secs(60))
            .expect("issue");
        assert!(nonces
            .consume("0123456789abcdef", Uuid::new_v4(), 1, p)
            .is_err());

        for outcome in [
            TokenReviewOutcome {
                authenticated: false,
                namespace: "apparatus-plugins".into(),
                service_account: "runner".into(),
                pod_uid: Some(p),
                audiences: vec![LAZARET_ENROLL_AUDIENCE.into()],
            },
            TokenReviewOutcome {
                authenticated: true,
                namespace: "wrong-ns".into(),
                service_account: "runner".into(),
                pod_uid: Some(p),
                audiences: vec![LAZARET_ENROLL_AUDIENCE.into()],
            },
            TokenReviewOutcome {
                authenticated: true,
                namespace: "apparatus-plugins".into(),
                service_account: "runner".into(),
                pod_uid: Some(p),
                audiences: vec!["wrong-aud".into()],
            },
        ] {
            let att = ClusterWorkloadAttestor::new(
                "apparatus-plugins",
                Arc::new(StubReviewer(outcome)),
                nonces.clone(),
            );
            let req = EnrollmentAttestation {
                sa_token: "t".into(),
                operator_nonce: "0123456789abcdef".into(),
                pod_uid: p,
            };
            assert!(att.verify_and_consume(b, 1, &req).await.is_err());
        }
    }

    #[test]
    fn operator_nonce_store_enforces_capacity_bound() {
        let store = OperatorNonceStore::new();
        let (binding, pod_uid) = (Uuid::new_v4(), Uuid::new_v4());
        for idx in 0..super::MAX_PENDING_NONCES {
            store
                .issue(
                    &format!("nonce-slot-{idx:08}"),
                    binding,
                    1,
                    pod_uid,
                    Duration::from_secs(60),
                )
                .expect("within capacity");
        }
        assert!(store
            .issue(
                "nonce-overflow-0001",
                binding,
                1,
                pod_uid,
                Duration::from_secs(60),
            )
            .is_err());
    }

    #[tokio::test]
    async fn service_account_pinning_rejects_other_service_accounts_in_same_namespace() {
        let pod_uid = Uuid::new_v4();
        let binding = Uuid::new_v4();
        let nonces = Arc::new(OperatorNonceStore::new());
        let nonce_val = "pinned-sa-nonce-0123456789abcdef";
        nonces
            .issue(nonce_val, binding, 1, pod_uid, Duration::from_secs(60))
            .expect("issue nonce");
        let reviewer = Arc::new(StubReviewer(TokenReviewOutcome {
            authenticated: true,
            namespace: "apparatus-plugins".into(),
            service_account: "other-sa".into(),
            pod_uid: Some(pod_uid),
            audiences: vec![LAZARET_ENROLL_AUDIENCE.into()],
        }));
        let attestor = ClusterWorkloadAttestor::new("apparatus-plugins", reviewer, nonces)
            .with_expected_service_account("plugin-runner");
        let req = EnrollmentAttestation {
            sa_token: "projected.jwt.fixture".into(),
            operator_nonce: nonce_val.into(),
            pod_uid,
        };
        assert!(attestor.verify_and_consume(binding, 1, &req).await.is_err());
    }

    #[tokio::test]
    async fn token_file_source_reloads_rotated_tokens_and_split_attestor_works(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use super::{HttpTokenReviewClient, ReviewerTokenSource};

        let dir = tempfile::tempdir()?;
        let token_path = dir.path().join("sa.token");
        std::fs::write(&token_path, "first-projected-token\n")?;
        let source = ReviewerTokenSource::File(token_path.clone());
        assert_eq!(source.read()?.as_str(), "first-projected-token");
        std::fs::write(&token_path, "rotated-second-token\n")?;
        assert_eq!(source.read()?.as_str(), "rotated-second-token");

        assert!(HttpTokenReviewClient::new_with_token_file(
            "https://apiserver.local:6443/tokenreviews",
            "authentication.cluster.local/v1",
            "pod-uid",
            token_path.clone(),
            reqwest::Client::new(),
        )
        .is_ok());

        std::fs::write(&token_path, "   \n")?;
        assert!(source.read().is_err());
        std::fs::write(&token_path, vec![b'x'; 20_000])?;
        assert!(source.read().is_err());
        assert!(ReviewerTokenSource::File(dir.path().join("missing"))
            .read()
            .is_err());
        assert!(
            ReviewerTokenSource::Inline(zeroize::Zeroizing::new("  ".into()))
                .read()
                .is_err()
        );

        let pod_uid = Uuid::new_v4();
        let binding = Uuid::new_v4();
        let nonces = Arc::new(OperatorNonceStore::new());
        let nonce_val = "split-flow-nonce-0123456789abcdef";
        nonces.issue(nonce_val, binding, 4, pod_uid, Duration::from_secs(60))?;
        let reviewer = Arc::new(StubReviewer(TokenReviewOutcome {
            authenticated: true,
            namespace: "apparatus-plugins".into(),
            service_account: "plugin-runner".into(),
            pod_uid: Some(pod_uid),
            audiences: vec![LAZARET_ENROLL_AUDIENCE.into()],
        }));
        let attestor = ClusterWorkloadAttestor::new("apparatus-plugins", reviewer, nonces)
            .with_expected_service_account("plugin-runner");
        let req = EnrollmentAttestation {
            sa_token: "projected.jwt.fixture".into(),
            operator_nonce: nonce_val.into(),
            pod_uid,
        };
        assert!(attestor.verify_token_only(&req).await?.is_some());
        assert_eq!(
            attestor.consume_nonce_only(binding, 4, &req).await?.pod_uid,
            pod_uid
        );
        assert!(attestor.consume_nonce_only(binding, 4, &req).await.is_err());
        Ok(())
    }
}
