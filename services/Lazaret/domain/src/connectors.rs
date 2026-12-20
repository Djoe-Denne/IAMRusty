//! Named connectors admitted by the operator. Plugins pass a name, never a URL.

use std::collections::HashMap;

use async_trait::async_trait;
use thiserror::Error;
use url::Url;

/// Failure to use a named connector.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ConnectorError {
    /// Plugin supplied a raw URL, `fetchInternal`, or unknown name.
    #[error("connector request rejected")]
    Rejected,
    /// Name is not in the operator allow-list.
    #[error("unknown connector")]
    Unknown,
    /// Outbound call failed (fail closed).
    #[error("connector fetch failed")]
    FetchFailed,
    /// Downstream body exceeded [`apparatus_contracts::MAX_PAYLOAD_BYTES`].
    #[error("connector payload too large")]
    PayloadTooLarge,
}

/// Operator-admitted name → canonical base string and pre-parsed URL.
#[derive(Debug, Clone, Default)]
pub struct ConnectorRegistry {
    by_name: HashMap<String, (String, Url)>,
}

impl ConnectorRegistry {
    /// Build from config entries. Invalid operator URLs are skipped (fail closed at use).
    #[must_use]
    pub fn from_entries(entries: &[(String, String)]) -> Self {
        let mut by_name = HashMap::new();
        for (name, url) in entries {
            if name.is_empty() || name.contains("://") || name.contains('/') {
                continue;
            }
            let trimmed = url.trim_end_matches('/');
            if let Ok(parsed) = Url::parse(trimmed) {
                if (parsed.scheme() == "http" || parsed.scheme() == "https")
                    && !parsed.cannot_be_a_base()
                    && parsed.query().is_none()
                    && parsed.fragment().is_none()
                {
                    by_name.insert(name.clone(), (trimmed.to_owned(), parsed));
                }
            }
        }
        Self { by_name }
    }

    /// Resolve a plugin-supplied connector name.
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError::Rejected`] for URL-shaped input, [`ConnectorError::Unknown`]
    /// when the name is not admitted.
    pub fn lookup(&self, name: &str) -> Result<&str, ConnectorError> {
        self.lookup_entry(name).map(|(raw, _)| raw.as_str())
    }

    fn lookup_entry(&self, name: &str) -> Result<&(String, Url), ConnectorError> {
        if name.is_empty()
            || name.contains("://")
            || name.contains('/')
            || name.eq_ignore_ascii_case("fetchInternal")
            || looks_like_ipv4(name)
        {
            return Err(ConnectorError::Rejected);
        }
        self.by_name.get(name).ok_or(ConnectorError::Unknown)
    }

    /// Join an admitted base URL with a relative path (`/foo`), returning a validated [`Url`].
    ///
    /// Operator base path prefix is preserved. `..`, `://`, `%`, `?`, `#`, and host jumps are rejected.
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError::Rejected`] when `path` is absolute-URL shaped or tries to escape the prefix.
    pub fn join_url(&self, name: &str, path: &str) -> Result<Url, ConnectorError> {
        let (_, base_url) = self.lookup_entry(name)?;
        if path
            .bytes()
            .any(|byte| matches!(byte, b'\\' | b'%' | b'?' | b'#') || byte.is_ascii_control())
            || path.contains("..")
            || path.contains("//")
        {
            return Err(ConnectorError::Rejected);
        }
        let path = if path.is_empty() {
            "/"
        } else if path.starts_with('/') {
            path
        } else {
            return Err(ConnectorError::Rejected);
        };
        let mut url = base_url.clone();
        {
            let mut path_segments = url
                .path_segments_mut()
                .map_err(|()| ConnectorError::Rejected)?;
            for segment in path.split('/').filter(|segment| !segment.is_empty()) {
                if segment == "." || segment == ".." {
                    return Err(ConnectorError::Rejected);
                }
                path_segments.push(segment);
            }
        }
        let base_prefix = base_url.path().trim_end_matches('/');
        let preserves_prefix = base_prefix.is_empty()
            || url.path() == base_prefix
            || url
                .path()
                .strip_prefix(base_prefix)
                .is_some_and(|rest| rest.starts_with('/'));
        if url.host_str() != base_url.host_str()
            || url.scheme() != base_url.scheme()
            || url.port_or_known_default() != base_url.port_or_known_default()
            || url.query().is_some()
            || url.fragment().is_some()
            || !preserves_prefix
        {
            return Err(ConnectorError::Rejected);
        }
        Ok(url)
    }

    /// Join an admitted base URL with a relative path (`/foo`).
    ///
    /// Operator base path prefix is preserved. `..`, `://`, and host jumps are rejected.
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError::Rejected`] when `path` is absolute-URL shaped or tries to jump hosts.
    pub fn join_path(&self, name: &str, path: &str) -> Result<String, ConnectorError> {
        self.join_url(name, path).map(String::from)
    }
}

fn looks_like_ipv4(name: &str) -> bool {
    let mut parts = name.split('.');
    (0..4).all(|_| parts.next().is_some_and(|part| part.parse::<u8>().is_ok()))
        && parts.next().is_none()
}

/// Outbound fetch via an admitted connector name only.
#[async_trait]
pub trait ConnectorProxy: Send + Sync {
    /// GET `name` + relative `path`. Optional bearer is injected by the platform.
    async fn fetch(
        &self,
        name: &str,
        path: &str,
        injected_bearer: Option<&[u8]>,
    ) -> Result<Vec<u8>, ConnectorError>;
}

#[cfg(test)]
mod tests {
    use super::{ConnectorError, ConnectorRegistry};

    #[test]
    fn join_path_preserves_operator_base_prefix_and_rejects_encoded_traversal() {
        let registry = ConnectorRegistry::from_entries(&[(
            "scoped".to_owned(),
            "https://api.partner.example/v1/tenant".to_owned(),
        )]);

        assert_eq!(
            registry.join_path("scoped", "").unwrap(),
            "https://api.partner.example/v1/tenant"
        );
        assert_eq!(
            registry.join_path("scoped", "/items/42").unwrap(),
            "https://api.partner.example/v1/tenant/items/42"
        );

        for attempt in [
            "items/42",
            "//evil.example/admin",
            "/items\\admin",
            "/./items",
            "/../admin",
            "/%2e%2e/admin",
            "/%2E%2E/admin",
            "/%2e/items",
            "/items%2f../admin",
            "/items?admin=true",
            "/items#frag",
            "/items\nheader",
        ] {
            assert_eq!(
                registry.join_path("scoped", attempt),
                Err(ConnectorError::Rejected),
                "traversal or URI component escape must be rejected: {attempt:?}"
            );
        }
    }
}
