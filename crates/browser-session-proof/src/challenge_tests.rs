//! Stateless envelope validity only: no account authority or replay consumption.
use crate::challenge::{ChallengeKey, SessionBinding};
use chrono::{DateTime, Duration, Utc};

const SECRET: [u8; 32] = [0x11; 32];
const GENERATION: [u8; 16] = [0x22; 16];
const SESSION: [u8; 32] = [0x33; 32];
const THUMBPRINT: [u8; 32] = [0x44; 32];
const OTHER_DIGEST: [u8; 32] = [0x55; 32];

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).expect("synthetic challenge timestamp")
}

fn binding() -> SessionBinding<'static> {
    SessionBinding {
        session_digest: &SESSION,
        auth_epoch: 42,
        key_thumbprint: &THUMBPRINT,
        operation: "account",
        method: "GET",
        uri: "https://iam.example.invalid/iam/api/browser/account",
    }
}

fn issue(key: &ChallengeKey) -> String {
    key.issue(&binding(), now())
        .unwrap_or_else(|_| panic!("synthetic challenge issuance must succeed"))
}

#[test]
fn issued_challenge_verifies_with_bounded_deadline_and_stable_replay_digest() {
    let key = ChallengeKey::new(SECRET, GENERATION);
    let nonce = issue(&key);
    let verified = key
        .verify(&binding(), &nonce, now())
        .unwrap_or_else(|_| panic!("issued challenge must verify against its exact binding"));
    assert_eq!(
        verified.issued_at,
        now(),
        "issuance must preserve the supplied time"
    );
    assert!(
        verified.expires_at > verified.issued_at
            && verified.expires_at <= verified.issued_at + Duration::seconds(60),
        "challenge lifetime must be positive and at most sixty seconds"
    );
    let repeated = key
        .verify(&binding(), &nonce, now())
        .unwrap_or_else(|_| panic!("stateless verification must not consume replay authority"));
    assert_eq!(
        repeated.nonce_digest, verified.nonce_digest,
        "the same envelope must identify the same replay entry"
    );
    assert_eq!(repeated.issued_at, verified.issued_at);
    assert_eq!(repeated.expires_at, verified.expires_at);
}

#[test]
fn challenge_refuses_before_issue_and_at_exact_expiry() {
    let key = ChallengeKey::new(SECRET, GENERATION);
    let nonce = issue(&key);
    let verified = key
        .verify(&binding(), &nonce, now())
        .unwrap_or_else(|_| panic!("time-boundary control must verify"));
    assert!(
        key.verify(
            &binding(),
            &nonce,
            verified.issued_at - Duration::seconds(1)
        )
        .is_err(),
        "a challenge must not verify before its issuance"
    );
    assert!(
        key.verify(
            &binding(),
            &nonce,
            verified.expires_at - Duration::nanoseconds(1)
        )
        .is_ok(),
        "the challenge remains valid immediately before expiry"
    );
    assert!(
        key.verify(&binding(), &nonce, verified.expires_at).is_err(),
        "the expiry boundary is exclusive"
    );
    assert!(
        key.verify(
            &binding(),
            &nonce,
            verified.expires_at + Duration::seconds(1)
        )
        .is_err(),
        "an expired challenge must remain refused"
    );
}

#[test]
fn challenge_refuses_each_independent_binding_substitution() {
    let key = ChallengeKey::new(SECRET, GENERATION);
    let nonce = issue(&key);
    for (component, changed) in [
        (
            "session digest",
            SessionBinding {
                session_digest: &OTHER_DIGEST,
                ..binding()
            },
        ),
        (
            "account epoch",
            SessionBinding {
                auth_epoch: 43,
                ..binding()
            },
        ),
        (
            "key thumbprint",
            SessionBinding {
                key_thumbprint: &OTHER_DIGEST,
                ..binding()
            },
        ),
        (
            "operation",
            SessionBinding {
                operation: "renew",
                ..binding()
            },
        ),
        (
            "method",
            SessionBinding {
                method: "POST",
                ..binding()
            },
        ),
        (
            "URI",
            SessionBinding {
                uri: "https://iam.example.invalid/iam/api/browser/renew",
                ..binding()
            },
        ),
    ] {
        assert!(
            key.verify(&changed, &nonce, now()).is_err(),
            "changing only {component} must invalidate the challenge"
        );
    }
    assert!(
        key.verify(&binding(), &nonce, now()).is_ok(),
        "binding refusals must not alter the original stateless challenge"
    );
}

#[test]
fn challenge_refuses_other_secret_or_generation() {
    let key = ChallengeKey::new(SECRET, GENERATION);
    let nonce = issue(&key);
    for (component, other) in [
        ("secret", ChallengeKey::new([0x66; 32], GENERATION)),
        ("generation", ChallengeKey::new(SECRET, [0x77; 16])),
    ] {
        assert!(
            other.verify(&binding(), &nonce, now()).is_err(),
            "changing only the challenge {component} must invalidate the envelope"
        );
    }
    assert!(
        key.verify(&binding(), &nonce, now()).is_ok(),
        "the original secret and generation must still verify"
    );
}

#[test]
fn challenge_refuses_noncanonical_and_oversized_malformed_input() {
    let key = ChallengeKey::new(SECRET, GENERATION);
    let nonce = issue(&key);
    for malformed in [
        String::new(),
        "not a challenge".to_owned(),
        format!(" {nonce}"),
        format!("{nonce} "),
        format!("{nonce}\n"),
        format!("{nonce}="),
        "A".repeat(1024 * 1024),
    ] {
        assert!(
            key.verify(&binding(), &malformed, now()).is_err(),
            "malformed or noncanonical envelope must be refused"
        );
    }
    assert!(
        key.verify(&binding(), &nonce, now()).is_ok(),
        "malformed inputs must not invalidate an unchanged valid envelope"
    );
}
