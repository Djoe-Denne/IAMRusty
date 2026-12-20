use super::{
    create_prefixed_router, create_router, directory_form, protect_response, same_origin, Exchange,
    Publication, Rejection,
};
use async_trait::async_trait;
use axum::{
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Redirect},
    Router,
};
use axum_test::TestServer;
use readiness::ReadinessProbe;
use rustycog::command::CommandError;
use rustycog::{
    command::GenericCommandService,
    config::CommandConfig,
    http::{AppState, UserIdExtractor},
    permission::InMemoryPermissionChecker,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};
use uuid::Uuid;
use work_connect_application::{command::CommandRegistryFactory, Bridge};
use work_connect_domain::{
    digest,
    port::{
        repository::TransactionRepository, Authenticator, Evidence, Redirect as Upstream, Signer,
    },
    Connection, Failure, Transaction,
};

#[test]
fn only_the_directory_form_keeps_the_origin_for_native_posts() -> Result<(), &'static str> {
    let mut page =
        directory_form(String::new(), CALLBACK).map_err(|_| "registered callback rejected")?;
    protect_response(&mut page);
    assert_eq!(page.headers()[header::REFERRER_POLICY], "strict-origin");
    for unsafe_source in [
        "http://app.example/callback",
        "https://*.example/callback",
        "https://app.example/cb; script-src *",
        "https://app.example/cb,https://other.example",
    ] {
        assert!(directory_form(String::new(), unsafe_source).is_err());
    }
    for mut response in [
        Redirect::to("https://client.example/callback").into_response(),
        Rejection::InvalidRequest.into_response(),
    ] {
        protect_response(&mut response);
        assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }

    let origin = "https://login.example";
    let mut headers = HeaderMap::new();
    assert!(!same_origin(&headers, origin));
    for value in ["null", "https://other.example", origin] {
        headers.insert(header::ORIGIN, HeaderValue::from_static(value));
        assert_eq!(same_origin(&headers, origin), value == origin);
    }
    headers.append(header::ORIGIN, HeaderValue::from_static(origin));
    assert!(!same_origin(&headers, origin));
    Ok(())
}

#[test]
fn exchange_distinguishes_unsupported_incomplete_and_conflicting_requests() {
    let mut headers = HeaderMap::new();
    let exchange = || Exchange {
        grant_type: "authorization_code".into(),
        code: work_connect_domain::digest("code"),
        redirect_uri: "https://client.example/callback".into(),
        code_verifier: work_connect_domain::digest("proof"),
        ..Exchange::default()
    };
    let request = |data: Exchange, headers: &HeaderMap| data.command("east".into(), headers);
    assert!(matches!(
        request(exchange(), &headers),
        Err(Rejection::InvalidClient)
    ));
    headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic !"));
    assert!(matches!(
        request(exchange(), &headers),
        Err(Rejection::InvalidClient)
    ));
    let basic = HeaderValue::from_static("Basic Y2xpZW50OnNlY3JldA==");
    headers.insert(header::AUTHORIZATION, basic.clone());
    assert!(request(exchange(), &headers).is_ok());
    let unsupported = serde_json::from_value::<Exchange>(
        json!({"grant_type":"refresh_token", "refresh_token":"unused"}),
    );
    assert!(matches!(
        unsupported.map(|data| request(data, &headers)),
        Ok(Err(Rejection::UnsupportedGrantType))
    ));
    assert_eq!(
        Rejection::UnsupportedGrantType.status_and_code(),
        (StatusCode::BAD_REQUEST, "unsupported_grant_type")
    );
    let mut incomplete = exchange();
    incomplete.code.clear();
    let mut conflicting = exchange();
    conflicting.client_secret = Some("second".into());
    for data in [incomplete, conflicting] {
        assert!(matches!(
            request(data, &headers),
            Err(Rejection::InvalidRequest)
        ));
    }
    headers.append(header::AUTHORIZATION, basic);
    assert!(matches!(
        request(exchange(), &headers),
        Err(Rejection::InvalidRequest)
    ));
}

#[test]
fn only_failed_client_authentication_challenges_and_reasons_are_not_echoed() {
    for (error, status, code) in [
        (
            CommandError::validation("invalid_client", "private"),
            StatusCode::UNAUTHORIZED,
            "invalid_client",
        ),
        (
            CommandError::validation("invalid_grant", "private"),
            StatusCode::BAD_REQUEST,
            "invalid_grant",
        ),
        (
            CommandError::validation("private", "private"),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            CommandError::infrastructure("private", "private"),
            StatusCode::SERVICE_UNAVAILABLE,
            "temporarily_unavailable",
        ),
    ] {
        let rejection = Rejection::from(error);
        assert_eq!(rejection.status_and_code(), (status, code));
        let response = rejection.into_response();
        assert_eq!(response.status(), status);
        let challenge = response.headers().get(header::WWW_AUTHENTICATE);
        if status == StatusCode::UNAUTHORIZED {
            assert_eq!(
                challenge,
                Some(&HeaderValue::from_static("Basic realm=\"WorkConnect\""))
            );
        } else {
            assert!(challenge.is_none());
        }
    }
}

