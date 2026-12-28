use crate::admission::{admit_principal, AdmissionError};
use crate::iam_fallback::BrowserFallback;
use crate::replica_proof::{BrowserDecision, BrowserSession, Proof, ReplicaAdmission};
use axum::{
    body::Bytes,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse as _, Response},
    Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use browser_session_proof::{
    challenge::ChallengeKey,
    is_mutating_method,
    reference::{session_digest, SESSION_COOKIE},
    replay::ReplayLedger,
    verify_established_browser_proof, verify_established_mutating_browser_proof,
    verify_mutating_payload_hash_claim, BrowserPublicKey,
};
use chrono::Utc;
use rate_admission::Admission;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};
use uuid::Uuid;

mod target;
use target::{ChallengeRequest, Target};

pub const CHALLENGE_PATH: &str = "/iam/api/browser/session-challenge";
pub const CHALLENGE_BODY_LIMIT: usize = 2048;
pub const ACCOUNT_PATH: &str = "/iam/api/browser/account";
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const DEFAULT_BROWSER_MAX_CONCURRENT: usize = 128;
const MAX_BROWSER_CONCURRENT: usize = 1024;
const MAX_PARSED_JWKS: usize = 4096;

type CachedKey = (Arc<BrowserPublicKey>, [u8; 32]);

pub struct BrowserEdge {
    admission: Admission,
    origin: String,
    key: ChallengeKey,
    ledger: ReplayLedger,
    fallback: BrowserFallback,
    slots: tokio::sync::Semaphore,
    jwk_cache: RwLock<HashMap<String, CachedKey>>,
    #[cfg(test)]
    replay_probe: Option<ReplayProbe>,
}

#[cfg(test)]
type ReplayProbe = std::sync::Arc<
    dyn Fn(&[u8; 32], &browser_session_proof::challenge::VerifiedChallenge) -> bool + Send + Sync,
>;

fn denied(stage: &'static str, body_len: usize) -> AdmissionError {
    tracing::warn!(stage = %stage, body_len, "browser check denied");
    DENIED.into()
}

fn proof_denial_stage(method: &Method, signed_proof: &str, body: &[u8]) -> &'static str {
    if is_mutating_method(method.as_str())
        && verify_mutating_payload_hash_claim(signed_proof, method.as_str(), body).is_err()
    {
        "payload_hash"
    } else {
        "proof_verify"
    }
}

