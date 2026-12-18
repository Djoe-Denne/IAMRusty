//! Typed host-only reference cookies; never a source of authenticated identity.

use super::{guard, invalid_request, BrowserRejection, BrowserSessionError};
use axum::{
    http::{header, HeaderMap, HeaderValue},
    response::Response,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use sha2::{Digest, Sha256};

const LOGIN_KEY: &str = "x-oodhive-login-key";
const ATTEMPT_PREFIX: &str = "__Host-oodhive_work_login_";

#[derive(Clone, Copy)]
pub(super) enum ReferenceKind {
    Pending,
    Generation,
    Session,
}

impl ReferenceKind {
    const fn name(self) -> &'static str {
        match self {
            Self::Pending => "__Host-oodhive_login",
            Self::Generation => "__Host-oodhive_work_generation",
            Self::Session => "__Host-oodhive_session",
        }
    }
}

pub(super) fn validate(headers: &HeaderMap) -> Result<(), BrowserRejection> {
    read(headers, ReferenceKind::Pending)?;
    read(headers, ReferenceKind::Generation)?;
    read(headers, ReferenceKind::Session)?;
    Ok(())
}

pub(super) fn read(
    headers: &HeaderMap,
    kind: ReferenceKind,
) -> Result<Option<String>, BrowserRejection> {
    find(headers, |name, _| name == kind.name())
}

fn find(
    headers: &HeaderMap,
    matches: impl Fn(&str, &str) -> bool,
) -> Result<Option<String>, BrowserRejection> {
    let mut found = None;
    visit(headers, |name, value| {
        if matches(name, value) {
            if found.is_some() || !valid_reference(value) {
                return Err(invalid_request());
            }
            found = Some(value.to_owned());
        }
        Ok(())
    })?;
    Ok(found)
}

fn visit<'a>(
    headers: &'a HeaderMap,
    mut pair: impl FnMut(&'a str, &'a str) -> Result<(), BrowserRejection>,
) -> Result<(), BrowserRejection> {
    let mut bytes = 0;
    let mut pairs = 0;
    for header in headers.get_all(header::COOKIE) {
        bytes += header.as_bytes().len();
        if bytes > 8192 {
            return Err(invalid_request());
        }
        for item in header.to_str().map_err(|_| invalid_request())?.split(';') {
            pairs += 1;
            if pairs > 64 {
                return Err(invalid_request());
            }
            if let Some((name, value)) = item.trim().split_once('=') {
                pair(name, value)?;
            }
        }
    }
    Ok(())
}

pub(super) fn reserve_attempt(headers: &HeaderMap) -> Result<(), BrowserRejection> {
    // Reserve room for the pending and OAuth cookies under the 64-pair,
    // 8 KiB request limits even when the user abandons upstream pages.
    let mut attempts = 0;
    let mut pairs = 0;
    visit(headers, |name, _| {
        pairs += 1;
        if name.starts_with(ATTEMPT_PREFIX) {
            attempts += 1;
        }
        Ok(())
    })?;
    let bytes: usize = headers
        .get_all(header::COOKIE)
        .iter()
        .map(|h| h.as_bytes().len())
        .sum();
    if attempts >= 12 || pairs > 60 || bytes > 8192 - 512 {
        return Err(BrowserSessionError::Throttled.into());
    }
    Ok(())
}

fn selector(headers: &HeaderMap) -> Result<Option<&str>, BrowserRejection> {
    let key = guard::one_header(headers, LOGIN_KEY)?;
    if key.is_some_and(|value| !valid_reference(value)) {
        return Err(invalid_request());
    }
    Ok(key)
}

fn attempt_prefix(generation: &str) -> String {
    let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(generation.as_bytes()));
    format!("{ATTEMPT_PREFIX}{digest}_")
}

pub(super) fn attempt(headers: &HeaderMap) -> Result<Option<String>, BrowserRejection> {
    let Some(key) = selector(headers)? else {
        return Ok(None);
    };
    let generation =
        read(headers, ReferenceKind::Generation)?.ok_or(BrowserSessionError::FlowUnavailable)?;
    let expected = format!("{}{key}", attempt_prefix(&generation));
    let reference =
        find(headers, |name, _| name == expected)?.ok_or(BrowserSessionError::FlowUnavailable)?;
    Ok(Some(reference))
}

// The redirect has no tab header. Only the consumed writer transaction
// selects a flow; never take the first/last cookie for a provider.
pub(super) fn callback_attempt(
    headers: &HeaderMap,
    flow_hash: [u8; 32],
) -> Result<String, BrowserRejection> {
    let generation =
        read(headers, ReferenceKind::Generation)?.ok_or(BrowserSessionError::FlowUnavailable)?;
    let prefix = attempt_prefix(&generation);
    let mut names = std::collections::HashSet::new();
    let mut found = None;
    visit(headers, |name, value| {
        if let Some(key) = name.strip_prefix(&prefix) {
            if !valid_reference(key) || !valid_reference(value) || !names.insert(name) {
                return Err(invalid_request());
            }
            if <[u8; 32]>::from(Sha256::digest(value.as_bytes())) == flow_hash {
                if found.is_some() {
                    return Err(invalid_request());
                }
                found = Some(value.to_owned());
            }
        }
        Ok(())
    })?;
    found.ok_or_else(|| BrowserSessionError::FlowUnavailable.into())
}

