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
    challenge::{ChallengeKey, SessionBinding},
    reference::{session_digest, SESSION_COOKIE},
    replay::ReplayLedger,
    verify_established_browser_proof, BrowserPublicKey,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(super) const CHALLENGE_PATH: &str = "/iam/api/browser/session-challenge";
pub(super) const ACCOUNT_PATH: &str = "/iam/api/browser/account";
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) struct BrowserEdge {
    origin: String,
    key: ChallengeKey,
    ledger: ReplayLedger,
    fallback: BrowserFallback,
    slots: tokio::sync::Semaphore,
}

impl BrowserEdge {
    pub(super) fn from_env(
        fallback: Option<BrowserFallback>,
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
        let ledger = ReplayLedger::from_dsn(&dsn).map_err(|_| "invalid replay DSN")?;
        let fallback = fallback.ok_or("browser admission requires the reserved IAM fallback")?;
        Ok(Some(Self {
            origin,
            key: ChallengeKey::new(secret, *generation.as_bytes()),
            ledger,
            fallback,
            slots: tokio::sync::Semaphore::new(32),
        }))
    }

    pub(super) async fn account(
        &self,
        replica: &ReplicaAdmission,
        platform_issuer: &str,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        digest: [u8; 32],
    ) -> Result<(BrowserSession, bool), StatusCode> {
        if *method != Method::GET || uri.path() != ACCOUNT_PATH || uri.query().is_some() {
            return Err(DENIED);
        }
        if headers.contains_key(header::AUTHORIZATION) {
            return Err(DENIED);
        }
        self.check_origin(headers, false)?;
        let signed_proof = one_header(headers, "dpop")?.ok_or(DENIED)?;
        let _slot = self.slots.try_acquire().map_err(|_| UNAVAILABLE)?;

        let (session, proof) = self
            .live_session(replica, platform_issuer, digest, false)
            .await?;
        let key = BrowserPublicKey::parse(&session.public_jwk).map_err(|_| UNAVAILABLE)?;
        let thumbprint = key.thumbprint_digest().map_err(|_| UNAVAILABLE)?;
        let uri = format!("{}{}", self.origin, ACCOUNT_PATH);
        let binding = Operation::Account.binding(&digest, &session, &thumbprint, &uri);
        let challenge =
            verify_established_browser_proof(signed_proof, &key, &self.key, &binding, Utc::now())
                .map_err(|_| DENIED)?;
        if !self
            .ledger
            .consume(&digest, &challenge)
            .await
            .map_err(|_| UNAVAILABLE)?
        {
            return Err(DENIED);
        }
        let now = Utc::now();
        if !session.unexpired(now) || now < challenge.issued_at || now >= challenge.expires_at {
            return Err(DENIED);
        }
        if proof.is_some_and(|proof| !replica.proof_still_valid(proof)) {
            return Err(UNAVAILABLE);
        }
        Ok((session, proof.is_some()))
    }

    pub(super) async fn issue(
        &self,
        replica: &ReplicaAdmission,
        platform_issuer: &str,
        uri: &Uri,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, StatusCode> {
        if uri.query().is_some() || headers.contains_key(header::AUTHORIZATION) {
            return Err(DENIED);
        }
        if !one_header(headers, "content-type")?
            .and_then(|value| value.split(';').next())
            .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
        {
            return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
        self.check_origin(headers, true)?;
        let request: ChallengeRequest =
            serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)?;
        let digest = request_digest(headers)?.ok_or(DENIED)?;
        let _slot = self.slots.try_acquire().map_err(|_| UNAVAILABLE)?;
        let confirming_logout = matches!(request.operation, Operation::Logout);
        let (session, proof) = self
            .live_session(replica, platform_issuer, digest, confirming_logout)
            .await?;
        let key = BrowserPublicKey::parse(&session.public_jwk).map_err(|_| UNAVAILABLE)?;
        let thumbprint = key.thumbprint_digest().map_err(|_| UNAVAILABLE)?;
        let uri = format!("{}{}", self.origin, request.operation.path());
        let binding = request
            .operation
            .binding(&digest, &session, &thumbprint, &uri);
        let now = Utc::now();
        let nonce = self.key.issue(&binding, now).map_err(|_| UNAVAILABLE)?;
        if proof.is_some_and(|proof| !replica.proof_still_valid(proof)) {
            return Err(UNAVAILABLE);
        }
        if !session.usable_for(Utc::now(), confirming_logout) {
            return Err(DENIED);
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

pub(super) fn response_policy(response: &mut Response) {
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

pub(super) fn request_digest(headers: &HeaderMap) -> Result<Option<[u8; 32]>, StatusCode> {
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeRequest {
    operation: Operation,
}

#[derive(Serialize)]
struct ChallengeReply {
    nonce: String,
    key_id: String,
    server_time: i64,
    expires_in: u8,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Operation {
    Account,
    Renew,
    Logout,
}

impl Operation {
    fn path(self) -> &'static str {
        match self {
            Self::Account => ACCOUNT_PATH,
            Self::Renew => "/iam/api/browser/renew",
            Self::Logout => "/iam/api/browser/logout",
        }
    }

    fn binding<'a>(
        self,
        digest: &'a [u8; 32],
        session: &BrowserSession,
        thumbprint: &'a [u8; 32],
        uri: &'a str,
    ) -> SessionBinding<'a> {
        let (operation, method) = match self {
            Self::Account => ("account", "GET"),
            Self::Renew => ("renew", "POST"),
            Self::Logout => ("logout", "POST"),
        };
        SessionBinding {
            session_digest: digest,
            auth_epoch: session.auth_epoch,
            key_thumbprint: thumbprint,
            operation,
            method,
            uri,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{request_digest, BrowserEdge, SESSION_COOKIE, UNAVAILABLE};
    use crate::iam_fallback::BrowserFallback;
    use crate::replica_proof::{
        BrowserSession, BrowserSnapshot, Proof, ReplicaAdmission, ReplicaSource, Snapshot,
    };
    use axum::http::{header, HeaderMap, HeaderValue};
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use browser_session_proof::{challenge::ChallengeKey, replay::ReplayLedger};
    use chrono::{TimeDelta, Utc};
    use sha2::{Digest, Sha256};
    use std::{
        sync::{Arc, RwLock},
        time::Duration,
    };
    use uuid::Uuid;
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

    const ISSUER: &str = "https://browser.example.invalid/iam";

    struct SessionFixture {
        proof: Proof,
        user_id: Uuid,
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
                        public_jwk: "{}".into(),
                        expires_at: now + TimeDelta::hours(12),
                        idle_expires_at: now + TimeDelta::minutes(30),
                    },
                    false,
                )),
            })
        }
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
                HeaderValue::from_static("test-capability"),
            ),
            slots: tokio::sync::Semaphore::new(1),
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
            source: Arc::new(SessionFixture { proof, user_id }),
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
}