const CALLBACK: &str = "https://app.example.org/callback";
const ENCODED_CALLBACK: &str = "https%3A%2F%2Fapp.example.org%2Fcallback";

#[derive(Default)]
struct Pending(Mutex<HashMap<String, Transaction>>);

#[async_trait]
impl TransactionRepository for Pending {
    async fn insert(&self, key: &str, value: Transaction) -> Result<(), Failure> {
        let previous = self
            .0
            .lock()
            .map_err(|_| Failure::Unavailable)?
            .insert(key.into(), value);
        assert!(previous.is_none());
        Ok(())
    }

    async fn take(&self, key: &str) -> Result<Transaction, Failure> {
        self.0
            .lock()
            .map_err(|_| Failure::Unavailable)?
            .remove(key)
            .ok_or(Failure::Denied)
    }
}

struct Peer {
    saml: bool,
}

#[async_trait]
impl Authenticator for Peer {
    async fn start(&self, _: &str) -> Result<Option<Upstream>, Failure> {
        Ok(self.saml.then(|| Upstream {
            location: "https://idp.example/login".into(),
            pending: "request".into(),
        }))
    }

    async fn authenticate(&self, _: Option<String>, proof: Evidence) -> Result<String, Failure> {
        match proof {
            Evidence::Assertion { response, .. } if self.saml && response == "signed" => {
                Ok("member".into())
            }
            Evidence::Directory(user, password) if user == "alex" && password == "synthetic" => {
                Ok("directory-id".into())
            }
            _ => Err(Failure::Denied),
        }
    }
}

#[async_trait]
impl Signer for Peer {
    fn jwks(&self) -> &'static str {
        "{}"
    }

    async fn sign(
        &self,
        _: &Connection,
        subject: String,
        _: String,
        _: String,
    ) -> Result<String, Failure> {
        Ok(subject)
    }
}

fn router() -> Router {
    router_with_protocol(false)
}

