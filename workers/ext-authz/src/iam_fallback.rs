use crate::clock::{boot_time, within_boot_budget};
use crate::postgres_replica::reserved_iam_https_client;
use crate::replica_proof::BrowserSession;
use reqwest::{header::HeaderValue, Client, StatusCode, Url};
use std::{path::Path, sync::Mutex, time::Duration};
use tokio::{
    sync::Semaphore,
    time::{timeout_at, Instant},
};

const RESERVED_PATH: &str = "/iam/internal/auth/browser-session/fallback";
const RESERVED_HEADER: &str = "x-iam-session-fallback-token";
const BROWSER_LOOKUP_BUDGET: Duration = Duration::from_millis(600);
const MAX_BROWSER_VIEW: usize = 4096;

pub struct BrowserFallback {
    http: Client,
    endpoint: Url,
    token: Option<HeaderValue>,
    next_dispatch: Mutex<Instant>,
    slots: Semaphore,
}

impl BrowserFallback {
    pub(super) fn reserved_from_env() -> Result<Self, String> {
        let endpoint = std::env::var("EXT_AUTHZ_RESERVED_FALLBACK_URL").ok();
        let token = std::env::var("EXT_AUTHZ_RESERVED_FALLBACK_TOKEN").ok();
        if token.is_some() && token == std::env::var("EXT_AUTHZ_CHECKPOINT_TOKEN").ok() {
            return Err(
                "reserved fallback capability must differ from checkpoint capability".into(),
            );
        }
        let ca = std::env::var_os("EXT_AUTHZ_RESERVED_FALLBACK_CA_FILE");
        let identity = std::env::var_os("EXT_AUTHZ_RESERVED_FALLBACK_IDENTITY_FILE");
        Self::new_reserved(
            endpoint.as_deref(),
            token.as_deref(),
            ca.as_deref().map(Path::new),
            identity.as_deref().map(Path::new),
        )
    }

    fn new_reserved(
        endpoint: Option<&str>,
        token: Option<&str>,
        ca: Option<&Path>,
        identity: Option<&Path>,
    ) -> Result<Self, String> {
        let endpoint = endpoint
            .filter(|raw| {
                // Validate the raw path before the URL parser can normalize it.
                raw.strip_prefix("https://")
                    .and_then(|rest| rest.split_once('/'))
                    .is_some_and(|(authority, path)| {
                        !authority.is_empty()
                            && !authority.contains(['@', '\\', '%'])
                            && !authority
                                .chars()
                                .any(|c| c.is_whitespace() || c.is_control())
                            && path == &RESERVED_PATH[1..]
                    })
            })
            .and_then(|raw| Url::parse(raw).ok())
            .filter(|url| url.host().is_some() && url.path() == RESERVED_PATH)
            .ok_or("reserved fallback requires the exact private HTTPS IAM fallback URL")?;
        let token = match token {
            Some(value) if !value.trim().is_empty() => Some(fallback_token(Some(value))?),
            _ => None,
        };
        let ca = ca.ok_or("EXT_AUTHZ_RESERVED_FALLBACK_CA_FILE is required")?;
        let identity = identity.ok_or("EXT_AUTHZ_RESERVED_FALLBACK_IDENTITY_FILE is required")?;
        let http = reserved_iam_https_client(ca, identity)?;
        Ok(Self::new(http, endpoint, token))
    }

    pub(super) fn new(http: Client, endpoint: Url, token: Option<HeaderValue>) -> Self {
        Self {
            http,
            endpoint,
            token,
            next_dispatch: Mutex::new(Instant::now()),
            slots: Semaphore::new(8),
        }
    }

    pub(super) async fn lookup(
        &self,
        digest: &[u8; 32],
        confirming_logout: bool,
    ) -> Result<Option<BrowserSession>, StatusCode> {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let _slot = self.slots.try_acquire().map_err(|_| unavailable)?;
        let boot_started = boot_time();
        let start = Instant::now();
        {
            let mut next_dispatch = self.next_dispatch.lock().map_err(|_| unavailable)?;
            if start < *next_dispatch {
                return Err(unavailable);
            }
            *next_dispatch = start + Duration::from_millis(25);
        }
        let deadline = start + BROWSER_LOOKUP_BUDGET;
        let view = timeout_at(deadline, self.fetch(digest, confirming_logout))
            .await
            .map_err(|_| unavailable)?;
        if Instant::now() >= deadline || !within_boot_budget(boot_started, BROWSER_LOOKUP_BUDGET) {
            return Err(unavailable);
        }
        view
    }

