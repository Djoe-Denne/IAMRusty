//! Closed-profile unit cases. These do not qualify writer admission or browsers.

use super::{
    challenge::{ChallengeKey, SessionBinding},
    check_compact_header, verify_browser_proof, verify_established_browser_proof,
    BrowserProofContext, BrowserPublicKey,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

struct Fixture {
    key: BrowserPublicKey,
    signer: EncodingKey,
    nonce: String,
    nonce_hash: [u8; 32],
    now: DateTime<Utc>,
}

impl Fixture {
    fn new() -> Self {
        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .expect("fixture P-256 key");
        let point = pair.public_key_raw();
        let key = BrowserPublicKey::parse(
            &json!({
                "kty": "EC", "crv": "P-256",
                "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
                "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
                "ext": true, "key_ops": ["verify"],
            })
            .to_string(),
        )
        .expect("fixture public key");
        let nonce = URL_SAFE_NO_PAD.encode([17_u8; 32]);
        Self {
            key,
            signer: EncodingKey::from_ec_pem(pair.serialize_pem().as_bytes())
                .expect("fixture signer"),
            nonce_hash: Sha256::digest(nonce.as_bytes()).into(),
            nonce,
            now: DateTime::from_timestamp(1_800_000_000, 0).expect("fixture time"),
        }
    }

    fn claims(&self) -> Value {
        json!({
            "htm": "GET", "htu": "https://iam.example.invalid/iam/api/browser/account",
            "iat": 1, "jti": "fixture-unpredictable-jti-value", "nonce": self.nonce,
        })
    }

    fn sign(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::ES256);
        header.typ = Some("dpop+jwt".into());
        header.jwk = Some(
            serde_json::from_str(&self.key.to_json().expect("public key JSON"))
                .expect("JOSE public key"),
        );
        encode(&header, claims, &self.signer).expect("fixture signature")
    }

    fn context(&self) -> BrowserProofContext<'_> {
        BrowserProofContext {
            method: "GET",
            uri: "https://iam.example.invalid/iam/api/browser/account",
            nonce_hash: &self.nonce_hash,
            issued_at: self.now,
            expires_at: self.now + Duration::seconds(60),
            now: self.now + Duration::seconds(1),
        }
    }
}

#[test]
fn fresh_nonce_not_client_clock_controls_freshness() {
    let fixture = Fixture::new();
    for iat in [0_u64, 1, u64::MAX] {
        let mut claims = fixture.claims();
        claims["iat"] = json!(iat);
        let verified =
            verify_browser_proof(&fixture.sign(&claims), &fixture.key, &fixture.context())
                .expect("writer nonce remains fresh");
        assert_eq!(verified.nonce_hash(), &fixture.nonce_hash);
    }
}

#[test]
fn established_proof_requires_both_the_browser_signature_and_the_envelope() {
    let fixture = Fixture::new();
    let other = Fixture::new();
    let challenge_key = ChallengeKey::new([2; 32], [3; 16]);
    let context = fixture.context();
    let binding = SessionBinding {
        session_digest: &[4; 32],
        auth_epoch: 7,
        key_thumbprint: &fixture.key.thumbprint_digest().expect("public key digest"),
        operation: "account",
        method: context.method,
        uri: context.uri,
    };
    let verify = |proof: &str| {
        verify_established_browser_proof(proof, &fixture.key, &challenge_key, &binding, context.now)
    };
    let mut claims = fixture.claims();
    assert!(verify(&fixture.sign(&claims)).is_err());
    let challenge = challenge_key
        .issue(&binding, fixture.now)
        .expect("challenge");
    claims["nonce"] = json!(challenge);
    let signed = fixture.sign(&claims);
    let verified = verify(&signed).expect("matching signature and envelope");
    let digest: [u8; 32] = Sha256::digest(challenge.as_bytes()).into();
    assert_eq!(verified.nonce_digest, digest);
    assert!(verify(&other.sign(&claims)).is_err());

    let pending = BrowserProofContext {
        nonce_hash: &digest,
        ..context
    };
    assert!(verify_browser_proof(&signed, &fixture.key, &pending).is_err());
}

#[test]
fn nonce_deadline_is_inclusive_and_never_uses_client_iat() {
    let fixture = Fixture::new();
    let proof = fixture.sign(&fixture.claims());
    let mut context = fixture.context();
    context.now = context.expires_at - Duration::nanoseconds(1);
    assert!(verify_browser_proof(&proof, &fixture.key, &context).is_ok());
    context.now = context.expires_at;
    assert!(verify_browser_proof(&proof, &fixture.key, &context).is_err());
    context.now = context.issued_at - Duration::nanoseconds(1);
    assert!(verify_browser_proof(&proof, &fixture.key, &context).is_err());
    context.now = context.issued_at;
    context.expires_at += Duration::nanoseconds(1);
    assert!(verify_browser_proof(&proof, &fixture.key, &context).is_err());
}