fn router_with_protocol(saml: bool) -> Router {
    let bridge = Bridge::new(
        Connection {
            organization: Uuid::from_u128(1),
            issuer: "https://login.example/east".into(),
            client_id: "client".into(),
            redirect_uri: CALLBACK.into(),
            test_redirect_uri: None,
            signup_redirect_uri: None,
        },
        "synthetic",
        Arc::new(Peer { saml }),
        Arc::new(Pending::default()),
        Arc::new(Peer { saml }),
    );
    let (registry, metrics) = CommandRegistryFactory::create_work_connect_registry(
        BTreeMap::from([("east".to_owned(), bridge)]),
        None,
        None,
        &CommandConfig::default(),
    );
    let state = AppState::new(
        Arc::new(GenericCommandService::new(Arc::new(registry))),
        UserIdExtractor::from_inline_jwks(r#"{"keys":[]}"#, None).expect("static empty jwks"),
        Arc::new(InMemoryPermissionChecker::new()),
    );
    create_router(
        state,
        vec![(
            "east".to_owned(),
            Publication {
                issuer: "https://login.example/east".into(),
                jwks: "{}".into(),
            },
        )],
        "https://login.example",
        metrics,
    )
}

fn server() -> TestServer {
    TestServer::new(router()).expect("test server")
}

#[tokio::test]
async fn protocol_and_metrics_routes_propagate_correlation_in_both_mounts() {
    let standalone = create_prefixed_router(
        router(),
        Arc::new(ReadinessProbe::new("work-connect-service")),
    );
    for app in [
        standalone,
        Router::new().nest(super::SERVICE_PREFIX, router()),
    ] {
        let server = TestServer::new(app).expect("test server");
        for endpoint in ["/metrics", "/east/.well-known/openid-configuration"] {
            let path = format!("{}{endpoint}", super::SERVICE_PREFIX);
            let response = server
                .get(&path)
                .add_header("x-correlation-id", "work-connect-http-test")
                .await;
            assert_eq!(response.status_code(), StatusCode::OK, "{path}");
            assert_eq!(
                response.headers().get("x-correlation-id"),
                Some(&HeaderValue::from_static("work-connect-http-test")),
                "{path}"
            );
        }
    }
}

#[tokio::test]
async fn token_body_limit_rejects_oversized_form_before_parsing() {
    let server = server();
    let fields = "grant_type=authorization_code&redirect_uri=https%3A%2F%2Fapp.example.org%2Fcallback&code_verifier=proof&code=";
    for (size, status, error) in [
        (8192, StatusCode::UNAUTHORIZED, "invalid_client"),
        (8193, StatusCode::BAD_REQUEST, "invalid_request"),
    ] {
        let body = format!("{fields}{}", "x".repeat(size - fields.len()));
        let response = server
            .post("/east/token")
            .content_type("application/x-www-form-urlencoded")
            .bytes(axum::body::Bytes::from(body))
            .await;
        assert_eq!(response.status_code(), status, "body length {size}");
        assert_eq!(
            response.json::<serde_json::Value>(),
            json!({ "error": error })
        );
    }
}

fn authorize_path(state: &str, response_type: &str, redirect_uri: &str) -> String {
    format!(
        "/east/authorize?client_id=client&redirect_uri={redirect_uri}&response_type={response_type}&scope=openid&state={state}&nonce={}&code_challenge={}&code_challenge_method=S256",
        digest("nonce"),
        digest("verifier")
    )
}

fn directory_tab(response: &axum_test::TestResponse) -> (String, String) {
    assert_eq!(response.status_code(), StatusCode::OK);
    let html = response.text();
    let attempt = html
        .split_once(r#"type="hidden" name="attempt" value=""#)
        .and_then(|(_, tail)| tail.split_once('"'))
        .expect("hidden directory attempt")
        .0;
    let binding = response.headers()[header::SET_COOKIE]
        .to_str()
        .expect("cookie");
    let (cookie, attributes) = binding.split_once(';').expect("binding attributes");
    let (name, handle) = cookie.split_once('=').expect("binding value");
    assert_eq!(name, format!("__Host-work-east.{attempt}"));
    assert!(work_connect_domain::is_digest(attempt));
    assert!(!html.contains(handle));
    for attribute in [
        "HttpOnly",
        "Secure",
        "Path=/",
        "Max-Age=300",
        "SameSite=Strict",
    ] {
        assert!(attributes.split(';').any(|item| item.trim() == attribute));
    }
    (attempt.to_owned(), cookie.to_owned())
}

fn directory_post(server: &TestServer, cookies: &str, body: String) -> axum_test::TestRequest {
    server
        .post("/east/ldap")
        .add_header(header::ORIGIN, "https://login.example")
        .add_header(header::COOKIE, cookies)
        .content_type("application/x-www-form-urlencoded")
        .bytes(axum::body::Bytes::from(body))
}

#[tokio::test]
async fn saml_posts_select_and_clear_their_own_browser_binding() {
    let server = TestServer::new(router_with_protocol(true)).unwrap();
    let mut attempts = Vec::new();
    for state in ["first", "second"] {
        let response = server
            .get(&authorize_path(state, "code", ENCODED_CALLBACK))
            .await;
        assert_eq!(response.status_code(), StatusCode::SEE_OTHER);
        let binding = response.headers()[header::SET_COOKIE].to_str().unwrap();
        let (cookie, flags) = binding.split_once(';').unwrap();
        let (name, handle) = cookie.split_once('=').unwrap();
        let selector = digest(handle);
        assert_eq!(name, format!("__Host-work-east.{selector}"));
        assert!(
            flags.contains("HttpOnly")
                && flags.contains("Secure")
                && flags.contains("SameSite=None")
        );
        assert!(!response.headers()[header::LOCATION]
            .to_str()
            .unwrap()
            .contains(handle));
        attempts.push((state, selector, cookie.to_owned()));
    }
    let cookies = format!("{}; {}", attempts[0].2, attempts[1].2);
    let post = |binding: &str, body: String| {
        server
            .post("/east/acs")
            .add_header(header::COOKIE, binding)
            .content_type("application/x-www-form-urlencoded")
            .bytes(axum::body::Bytes::from(body))
    };
    let selector = &attempts[0].1;
    for invalid in [
        "SAMLResponse=signed".to_owned(),
        "SAMLResponse=signed&RelayState=bad".to_owned(),
        format!("SAMLResponse=signed&RelayState={selector}&RelayState={selector}"),
    ] {
        assert_eq!(
            post(&cookies, invalid).await.status_code(),
            StatusCode::BAD_REQUEST
        );
    }
    let body = format!("SAMLResponse=signed&RelayState={selector}");
    assert_eq!(
        post(&attempts[1].2, body.clone()).await.status_code(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post(&format!("{cookies}; {}", attempts[0].2), body)
            .await
            .status_code(),
        StatusCode::BAD_REQUEST
    );
    for (state, selector, _) in attempts.into_iter().rev() {
        let body = format!("SAMLResponse=signed&RelayState={selector}");
        let response = post(&cookies, body.clone()).await;
        assert_eq!(response.status_code(), StatusCode::SEE_OTHER);
        assert!(response.headers()[header::LOCATION]
            .to_str()
            .unwrap()
            .starts_with(&format!("{CALLBACK}?state={state}&code=")));
        let cleared = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cleared.starts_with(&format!("__Host-work-east.{selector}=;")));
        assert!(cleared.contains("Max-Age=0"));
        assert_eq!(
            post(&cookies, body).await.status_code(),
            StatusCode::BAD_REQUEST
        );
    }
}

#[tokio::test]
async fn concurrent_directory_tabs_clear_only_their_own_binding() {
    let server = server();
    for cancel_first in [true, false] {
        let (first, a) = directory_tab(
            &server
                .get(&authorize_path("first", "code", ENCODED_CALLBACK))
                .await,
        );
        let (second, b) = directory_tab(
            &server
                .get(&authorize_path("second", "code", ENCODED_CALLBACK))
                .await,
        );
        assert_ne!(first, second);
        let both = format!("{b}; {a}");
        for (state, attempt, cookies, cancel) in [
            ("first", first, &both, cancel_first),
            ("second", second, &b, !cancel_first),
        ] {
            let fields = if cancel {
                "action=cancel"
            } else {
                "action=login&user=alex&password=synthetic"
            };
            let response =
                directory_post(&server, cookies, format!("attempt={attempt}&{fields}")).await;
            assert_eq!(response.status_code(), StatusCode::SEE_OTHER);
            let location = response.headers()[header::LOCATION]
                .to_str()
                .expect("callback");
            if cancel {
                assert_eq!(
                    location,
                    format!("{CALLBACK}?state={state}&error=access_denied")
                );
            } else {
                assert!(location.starts_with(&format!("{CALLBACK}?state={state}&code=")));
            }
            let clears = response.headers().get_all(header::SET_COOKIE);
            assert_eq!(clears.iter().count(), 1);
            let clear = clears
                .iter()
                .next()
                .expect("expiry")
                .to_str()
                .expect("cookie");
            assert!(clear.starts_with(&format!("__Host-work-east.{attempt}=;")));
            assert!(clear.contains("Max-Age=0"));
        }
    }
}

#[tokio::test]
async fn invalid_directory_binding_or_oversize_never_consumes_the_selected_tab() {
    let server = server();
    let (attempt, a) = directory_tab(
        &server
            .get(&authorize_path("first", "code", ENCODED_CALLBACK))
            .await,
    );
    let (_, b) = directory_tab(
        &server
            .get(&authorize_path("second", "code", ENCODED_CALLBACK))
            .await,
    );
    let (name, _) = a.split_once('=').expect("first binding");
    let (_, other) = b.split_once('=').expect("second binding");
    let fields = format!("action=cancel&attempt={attempt}&user=");
    let exact = format!("{fields}{}", "x".repeat(8192 - fields.len()));
    for (cookies, body) in [
        (format!("{name}={other}"), fields.clone()),
        (b, fields.clone()),
        (format!("{a}; {a}"), fields),
        (a.clone(), "action=cancel".to_owned()),
        (a.clone(), format!("{exact}x")),
    ] {
        let response = directory_post(&server, &cookies, body).await;
        assert_eq!(response.status_code(), StatusCode::BAD_REQUEST);
        assert!(response.headers().get(header::SET_COOKIE).is_none());
        assert!(response.headers().get(header::LOCATION).is_none());
    }
    let response = directory_post(&server, &a, exact).await;
    assert_eq!(response.status_code(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn authorize_error_redirects_only_to_the_registered_callback() {
    let server = server();
    let response = server
        .get(&authorize_path("opaque1", "token", ENCODED_CALLBACK))
        .await;
    assert_eq!(response.status_code(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION]
            .to_str()
            .expect("location"),
        "https://app.example.org/callback?state=opaque1&error=unsupported_response_type"
    );
    assert!(response.headers().get(header::SET_COOKIE).is_none());

    let response = server
        .get(&authorize_path("", "code", ENCODED_CALLBACK))
        .await;
    assert_eq!(response.status_code(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION]
            .to_str()
            .expect("location"),
        "https://app.example.org/callback?state=&error=invalid_request"
    );
    assert!(response.headers().get(header::SET_COOKIE).is_none());

    let long_state = "a".repeat(600);
    let response = server
        .get(&authorize_path(&long_state, "code", ENCODED_CALLBACK))
        .await;
    assert_eq!(response.status_code(), StatusCode::SEE_OTHER);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    let location = response.headers()[header::LOCATION]
        .to_str()
        .expect("location");
    let parsed = url::Url::parse(location).expect("redirect url");
    let fields: HashMap<_, _> = parsed.query_pairs().collect();
    assert_eq!(fields["state"], long_state);
    assert_eq!(fields["error"], "invalid_request");
}

#[tokio::test]
async fn authorize_never_redirects_to_unvalidated_targets() -> Result<(), header::ToStrError> {
    let server = server();
    let evil = authorize_path("opaque1", "code", "https%3A%2F%2Fevil.example%2Fcallback");
    let response = server.get(&evil).await;
    assert_eq!(response.status_code(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get(header::LOCATION).is_none());
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    assert!(!response.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()?
        .contains("evil.example"));
    let body: serde_json::Value = response.json();
    assert_eq!(body["error"], "invalid_request");

    let absent_state = format!(
        "/east/authorize?client_id=client&redirect_uri={ENCODED_CALLBACK}&response_type=code&scope=openid&nonce={}&code_challenge={}&code_challenge_method=S256",
        digest("nonce"),
        digest("verifier")
    );
    let response = server.get(&absent_state).await;
    assert_eq!(response.status_code(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get(header::LOCATION).is_none());

    let response = server
        .get(&authorize_path("opaque1", "code", ENCODED_CALLBACK))
        .await;
    assert_eq!(response.status_code(), StatusCode::OK);
    assert!(response.headers().get(header::SET_COOKIE).is_some());
    assert!(response.text().contains("Work username"));
    let csp = response.headers()[header::CONTENT_SECURITY_POLICY].to_str()?;
    assert!(csp.contains("form-action 'self' https://app.example.org/callback;"));
    assert!(!csp.contains("opaque1"));
    Ok(())
}

#[tokio::test]
async fn metrics_scrape_reflects_executed_commands_without_cache_or_secrets() {
    let server = server();
    let valid = server
        .get(&authorize_path("opaque1", "code", ENCODED_CALLBACK))
        .await;
    assert_eq!(valid.status_code(), StatusCode::OK);
    let rejected = server
        .get(&authorize_path("opaque1", "token", ENCODED_CALLBACK))
        .await;
    assert_eq!(rejected.status_code(), StatusCode::SEE_OTHER);
    let token = server
        .post("/east/token")
        .add_header(header::AUTHORIZATION, "Basic Y2xpZW50Ondyb25n")
        .content_type("application/x-www-form-urlencoded")
        .bytes(axum::body::Bytes::from(
            "grant_type=authorization_code&code=abc&redirect_uri=https%3A%2F%2Fapp.example.org%2Fcallback&code_verifier=xyz",
        ))
        .await;
    assert_eq!(token.status_code(), StatusCode::UNAUTHORIZED);
    let scrape = server.get("/metrics").await;
    assert_eq!(scrape.status_code(), StatusCode::OK);
    assert_eq!(
        scrape.headers()[header::CONTENT_TYPE]
            .to_str()
            .expect("content type"),
        "text/plain; version=0.0.4; charset=utf-8"
    );
    let body = scrape.text();
    assert!(
        body.contains("work_connect_commands_total{command_type=\"begin_authorization\",outcome=\"success\"} 2\n"),
        "{body}"
    );
    assert!(
        body.contains("work_connect_commands_total{command_type=\"redeem_authorization_code\",outcome=\"failure\"} 1\n"),
        "{body}"
    );
    assert!(
        body.contains("work_connect_command_duration_milliseconds_count{command_type=\"begin_authorization\"} 2\n"),
        "{body}"
    );
    assert!(
        body.contains("work_connect_command_duration_milliseconds_count{command_type=\"redeem_authorization_code\"} 1\n"),
        "{body}"
    );
    assert!(
        body.contains(
            "work_connect_command_duration_milliseconds_sum{command_type=\"begin_authorization\"}"
        ),
        "{body}"
    );
    assert!(
        !body.contains("opaque1") && !body.contains("synthetic") && !body.contains("wrong"),
        "{body}"
    );
    assert_eq!(
        scrape.headers()[header::CACHE_CONTROL]
            .to_str()
            .expect("cache-control"),
        "no-store"
    );
    assert_eq!(
        scrape.headers()[header::PRAGMA].to_str().expect("pragma"),
        "no-cache"
    );
}