    async fn fetch(
        &self,
        digest: &[u8; 32],
        confirming_logout: bool,
    ) -> Result<Option<BrowserSession>, StatusCode> {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let mut req = self.http.post(self.endpoint.clone());
        if let Some(token) = &self.token {
            req = req.header(RESERVED_HEADER, token.clone());
        }
        let mut response = req
            .json(&serde_json::json!({ "digest": hex::encode(digest), "confirming_logout": confirming_logout }))
            .send()
            .await
            .map_err(|_| unavailable)?;
        match response.status() {
            StatusCode::NOT_FOUND => return Ok(None),
            StatusCode::OK => {}
            _ => return Err(unavailable),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable)? {
            if chunk.len() > MAX_BROWSER_VIEW - body.len() {
                return Err(unavailable);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| unavailable)
    }
}

fn fallback_token(value: Option<&str>) -> Result<HeaderValue, String> {
    let mut token = value
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| HeaderValue::from_str(value).ok())
        .ok_or("missing or invalid fallback capability")?;
    token.set_sensitive(true);
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESERVED_URL: &str =
        "https://iam.example.test/iam/internal/auth/browser-session/fallback";

    #[test]
    fn reserved_bootstrap_contract_rejects_url_aliases_and_requires_tls() {
        assert_eq!(
            BrowserFallback::new_reserved(Some(RESERVED_URL), None, None, None)
                .err()
                .as_deref(),
            Some("EXT_AUTHZ_RESERVED_FALLBACK_CA_FILE is required")
        );
        for url in [
            "http://iam.example.test/iam/internal/auth/browser-session/fallback",
            "https://iam.example.test/iam/internal/auth/session-liveness/fallback",
            "https://iam.example.test/iam/internal/auth/session-liveness",
            "https://iam.example.test/iam/internal/auth/./browser-session/fallback",
            "https://iam.example.test/iam/internal/auth/browser-session/fallback/",
            "https://iam.example.test/iam/internal/auth/browser-session/fallback?query",
            "https://iam.example.test/iam/internal/auth/browser-session/fallback#fragment",
            "https://user@iam.example.test/iam/internal/auth/browser-session/fallback",
        ] {
            assert_eq!(
                BrowserFallback::new_reserved(Some(url), None, None, None)
                    .err()
                    .as_deref(),
                Some("reserved fallback requires the exact private HTTPS IAM fallback URL")
            );
        }
        assert_eq!(
            BrowserFallback::new_reserved(Some(RESERVED_URL), Some("line\nbreak"), None, None)
                .err()
                .as_deref(),
            Some("missing or invalid fallback capability")
        );
        assert_eq!(
            BrowserFallback::new_reserved(Some(RESERVED_URL), Some("fixture"), None, None)
                .err()
                .as_deref(),
            Some("EXT_AUTHZ_RESERVED_FALLBACK_CA_FILE is required")
        );
        assert_eq!(
            BrowserFallback::new_reserved(
                Some(RESERVED_URL),
                Some("fixture"),
                Some(Path::new("unused")),
                None,
            )
            .err()
            .as_deref(),
            Some("EXT_AUTHZ_RESERVED_FALLBACK_IDENTITY_FILE is required")
        );
    }

    #[tokio::test]
    async fn browser_fallback_refuses_redirects_retryable_status_and_late_results() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        for (status, delay) in [
            (302, Duration::ZERO),
            (307, Duration::ZERO),
            (429, Duration::ZERO),
            (503, Duration::ZERO),
            (404, Duration::from_millis(750)),
        ] {
            let mock = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(
                    ResponseTemplate::new(status)
                        .insert_header("location", format!("{}/redirect", mock.uri()))
                        .set_delay(delay),
                )
                .expect(1)
                .mount(&mock)
                .await;
            let client = crate::postgres_replica::iam_http_policy().build().unwrap();
            let fallback = BrowserFallback::new(
                client,
                format!("{}{RESERVED_PATH}", mock.uri()).parse().unwrap(),
                None,
            );
            assert_eq!(
                fallback.lookup(&[7; 32], false).await.err(),
                Some(StatusCode::SERVICE_UNAVAILABLE)
            );
            mock.verify().await;
        }
    }
}