pub(super) fn clear_completed(
    response: &mut Response,
    headers: Option<&HeaderMap>,
) -> Result<(), BrowserRejection> {
    if let Some(headers) = headers {
        if let Some(key) = selector(headers)? {
            let generation = read(headers, ReferenceKind::Generation)?
                .ok_or(BrowserSessionError::FlowUnavailable)?;
            set_attempt(response, &generation, key, "", 0)?;
            return set(response, ReferenceKind::Generation, "", 0);
        }
        if read(headers, ReferenceKind::Generation)?.is_some() {
            set(response, ReferenceKind::Generation, "", 0)?;
        }
    }
    set(response, ReferenceKind::Pending, "", 0)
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
    if (max_age == 0 && matches!(kind, ReferenceKind::Session))
        || (max_age != 0 && !valid_reference(reference))
        || max_age
            > match kind {
                ReferenceKind::Pending | ReferenceKind::Generation => 600,
                ReferenceKind::Session => 43_200,
            }
    {
        return Err(invalid_request());
    }
    append(response, kind.name(), reference, max_age)
}

pub(super) fn set_attempt(
    response: &mut Response,
    generation: &str,
    key: &str,
    reference: &str,
    max_age: u32,
) -> Result<(), BrowserRejection> {
    if !valid_reference(generation)
        || !valid_reference(key)
        || max_age > 600
        || (max_age != 0 && !valid_reference(reference))
    {
        return Err(invalid_request());
    }
    let name = format!("{}{key}", attempt_prefix(generation));
    append(response, &name, reference, max_age)
}

fn append(
    response: &mut Response,
    name: &str,
    reference: &str,
    max_age: u32,
) -> Result<(), BrowserRejection> {
    let value =
        format!("{name}={reference}; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}");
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
    fn enterprise_tabs_select_only_their_own_binding_and_keep_ordinary_login() {
        let generation = URL_SAFE_NO_PAD.encode([1; 32]);
        let first = URL_SAFE_NO_PAD.encode([2; 32]);
        let second = URL_SAFE_NO_PAD.encode([3; 32]);
        let ordinary = URL_SAFE_NO_PAD.encode([4; 32]);
        let key_a = URL_SAFE_NO_PAD.encode([5; 32]);
        let key_b = URL_SAFE_NO_PAD.encode([6; 32]);
        let mut response = StatusCode::OK.into_response();
        assert!(set(&mut response, ReferenceKind::Pending, &ordinary, 600).is_ok());
        assert!(set(&mut response, ReferenceKind::Generation, &generation, 600).is_ok());
        assert!(set_attempt(&mut response, &generation, &key_a, &first, 600).is_ok());
        assert!(set_attempt(&mut response, &generation, &key_b, &second, 600).is_ok());
        let jar = response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|value| {
                let cookie = value.to_str().unwrap();
                assert!(cookie.contains("; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age=600"));
                cookie.split_once(';').unwrap().0
            })
            .collect::<Vec<_>>()
            .join("; ");
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, jar.parse().unwrap());
        assert!(read(&headers, ReferenceKind::Pending).is_ok_and(|value| value == Some(ordinary)));
        for (key, reference) in [(&key_a, &first), (&key_b, &second)] {
            headers.insert(LOGIN_KEY, key.parse().unwrap());
            assert!(attempt(&headers).is_ok_and(|value| value.as_ref() == Some(reference)));
            let flow_hash = Sha256::digest(reference.as_bytes()).into();
            assert!(callback_attempt(&headers, flow_hash).is_ok_and(|value| &value == reference));
        }
        assert!(callback_attempt(&headers, [0; 32]).is_err());
        headers.append(LOGIN_KEY, key_a.parse().unwrap());
        assert!(attempt(&headers).is_err());
        headers.remove(LOGIN_KEY);
        headers.insert(LOGIN_KEY, "bad-selector".parse().unwrap());
        assert!(attempt(&headers).is_err());
        headers.insert(LOGIN_KEY, key_a.parse().unwrap());
        let mut winner = StatusCode::OK.into_response();
        assert!(clear_completed(&mut winner, Some(&headers)).is_ok());
        let deletions = winner.headers().get_all(header::SET_COOKIE);
        assert_eq!(deletions.iter().count(), 2);
        for value in &deletions {
            let cookie = value.to_str().unwrap();
            assert!(cookie.contains("Max-Age=0"));
            assert!(
                cookie.contains(&key_a) || cookie.starts_with(ReferenceKind::Generation.name())
            );
            assert!(!cookie.contains(&key_b));
        }
        let mut loser = HeaderMap::new();
        loser.insert(LOGIN_KEY, key_b.parse().unwrap());
        let winning_session = format!("{}={second}", ReferenceKind::Session.name());
        loser.insert(header::COOKIE, winning_session.parse().unwrap());
        let denied = attempt(&loser).err().unwrap().into_response();
        assert_eq!(denied.status(), StatusCode::CONFLICT);
        assert!(!denied.headers().contains_key(header::SET_COOKIE));
        headers.append(header::COOKIE, jar.parse().unwrap());
        assert!(attempt(&headers).is_err());
        assert!(callback_attempt(&headers, Sha256::digest(first.as_bytes()).into()).is_err());
    }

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
    fn browser_session_cookie_cannot_emit_a_fixed_name_deletion() {
        let mut response = StatusCode::NO_CONTENT.into_response();
        assert!(set(&mut response, ReferenceKind::Session, "", 0).is_err());
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }
}