impl BrowserEdge {
    pub(super) fn from_env(
        fallback: Option<BrowserFallback>,
        admission: Admission,
    ) -> Result<Option<Self>, &'static str> {
        let origin = match std::env::var("EXT_AUTHZ_BROWSER_ORIGIN") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => return Ok(None),
            Err(_) => return Err("invalid browser origin"),
        };
        let url = reqwest::Url::parse(&origin).map_err(|_| "invalid browser origin")?;
        if url.scheme() != "https" || url.origin().ascii_serialization() != origin {
            return Err("expected canonical HTTPS browser origin");
        }
        let secret = std::env::var("EXT_AUTHZ_BROWSER_CHALLENGE_KEY")
            .map_err(|_| "missing browser challenge key")?;
        let secret = URL_SAFE_NO_PAD
            .decode(secret)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or("invalid browser challenge key")?;
        let generation = std::env::var("EXT_AUTHZ_BROWSER_CHALLENGE_GENERATION")
            .ok()
            .and_then(|value| Uuid::parse_str(&value).ok())
            .filter(|value| !value.is_nil())
            .ok_or("missing or invalid browser challenge generation")?;
        let dsn =
            std::env::var("EXT_AUTHZ_BROWSER_REPLAY_DSN").map_err(|_| "missing replay DSN")?;
        let replay_max = parse_bounded_env(
            std::env::var("EXT_AUTHZ_REPLAY_MAX_CONNECTIONS")
                .ok()
                .as_deref(),
            browser_session_proof::replay::DEFAULT_MAX_CONNECTIONS,
            1,
            browser_session_proof::replay::MAX_ALLOWED_CONNECTIONS,
        )?;
        let max_concurrent = parse_bounded_env(
            std::env::var("EXT_AUTHZ_BROWSER_MAX_CONCURRENT")
                .ok()
                .as_deref(),
            DEFAULT_BROWSER_MAX_CONCURRENT,
            1,
            MAX_BROWSER_CONCURRENT,
        )?;
        let ledger = ReplayLedger::from_dsn_with_max_connections(&dsn, replay_max)
            .map_err(|_| "invalid replay DSN")?;
        let fallback = fallback.ok_or("browser admission requires the reserved IAM fallback")?;
        Ok(Some(Self {
            admission,
            origin,
            key: ChallengeKey::new(secret, *generation.as_bytes()),
            ledger,
            fallback,
            slots: tokio::sync::Semaphore::new(max_concurrent),
            jwk_cache: RwLock::new(HashMap::new()),
            #[cfg(test)]
            replay_probe: None,
        }))
    }

    /// Cache only the pure deterministic JWK parse + RFC 7638 thumbprint.
    /// Session liveness, expiry, and revocation are never cached here.
    fn parsed_key(&self, public_jwk: &str) -> Result<CachedKey, StatusCode> {
        {
            let guard = self
                .jwk_cache
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some((key, thumbprint)) = guard.get(public_jwk) {
                return Ok((Arc::clone(key), *thumbprint));
            }
        }
        let key = Arc::new(BrowserPublicKey::parse(public_jwk).map_err(|_| UNAVAILABLE)?);
        let thumbprint = key.thumbprint_digest().map_err(|_| UNAVAILABLE)?;
        let mut guard = self
            .jwk_cache
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.len() >= MAX_PARSED_JWKS {
            guard.clear();
        }
        guard.insert(public_jwk.to_owned(), (Arc::clone(&key), thumbprint));
        drop(guard);
        Ok((key, thumbprint))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn admit(
        &self,
        replica: &ReplicaAdmission,
        platform_issuer: &str,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        digest: [u8; 32],
        body: &Bytes,
    ) -> Result<(BrowserSession, bool), AdmissionError> {
        let len = body.len();
        let target = Target::from_check(method, uri).map_err(|_| denied("target", len))?;
        if headers.contains_key(header::AUTHORIZATION) {
            return Err(denied("authorization_header", len));
        }
        self.check_origin(headers, !target.is_read())
            .map_err(|_| denied("origin", len))?;
        let signed_proof = one_header(headers, "dpop")
            .map_err(|_| denied("dpop_header", len))?
            .ok_or_else(|| denied("missing_dpop", len))?;
        let _slot = self.slots.try_acquire().map_err(|_| UNAVAILABLE)?;

        let (session, proof) = self
            .live_session(replica, platform_issuer, digest, false)
            .await
            .map_err(|status| {
                if status == DENIED {
                    denied("live_session", len)
                } else {
                    status.into()
                }
            })?;
        let (key, thumbprint) = self.parsed_key(&session.public_jwk)?;
        let uri = format!("{}{}", self.origin, target.path_and_query);
        let binding = target.binding(&digest, session.auth_epoch, &thumbprint, &uri);
        let challenge = if is_mutating_method(method.as_str()) {
            verify_established_mutating_browser_proof(
                signed_proof,
                key.as_ref(),
                &self.key,
                &binding,
                body,
                Utc::now(),
            )
        } else {
            verify_established_browser_proof(
                signed_proof,
                key.as_ref(),
                &self.key,
                &binding,
                Utc::now(),
            )
        }
        .map_err(|_| denied(proof_denial_stage(method, signed_proof, body), len))?;
        if !self.consume(&digest, &challenge).await? {
            return Err(denied("replay_consumed", len));
        }
        let still_live = || -> Result<(), AdmissionError> {
            let now = Utc::now();
            if !session.unexpired(now) || now < challenge.issued_at || now >= challenge.expires_at {
                return Err(denied("still_live", len));
            }
            if proof.is_some_and(|proof| !replica.proof_still_valid(proof)) {
                return Err(UNAVAILABLE.into());
            }
            Ok(())
        };
        still_live()?;
        admit_principal(&self.admission, method, &session.issuer, session.user_id).await?;
        // The extra await cannot extend either a proof or a replica lease.
        still_live()?;
        Ok((session, proof.is_some()))
    }

    async fn consume(
        &self,
        digest: &[u8; 32],
        challenge: &browser_session_proof::challenge::VerifiedChallenge,
    ) -> Result<bool, StatusCode> {
        #[cfg(test)]
        if let Some(probe) = &self.replay_probe {
            return Ok(probe(digest, challenge));
        }
        self.ledger
            .consume(digest, challenge)
            .await
            .map_err(|_| UNAVAILABLE)
    }

    pub(super) async fn issue(
        &self,
        replica: &ReplicaAdmission,
        platform_issuer: &str,
        uri: &Uri,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, AdmissionError> {
        if uri.query().is_some() || headers.contains_key(header::AUTHORIZATION) {
            return Err(DENIED.into());
        }
        if !one_header(headers, "content-type")?
            .and_then(|value| value.split(';').next())
            .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
        {
            return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE.into());
        }
        self.check_origin(headers, true)?;
        let request = ChallengeRequest::parse(body)?;
        let digest = request_digest(headers)?.ok_or(DENIED)?;
        let _slot = self.slots.try_acquire().map_err(|_| UNAVAILABLE)?;
        let target = request.target()?;
        let confirming_logout = matches!(request, ChallengeRequest::Logout);
        let (session, proof) = self
            .live_session(replica, platform_issuer, digest, confirming_logout)
            .await?;
        // Possession is not proven until Check. Never spend the principal's
        // read or write quota for a challenge or charge a NAT for this session.
        self.admission.session_challenge(&digest).await?;
        let (_, thumbprint) = self.parsed_key(&session.public_jwk)?;
        let uri = format!("{}{}", self.origin, target.path_and_query);
        let binding = target.binding(&digest, session.auth_epoch, &thumbprint, &uri);
        let now = Utc::now();
        let nonce = self.key.issue(&binding, now).map_err(|_| UNAVAILABLE)?;
        if proof.is_some_and(|proof| !replica.proof_still_valid(proof)) {
            return Err(UNAVAILABLE.into());
        }
        if !session.usable_for(Utc::now(), confirming_logout) {
            return Err(DENIED.into());
        }
        Ok(Json(ChallengeReply {
            nonce,
            key_id: URL_SAFE_NO_PAD.encode(thumbprint),
            server_time: now.timestamp(),
            expires_in: 60,
        })
        .into_response())
    }

    fn check_origin(&self, headers: &HeaderMap, required: bool) -> Result<(), StatusCode> {
        let origin = one_header(headers, "origin")?;
        if one_header(headers, "sec-fetch-site")? != Some("same-origin")
            || origin.is_some_and(|origin| origin != self.origin)
            || (required && origin.is_none())
        {
            return Err(DENIED);
        }
        Ok(())
    }

    async fn live_session(
        &self,
        replica: &ReplicaAdmission,
        platform_issuer: &str,
        digest: [u8; 32],
        confirming_logout: bool,
    ) -> Result<(BrowserSession, Option<Proof>), StatusCode> {
        let (session, proof) = match replica.lookup_browser(digest, confirming_logout).await {
            BrowserDecision::Live(session, proof) => (session, Some(proof)),
            BrowserDecision::Revoked => return Err(DENIED),
            // A newly issued session may not yet be visible on a fresh replica.
            // A miss consumes no proof and the caller can retry.
            BrowserDecision::NotVisible => return Err(UNAVAILABLE),
            BrowserDecision::NeedAuthority => (
                self.fallback
                    .lookup(&digest, confirming_logout)
                    .await?
                    .ok_or(DENIED)?,
                None,
            ),
        };
        if session.issuer != platform_issuer || !session.usable_for(Utc::now(), confirming_logout) {
            return Err(DENIED);
        }
        Ok((session, proof))
    }
}

