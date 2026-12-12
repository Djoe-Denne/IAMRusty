use super::{directory_form, protect_response, same_origin, Exchange, Rejection};
use axum::{
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Redirect},
};
use rustycog::command::CommandError;
use serde_json::json;

#[test]
fn only_the_directory_form_keeps_the_origin_for_native_posts() {
    let mut page = directory_form(String::new());
    protect_response(&mut page);
    assert_eq!(page.headers()[header::REFERRER_POLICY], "strict-origin");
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
