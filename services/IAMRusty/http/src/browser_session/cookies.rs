//! Typed host-only reference cookies; never a source of authenticated identity.

use super::{invalid_request, BrowserRejection};
use axum::{
    http::{header, HeaderMap, HeaderValue},
    response::Response,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

#[derive(Clone, Copy)]
pub(super) enum ReferenceKind {
    Pending,
    Session,
}

impl ReferenceKind {
    const fn name(self) -> &'static str {
        match self {
            Self::Pending => "__Host-oodhive_login",
            Self::Session => "__Host-oodhive_session",
        }
    }
}

pub(super) fn validate(headers: &HeaderMap) -> Result<(), BrowserRejection> {
    read(headers, ReferenceKind::Pending)?;
    read(headers, ReferenceKind::Session)?;
    Ok(())
}

pub(super) fn read(
    headers: &HeaderMap,
    kind: ReferenceKind,
) -> Result<Option<String>, BrowserRejection> {
    let mut bytes = 0;
    let mut pairs = 0;
    let mut found = None;
    for header in headers.get_all(header::COOKIE) {
        bytes += header.as_bytes().len();
        if bytes > 8192 {
            return Err(invalid_request());
        }
        for pair in header.to_str().map_err(|_| invalid_request())?.split(';') {
            pairs += 1;
            if pairs > 64 {
                return Err(invalid_request());
            }
            if let Some((name, value)) = pair.trim().split_once('=') {
                if name == kind.name() {
                    if found.is_some() || !valid_reference(value) {
                        return Err(invalid_request());
                    }
                    found = Some(value.to_owned());
                }
            }
        }
    }
    Ok(found)
}

fn valid_reference(value: &str) -> bool {
    value.len() == 43
        && URL_SAFE_NO_PAD
            .decode(value)
            .is_ok_and(|bytes| bytes.len() == 32 && URL_SAFE_NO_PAD.encode(bytes) == value)
}

pub(super) fn set(
    response: &mut Response,
    kind: ReferenceKind,
    reference: &str,
    max_age: u32,
) -> Result<(), BrowserRejection> {
    if (max_age != 0 && !valid_reference(reference))
        || max_age
            > match kind {
                ReferenceKind::Pending => 600,
                ReferenceKind::Session => 43_200,
            }
    {
        return Err(invalid_request());
    }
    let value = format!(
        "{}={reference}; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}",
        kind.name(),
    );
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&value).map_err(|_| invalid_request())?,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, response::IntoResponse};

    #[test]
    fn browser_session_cookie_scope_and_deletion_match() {
        let reference = URL_SAFE_NO_PAD.encode([7_u8; 32]);
        let mut response = StatusCode::OK.into_response();
        assert!(set(&mut response, ReferenceKind::Session, &reference, 43_200).is_ok());
        let value = response
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(value, format!(
            "__Host-oodhive_session={reference}; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age=43200"
        ));
        let mut response = StatusCode::OK.into_response();
        assert!(set(&mut response, ReferenceKind::Pending, "", 0).is_ok());
        assert_eq!(
            response
                .headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap(),
            "__Host-oodhive_login=; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"
        );
    }

    #[test]
    fn browser_session_duplicate_references_and_oversized_cookies_fail_closed() {
        let reference = URL_SAFE_NO_PAD.encode([8_u8; 32]);
        let pair = format!("__Host-oodhive_session={reference}");
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{pair}; {pair}").parse().unwrap());
        assert!(validate(&headers).is_err());
        headers.insert(header::COOKIE, pair.parse().unwrap());
        headers.append(header::COOKIE, pair.parse().unwrap());
        assert!(validate(&headers).is_err());
        headers.clear();
        headers.insert(
            header::COOKIE,
            format!("other={}", "x".repeat(8192)).parse().unwrap(),
        );
        assert!(validate(&headers).is_err());
    }

    #[test]
    fn browser_session_cookie_reference_never_accepts_padding_or_short_values() {
        for value in [
            "short".into(),
            format!("{}=", URL_SAFE_NO_PAD.encode([1_u8; 32])),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::COOKIE,
                format!("__Host-oodhive_login={value}").parse().unwrap(),
            );
            assert!(read(&headers, ReferenceKind::Pending).is_err());
        }
    }

    #[test]
    fn browser_session_logout_deletion_has_the_exact_authenticated_cookie_scope() {
        let mut response = StatusCode::NO_CONTENT.into_response();
        assert!(set(&mut response, ReferenceKind::Session, "", 0).is_ok());
        assert_eq!(
            response
                .headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap(),
            "__Host-oodhive_session=; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"
        );
    }
}