pub fn response_policy(response: &mut Response) {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
}

fn one_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, StatusCode> {
    let mut values = headers.get_all(name).iter();
    let first = values
        .next()
        .map(|value| value.to_str().map_err(|_| DENIED))
        .transpose()?;
    if values.next().is_some() {
        return Err(DENIED);
    }
    Ok(first)
}

pub fn request_digest(headers: &HeaderMap) -> Result<Option<[u8; 32]>, StatusCode> {
    let mut bytes = 0;
    let mut pairs = 0;
    let mut digest = None;
    for header in headers.get_all(header::COOKIE) {
        bytes += header.as_bytes().len();
        if bytes > 8192 {
            return Err(DENIED);
        }
        for pair in header.to_str().map_err(|_| DENIED)?.split(';') {
            pairs += 1;
            if pairs > 64 {
                return Err(DENIED);
            }
            let pair = pair.trim();
            if pair == SESSION_COOKIE || pair.contains(',') {
                return Err(DENIED);
            }
            if let Some((name, value)) = pair.split_once('=') {
                if name.trim_end() != SESSION_COOKIE {
                    continue;
                }
                if name != SESSION_COOKIE || digest.is_some() {
                    return Err(DENIED);
                }
                digest = Some(session_digest(value).map_err(|_| DENIED)?);
            }
        }
    }
    Ok(digest)
}