#[test]
fn valid_signatures_cannot_change_nonce_method_uri_or_key() {
    let fixture = Fixture::new();
    for (field, value) in [
        ("htm", json!("POST")),
        (
            "htu",
            json!("https://iam.example.invalid/iam/api/browser/renew"),
        ),
        ("nonce", json!(URL_SAFE_NO_PAD.encode([18_u8; 32]))),
    ] {
        let mut claims = fixture.claims();
        claims[field] = value;
        assert!(
            verify_browser_proof(&fixture.sign(&claims), &fixture.key, &fixture.context()).is_err()
        );
    }
    let other = Fixture::new();
    assert!(verify_browser_proof(
        &fixture.sign(&fixture.claims()),
        &other.key,
        &fixture.context(),
    )
    .is_err());
}

#[test]
fn malformed_time_and_bounded_jti_are_rejected_after_signing() {
    let fixture = Fixture::new();
    for (field, value) in [
        ("iat", json!(-1)),
        ("iat", json!(1.5)),
        ("iat", json!("1")),
        ("iat", Value::Null),
        ("jti", json!("short")),
        ("jti", json!("a".repeat(129))),
        ("jti", json!("contains control\ncharacters")),
        ("nonce", json!(format!("{}=", fixture.nonce))),
    ] {
        let mut claims = fixture.claims();
        claims[field] = value;
        assert!(
            verify_browser_proof(&fixture.sign(&claims), &fixture.key, &fixture.context()).is_err()
        );
    }
}

#[test]
fn public_key_rejects_private_unknown_duplicate_or_alternate_material() {
    let fixture = Fixture::new();
    let public = fixture.key.to_json().expect("fixture JSON");
    for (field, value) in [
        ("d", json!(URL_SAFE_NO_PAD.encode([1_u8; 32]))),
        ("crv", json!("P-384")),
        ("kty", json!("RSA")),
        ("x", json!(URL_SAFE_NO_PAD.encode([1_u8; 31]))),
        ("key_ops", json!(["sign"])),
        ("alg", json!("HS256")),
        ("jku", json!("https://example.invalid/keys")),
    ] {
        let mut input: Value = serde_json::from_str(&public).expect("fixture JWK");
        input[field] = value;
        assert!(BrowserPublicKey::parse(&input.to_string()).is_err());
    }
    let duplicate = public.replacen('{', "{\"kty\":\"EC\",", 1);
    assert!(BrowserPublicKey::parse(&duplicate).is_err());
    assert!(BrowserPublicKey::parse(&" ".repeat(2049)).is_err());
}

#[test]
fn thumbprint_normalizes_only_public_webcrypto_metadata() {
    let fixture = Fixture::new();
    let canonical = fixture.key.to_json().expect("fixture JWK");
    let mut exported: Value = serde_json::from_str(&canonical).expect("fixture JWK");
    exported["ext"] = json!(true);
    exported["key_ops"] = json!(["verify"]);
    assert_eq!(
        fixture.key.thumbprint().expect("canonical thumbprint"),
        BrowserPublicKey::parse(&exported.to_string())
            .expect("public WebCrypto export")
            .thumbprint()
            .expect("normalized thumbprint"),
    );
    let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.as_bytes()));
    assert_eq!(fixture.key.thumbprint().expect("thumbprint"), expected);
}

#[test]
fn altered_or_ambiguous_compact_jws_and_extra_claims_are_rejected() {
    let fixture = Fixture::new();
    let proof = fixture.sign(&fixture.claims());
    let (signed, _) = proof.rsplit_once('.').expect("compact fixture");
    for altered in [
        format!("{proof}.extra"),
        format!("{proof}="),
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode([0_u8; 64])),
        "a".repeat(8193),
    ] {
        assert!(verify_browser_proof(&altered, &fixture.key, &fixture.context()).is_err());
    }
    let mut claims = fixture.claims();
    claims["ath"] = json!("not-an-access-token-profile");
    assert!(
        verify_browser_proof(&fixture.sign(&claims), &fixture.key, &fixture.context()).is_err()
    );
}

