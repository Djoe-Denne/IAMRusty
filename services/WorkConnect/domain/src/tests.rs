use super::{digest, valid_state, Authorization, Connection, Uuid};

fn connection() -> Connection {
    Connection {
        organization: Uuid::from_u128(1),
        issuer: "https://work.example.org/work-connect/east".into(),
        client_id: "east".into(),
        redirect_uri: "https://app.example.org/callback".into(),
        test_redirect_uri: None,
        signup_redirect_uri: None,
    }
}

fn request() -> Authorization {
    Authorization {
        client_id: "east".into(),
        redirect_uri: "https://app.example.org/callback".into(),
        response_type: "code".into(),
        scope: "openid".into(),
        state: "opaque".into(),
        nonce: digest("nonce"),
        code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".into(),
        code_challenge_method: "S256".into(),
    }
}

#[test]
fn signup_is_opt_in_and_does_not_relax_callback_or_pkce_checks() {
    let mut client = connection();
    let mut signup = request();
    signup.redirect_uri = "https://app.example.org/signup-callback".into();
    assert!(!client.accepts(&signup));
    client.test_redirect_uri = Some("https://app.example.org/test-callback".into());
    assert!(!client.accepts(&signup));
    client.signup_redirect_uri = Some(signup.redirect_uri.clone());
    assert!(client.accepts(&signup));
    let test = client.test_redirect_uri.take();
    assert!(!client.accepts(&signup));
    client.test_redirect_uri = test;
    signup.code_challenge_method = "plain".into();
    assert!(!client.accepts(&signup));
    signup.code_challenge_method = "S256".into();
    signup.redirect_uri.push_str("?extra=true");
    assert!(!client.accepts(&signup));
}

#[test]
fn refuse_misdirected_or_unbound_logins() {
    let client = connection();
    assert!(client.accepts(&request()));
    let mut other = request();
    other.redirect_uri.push_str("/other");
    assert!(!client.accepts(&other));
    let mut weak = request();
    weak.code_challenge_method = "plain".into();
    assert!(!client.accepts(&weak));
    assert!(!client.accepts(&Authorization {
        nonce: String::new(),
        ..request()
    }));
    assert!(!client.accepts(&Authorization {
        scope: "openid admin".into(),
        ..request()
    }));
}

#[test]
fn same_directory_id_never_crosses_authorities() {
    let first = connection().subject("directory-id");
    assert_ne!(first, connection().subject("other-directory-id"));
    let mut other = connection();
    other.organization = Uuid::from_u128(2);
    assert_ne!(first, other.subject("directory-id"));
    other = connection();
    other.issuer.push_str("west");
    assert_ne!(first, other.subject("directory-id"));
    assert_eq!(first, connection().subject("directory-id"));
}

#[test]
fn verifier_matches_rfc_7636_appendix_b_only() {
    let attempt = request();
    assert!(attempt.matches_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"));
    assert!(!attempt.matches_verifier("eBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"));
    assert!(!Authorization {
        code_challenge: digest("short"),
        ..attempt
    }
    .matches_verifier("short"));
}

#[test]
fn state_admission_bounds_visible_ascii() {
    assert!(valid_state("opaque=1&extra"));
    assert!(valid_state(&"a".repeat(512)));
    assert!(!valid_state(""));
    assert!(!valid_state(&"a".repeat(513)));
    assert!(!valid_state("a b"));
    assert!(!valid_state("é"));
}