fn parse_bounded_env<T>(raw: Option<&str>, default: T, min: T, max: T) -> Result<T, &'static str>
where
    T: Copy + std::str::FromStr + PartialOrd,
{
    raw.map_or(Ok(default), |value| {
        value
            .trim()
            .parse::<T>()
            .ok()
            .filter(|parsed| *parsed >= min && *parsed <= max)
            .ok_or("invalid bounded integer env var")
    })
}

#[derive(Serialize)]
struct ChallengeReply {
    nonce: String,
    key_id: String,
    server_time: i64,
    expires_in: u8,
}

#[cfg(test)]
mod tests {
    use super::{
        request_digest, BrowserEdge, ACCOUNT_PATH, CHALLENGE_PATH, SESSION_COOKIE, UNAVAILABLE,
    };
    use crate::iam_fallback::BrowserFallback;
    use crate::replica_proof::{
        BrowserSession, BrowserSnapshot, Proof, ReplicaAdmission, ReplicaSource, Snapshot,
    };
    use crate::{check_router, AuthzState, ExtAuthzConfig};
    use axum::http::{header, HeaderMap, HeaderValue};
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use browser_session_proof::{challenge::ChallengeKey, replay::ReplayLedger};
    use chrono::{TimeDelta, Utc};
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
    use rate_admission::{Admission, Operation, OperationPolicy, Refusal, Service};
    use rustycog::testing::http::jwt::TEST_JWT_AUDIENCE;
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use std::{
        collections::{HashMap, HashSet},
        sync::{Arc, Mutex, RwLock},
        time::Duration,
    };
    use uuid::Uuid;
    use wiremock::{
        matchers::{body_json, method, path},
        Mock, MockServer, ResponseTemplate,
    };

    const ISSUER: &str = "https://browser.example.invalid/iam";

    struct SessionFixture {
        proof: Proof,
        user_id: Uuid,
        public_jwk: String,
    }

    #[async_trait::async_trait]
    impl ReplicaSource for SessionFixture {
        async fn snapshot(&self, _: Uuid, _: Uuid) -> Option<Snapshot> {
            None
        }

        async fn browser_snapshot(&self, challenge: Uuid, _: [u8; 32]) -> Option<BrowserSnapshot> {
            let now = Utc::now();
            Some(BrowserSnapshot {
                proof: Snapshot {
                    ready_generation: Some(self.proof.generation),
                    applied_challenge: Some(challenge),
                    epoch: Some(5),
                },
                session: Some((
                    BrowserSession {
                        issuer: ISSUER.into(),
                        user_id: self.user_id,
                        auth_epoch: 5,
                        public_jwk: self.public_jwk.clone(),
                        expires_at: now + TimeDelta::hours(12),
                        idle_expires_at: now + TimeDelta::minutes(30),
                        step_up_verified_at: Some(now),
                    },
                    false,
                )),
            })
        }
    }