#[test]
fn proof_header_enforces_the_jwk_byte_bound_before_signature_validation() {
    let fixture = Fixture::new();
    let key = fixture.key.to_json().expect("public key JSON");
    let compact = |key: &str| {
        let header = format!(r#"{{"typ":"dpop+jwt","alg":"ES256","jwk":{key}}}"#);
        format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(header),
            URL_SAFE_NO_PAD.encode(b"{}"),
            URL_SAFE_NO_PAD.encode([0_u8; 64])
        )
    };
    // This helper checks only compact/profile structure, not the fake signature.
    assert!(check_compact_header(&compact(&key), &fixture.key).is_ok());
    let oversized = key.replacen('{', &format!("{{{}", " ".repeat(2048)), 1);
    assert!(check_compact_header(&compact(&oversized), &fixture.key).is_err());
}

#[test]
fn mutating_dpop_proofs_enforce_sha256_payload_hash_and_zero_writes_on_get() {
    use super::{
        is_mutating_method, requires_replay_ledger_write, sha256_body_claim,
        verify_established_mutating_browser_proof, verify_mutating_browser_proof,
    };
    assert!(!requires_replay_ledger_write("GET"));
    assert!(!requires_replay_ledger_write("HEAD"));
    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        assert!(is_mutating_method(method));
        assert!(requires_replay_ledger_write(method));
    }

    let fixture = Fixture::new();
    let body = br#"{"visibility":"public"}"#;
    let tampered = br#"{"visibility":"private"}"#;
    let ctx = BrowserProofContext {
        method: "PATCH",
        uri: "https://iam.example.invalid/manifesto/api/projects/1",
        nonce_hash: &fixture.nonce_hash,
        issued_at: fixture.now,
        expires_at: fixture.now + Duration::seconds(60),
        now: fixture.now + Duration::seconds(1),
    };
    let mut claims = json!({
        "htm": "PATCH",
        "htu": ctx.uri,
        "iat": 1,
        "jti": "fixture-unpredictable-jti-value",
        "nonce": fixture.nonce,
    });
    // Missing payload_hash fails closed on mutating endpoints.
    assert!(
        verify_mutating_browser_proof(&fixture.sign(&claims), &fixture.key, &ctx, body).is_err()
    );
    // Valid payload_hash passes for exact body and fails for 1-byte tampered body.
    claims["payload_hash"] = json!(sha256_body_claim(body));
    let proof = fixture.sign(&claims);
    assert!(verify_mutating_browser_proof(&proof, &fixture.key, &ctx, body).is_ok());
    assert!(verify_mutating_browser_proof(&proof, &fixture.key, &ctx, tampered).is_err());
    // Established mutating proof verifies challenge + payload_hash together.
    let challenge_key = ChallengeKey::new([9; 32], [8; 16]);
    let thumb = fixture.key.thumbprint_digest().expect("thumb");
    let binding = SessionBinding {
        session_digest: &[7; 32],
        auth_epoch: 1,
        key_thumbprint: &thumb,
        operation: "project_update",
        method: "PATCH",
        uri: ctx.uri,
    };
    let challenge = challenge_key
        .issue(&binding, fixture.now)
        .expect("challenge");
    claims["nonce"] = json!(challenge);
    let est_proof = fixture.sign(&claims);
    assert!(verify_established_mutating_browser_proof(
        &est_proof,
        &fixture.key,
        &challenge_key,
        &binding,
        body,
        ctx.now
    )
    .is_ok());
    assert!(verify_established_mutating_browser_proof(
        &est_proof,
        &fixture.key,
        &challenge_key,
        &binding,
        tampered,
        ctx.now
    )
    .is_err());
    // Non-mutating GET rejects smuggled payload_hash claim.
    let mut get_claims = fixture.claims();
    get_claims["payload_hash"] = json!(sha256_body_claim(b""));
    assert!(
        verify_browser_proof(&fixture.sign(&get_claims), &fixture.key, &fixture.context()).is_err()
    );

    // Boundary payload_hash helper enforces body binding on mutating requests.
    assert!(super::verify_mutating_payload_hash_claim(&proof, "PATCH", body).is_ok());
    assert!(super::verify_mutating_payload_hash_claim(&proof, "PATCH", tampered).is_err());
    assert!(super::verify_mutating_payload_hash_claim(&proof, "GET", body).is_ok());
    let mut missing_hash = claims;
    missing_hash.as_object_mut().unwrap().remove("payload_hash");
    assert!(
        super::verify_mutating_payload_hash_claim(&fixture.sign(&missing_hash), "POST", body)
            .is_err()
    );
}