    #[tokio::test]
    async fn bounded_env_parser_and_jwk_cache_enforce_bounds_and_reuse_parsed_keys() {
        use super::{parse_bounded_env, MAX_PARSED_JWKS};

        assert_eq!(parse_bounded_env(None, 16_u32, 1, 64), Ok(16));
        assert_eq!(parse_bounded_env(Some(" 32 "), 16_u32, 1, 64), Ok(32));
        assert!(parse_bounded_env(Some("0"), 16_u32, 1, 64).is_err());
        assert!(parse_bounded_env(Some("65"), 16_u32, 1, 64).is_err());
        assert!(parse_bounded_env(Some("abc"), 16_u32, 1, 64).is_err());

        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
        let point = pair.public_key_raw();
        let jwk = json!({
            "kty": "EC", "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        })
        .to_string();
        let edge = BrowserEdge {
            admission: Admission::fixture(Service::ExtAuthz, OperationPolicy::default()),
            origin: "https://browser.example.invalid".into(),
            key: ChallengeKey::new([2; 32], [3; 16]),
            ledger: ReplayLedger::from_dsn(
                "postgres://iam_session_replay@127.0.0.1/unused?sslmode=verify-full",
            )
            .expect("replay config"),
            fallback: BrowserFallback::new(
                reqwest::Client::new(),
                "https://iam.example.invalid/fallback".parse().unwrap(),
                None,
            ),
            slots: tokio::sync::Semaphore::new(2),
            jwk_cache: RwLock::new(HashMap::new()),
            replay_probe: None,
        };
        let (first_key, first_tp) = edge.parsed_key(&jwk).expect("parse jwk");
        let (second_key, second_tp) = edge.parsed_key(&jwk).expect("cached jwk");
        assert!(Arc::ptr_eq(&first_key, &second_key));
        assert_eq!(first_tp, second_tp);
        assert!(edge.parsed_key("{invalid").is_err());
        {
            let mut cache = edge.jwk_cache.write().unwrap();
            for i in 0..MAX_PARSED_JWKS {
                cache.insert(format!("synthetic-{i}"), (Arc::clone(&first_key), first_tp));
            }
            drop(cache);
        }
        let other_pair =
            rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("other key");
        let other_point = other_pair.public_key_raw();
        let other_jwk = json!({
            "kty": "EC", "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&other_point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&other_point[33..65]),
        })
        .to_string();
        let (after_evict, _) = edge.parsed_key(&other_jwk).expect("evict and insert");
        assert_eq!(edge.jwk_cache.read().unwrap().len(), 1);
        assert!(!Arc::ptr_eq(&first_key, &after_evict));
    }

    #[test]
    fn reference_parser_matches_iam_digest_and_refuses_ambiguous_values() {
        let reference = URL_SAFE_NO_PAD.encode([7; 32]);
        let cookie =
            HeaderValue::from_str(&format!("{SESSION_COOKIE}={reference}")).expect("cookie");
        let mut headers = HeaderMap::new();
        headers.append(header::COOKIE, HeaderValue::from_static("theme=carnet"));
        assert!(request_digest(&headers).expect("valid header").is_none());
        headers.append(header::COOKIE, cookie.clone());
        let expected: [u8; 32] = Sha256::digest(reference.as_bytes()).into();
        assert_eq!(
            request_digest(&headers).expect("single session"),
            Some(expected)
        );
        headers.append(header::COOKIE, cookie);
        assert!(request_digest(&headers).is_err());
        let malformed =
            HeaderValue::from_str(&format!("{SESSION_COOKIE}=invalid")).expect("header value");
        headers.insert(header::COOKIE, malformed);
        assert!(request_digest(&headers).is_err());
        let ambiguous = HeaderValue::from_str(&format!("{SESSION_COOKIE} ={reference}")).unwrap();
        headers.insert(header::COOKIE, ambiguous);
        assert!(request_digest(&headers).is_err());
    }

    #[tokio::test]
    async fn fresh_replica_never_asks_the_writer_but_missing_lineage_does() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/iam/internal/auth/browser-session/fallback"))
            .respond_with(ResponseTemplate::new(503))
            .expect(1)
            .mount(&server)
            .await;
        let edge = BrowserEdge {
            admission: Admission::fixture(Service::ExtAuthz, OperationPolicy::default()),
            origin: "https://browser.example.invalid".into(),
            key: ChallengeKey::new([2; 32], [3; 16]),
            ledger: ReplayLedger::from_dsn(
                "postgres://iam_session_replay@127.0.0.1/unused?sslmode=verify-full",
            )
            .expect("unused replay config"),
            fallback: BrowserFallback::new(
                reqwest::Client::new(),
                format!(
                    "{}/iam/internal/auth/browser-session/fallback",
                    server.uri()
                )
                .parse()
                .unwrap(),
                Some(HeaderValue::from_static("test-capability")),
            ),
            slots: tokio::sync::Semaphore::new(1),
            jwk_cache: RwLock::new(HashMap::new()),
            replay_probe: None,
        };
        let proof = Proof {
            challenge: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            started: Duration::from_secs(10),
        };
        let user_id = Uuid::new_v4();
        let replica = ReplicaAdmission {
            clock: Arc::new(|| Some(Duration::from_secs(11))),
            proof: RwLock::new(Some(proof)),
            source: Arc::new(SessionFixture {
                proof,
                user_id,
                public_jwk: "{}".into(),
            }),
        };
        let (live, permit) = edge
            .live_session(&replica, ISSUER, [5; 32], false)
            .await
            .unwrap();
        assert_eq!(live.user_id, user_id);
        assert!(permit.is_some());
        assert!(server.received_requests().await.unwrap().is_empty());

        *replica.proof.write().unwrap() = None;
        assert!(matches!(
            edge.live_session(&replica, ISSUER, [5; 32], false).await,
            Err(UNAVAILABLE)
        ));
        server.verify().await;
    }

    #[tokio::test]
    async fn private_fallback_transmits_the_exact_digest_and_parses_live_or_revoked_state() {
        let server = MockServer::start().await;
        let digest = [17; 32];
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let response = serde_json::json!({
            "issuer": ISSUER,
            "user_id": user_id,
            "auth_epoch": 7,
            "public_jwk": "{}",
            "expires_at": now + TimeDelta::hours(12),
            "idle_expires_at": now + TimeDelta::minutes(30),
        });
        for (confirming_logout, template) in [
            (true, ResponseTemplate::new(200).set_body_json(response)),
            (false, ResponseTemplate::new(404)),
        ] {
            Mock::given(method("POST"))
                .and(path("/iam/internal/auth/browser-session/fallback"))
                .and(body_json(serde_json::json!({
                    "digest": hex::encode(digest), "confirming_logout": confirming_logout,
                })))
                .respond_with(template)
                .expect(1)
                .mount(&server)
                .await;
        }
        let fallback = || {
            BrowserFallback::new(
                reqwest::Client::new(),
                format!(
                    "{}/iam/internal/auth/browser-session/fallback",
                    server.uri()
                )
                .parse()
                .unwrap(),
                Some(HeaderValue::from_static("test-capability")),
            )
        };
        let live = fallback()
            .lookup(&digest, true)
            .await
            .unwrap()
            .expect("signed-session metadata");
        assert_eq!(live.user_id, user_id);
        assert_eq!(live.auth_epoch, 7);
        assert!(fallback().lookup(&digest, false).await.unwrap().is_none());
        server.verify().await;
    }

    fn signed_account_proof(pair: &rcgen::KeyPair, public_jwk: &Value, nonce: &str) -> String {
        let mut header = Header::new(Algorithm::ES256);
        header.typ = Some("dpop+jwt".into());
        header.jwk = Some(serde_json::from_value(public_jwk.clone()).expect("fixture public key"));
        let key =
            EncodingKey::from_ec_pem(pair.serialize_pem().as_bytes()).expect("fixture signer");
        encode(&header, &json!({
            "htm": "GET", "htu": format!("https://browser.example.invalid{ACCOUNT_PATH}"),
            "iat": Utc::now().timestamp(), "jti": Uuid::new_v4().simple().to_string(), "nonce": nonce,
        }), &key).expect("fixture proof")
    }

    fn account_challenge_request(
        check: &axum_test::TestServer,
        cookie: &str,
    ) -> axum_test::TestRequest {
        check
            .post(CHALLENGE_PATH)
            .add_header(header::COOKIE, cookie)
            .json(&json!({"operation":"account"}))
    }

    fn account_check_fixture(
        fallback: &MockServer,
        user_id: Uuid,
        jwk: &Value,
        reference: &str,
        consumed: Arc<Mutex<HashSet<[u8; 32]>>>,
    ) -> (axum_test::TestServer, Admission) {
        let proof = Proof {
            challenge: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            started: Duration::from_secs(10),
        };
        let replica = Arc::new(ReplicaAdmission {
            clock: Arc::new(|| Some(Duration::from_secs(11))),
            proof: RwLock::new(Some(proof)),
            source: Arc::new(SessionFixture {
                proof,
                user_id,
                public_jwk: jwk.to_string(),
            }),
        });
        let expected: [u8; 32] = Sha256::digest(reference.as_bytes()).into();
        let admission = Admission::fixture(
            Service::ExtAuthz,
            OperationPolicy {
                read_limit: 1,
                challenge_limit: 1,
                ..Default::default()
            },
        );
        let edge = BrowserEdge {
            admission: admission.clone(),
            origin: "https://browser.example.invalid".into(),
            key: ChallengeKey::new([2; 32], [3; 16]),
            ledger: ReplayLedger::from_dsn(
                "postgres://iam_session_replay@127.0.0.1/unused?sslmode=verify-full",
            )
            .expect("unused replay config"),
            fallback: BrowserFallback::new(
                reqwest::Client::new(),
                fallback.uri().parse().expect("local fallback URI"),
                Some(HeaderValue::from_static("test-capability")),
            ),
            slots: tokio::sync::Semaphore::new(2),
            jwk_cache: RwLock::new(HashMap::new()),
            replay_probe: Some(Arc::new(move |digest, challenge| {
                assert_eq!(*digest, expected);
                consumed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(challenge.nonce_digest)
            })),
        };
        let state = AuthzState::with_admission(check_config(fallback), admission.clone())
            .expect("fixture Check config")
            .with_browser_fixture(edge, replica);
        let router = axum_test::TestServer::new(check_router(Arc::new(state)))
            .expect("fixture Check router");
        (router, admission)
    }

    fn check_config(mock: &MockServer) -> ExtAuthzConfig {
        ExtAuthzConfig {
            jwks_url: format!("{}/.well-known/jwks.json", mock.uri()),
            audience: TEST_JWT_AUDIENCE.into(),
            platform_issuer: ISSUER.into(),
            ..ExtAuthzConfig::default()
        }
    }

    #[allow(clippy::future_not_send)]
    async fn first_challenge_only(check: &axum_test::TestServer, cookie: &str) -> Value {
        let padded_challenge = |size| {
            let mut body = br#"{"operation":"account"}"#.to_vec();
            body.resize(size, b' ');
            check
                .post(CHALLENGE_PATH)
                .add_header(header::COOKIE, cookie)
                .add_header("sec-fetch-site", "same-origin")
                .add_header("origin", "https://browser.example.invalid")
                .content_type("application/json")
                .bytes(body.into())
        };
        padded_challenge(2049)
            .await
            .assert_status(axum::http::StatusCode::PAYLOAD_TOO_LARGE);
        for origins in [
            &[][..],
            &["https://foreign.example.invalid"][..],
            &["https://browser.example.invalid"; 2][..],
        ] {
            let mut request = account_challenge_request(check, cookie)
                .add_header("sec-fetch-site", "same-origin");
            for origin in origins {
                request = request.add_header("origin", *origin);
            }
            request
                .await
                .assert_status(axum::http::StatusCode::FORBIDDEN);
        }
        let challenge = padded_challenge(2048).await;
        challenge.assert_status_ok();
        let limited = padded_challenge(2048).await;
        limited.assert_status(axum::http::StatusCode::TOO_MANY_REQUESTS);
        assert!(limited.maybe_header("retry-after").is_some());
        assert!(limited.maybe_header("x-principal-sub").is_none());
        challenge.json::<Value>()
    }

    #[tokio::test]
    async fn signed_account_check_sets_the_principal_only_once_without_iam_fallback() {
        let fallback = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503))
            .expect(0)
            .mount(&fallback)
            .await;
        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .expect("fixture browser key");
        let point = pair.public_key_raw();
        let jwk = json!({
            "kty": "EC", "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        });
        let user_id = Uuid::new_v4();
        let reference = URL_SAFE_NO_PAD.encode([7; 32]);
        let consumed = Arc::new(Mutex::new(HashSet::new()));
        let (check, admission) =
            account_check_fixture(&fallback, user_id, &jwk, &reference, consumed.clone());
        let cookie = format!("{SESSION_COOKIE}={reference}");
        let issued = first_challenge_only(&check, &cookie).await;
        let signed = signed_account_proof(
            &pair,
            &jwk,
            issued["nonce"].as_str().expect("fixture nonce"),
        );
        let request = |site| {
            check
                .get(ACCOUNT_PATH)
                .add_header(header::COOKIE, &cookie)
                .add_header("sec-fetch-site", site)
                .add_header("dpop", &signed)
        };
        let cross_site = request("cross-site").await;
        cross_site.assert_status(axum::http::StatusCode::FORBIDDEN);
        assert!(cross_site.maybe_header("x-principal-sub").is_none());
        let allowed = request("same-origin").await;
        allowed.assert_status_ok();
        allowed.assert_header("x-principal-browser-session", "verified");
        allowed.assert_header("x-principal-sub", user_id.to_string());
        allowed.assert_header(
            "x-envoy-auth-headers-to-remove",
            "cookie,dpop,authorization",
        );
        let duplicate = request("same-origin").await;
        duplicate.assert_status(axum::http::StatusCode::FORBIDDEN);
        assert!(duplicate.maybe_header("x-principal-sub").is_none());
        assert!(matches!(
            admission.principal(ISSUER, user_id, Operation::Read).await,
            Err(Refusal::Exhausted(_))
        ));
        assert_eq!(
            consumed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            1
        );
        fallback.verify().await;
    }

    #[tokio::test]
    async fn mutating_browser_check_enforces_payload_hash_and_rejects_tampered_body() {
        let fallback = MockServer::start().await;
        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .expect("fixture browser key");
        let point = pair.public_key_raw();
        let jwk = json!({
            "kty": "EC", "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        });
        let user_id = Uuid::new_v4();
        let reference = URL_SAFE_NO_PAD.encode([9; 32]);
        let consumed = Arc::new(Mutex::new(HashSet::new()));
        let (check, _) =
            account_check_fixture(&fallback, user_id, &jwk, &reference, consumed.clone());
        let cookie = format!("{SESSION_COOKIE}={reference}");
        let target = "/iam/api/auth/password/reset-authenticated";
        let issued = check
            .post(CHALLENGE_PATH)
            .add_header(header::COOKIE, &cookie)
            .add_header("sec-fetch-site", "same-origin")
            .add_header("origin", "https://browser.example.invalid")
            .json(&json!({"operation": "request", "method": "POST", "target": target}))
            .await;
        issued.assert_status_ok();
        let nonce = issued.json::<Value>()["nonce"]
            .as_str()
            .expect("nonce")
            .to_owned();
        let body = br#"{"current_password":"a","new_password":"b"}"#;
        let mut header = Header::new(Algorithm::ES256);
        header.typ = Some("dpop+jwt".into());
        header.jwk = Some(serde_json::from_value(jwk).expect("jwk"));
        let key = EncodingKey::from_ec_pem(pair.serialize_pem().as_bytes()).expect("signer");
        let proof = encode(
            &header,
            &json!({
                "htm": "POST",
                "htu": format!("https://browser.example.invalid{target}"),
                "iat": Utc::now().timestamp(),
                "jti": Uuid::new_v4().simple().to_string(),
                "nonce": nonce,
                "payload_hash": browser_session_proof::sha256_body_claim(body),
            }),
            &key,
        )
        .expect("mutating proof");
        let tampered = check
            .post(target)
            .add_header(header::COOKIE, &cookie)
            .add_header("sec-fetch-site", "same-origin")
            .add_header("origin", "https://browser.example.invalid")
            .add_header("dpop", &proof)
            .bytes(br#"{"current_password":"a","new_password":"c"}"#.as_slice().into())
            .await;
        tampered.assert_status(axum::http::StatusCode::FORBIDDEN);
        let ok = check
            .post(target)
            .add_header(header::COOKIE, &cookie)
            .add_header("sec-fetch-site", "same-origin")
            .add_header("origin", "https://browser.example.invalid")
            .add_header("dpop", &proof)
            .bytes(body.as_slice().into())
            .await;
        ok.assert_status_ok();
        assert_eq!(
            consumed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            1
        );
    }
}
