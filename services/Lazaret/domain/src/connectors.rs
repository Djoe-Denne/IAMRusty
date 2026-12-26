//! Named connectors admitted by the operator. Plugins pass a name, never a URL.

use std::collections::HashMap;

use crate::secrets::{
    is_binding_scoped_secret, is_valid_secret_prefix, secret_path_matches_prefix,
};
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

#[derive(Debug, Clone)]
struct ConnectorRule {
    raw: String,
    url: Url,
    allowed_secret_prefixes: Vec<String>,
}

/// Operator-admitted name → canonical base string, pre-parsed URL, and secret scope.
#[derive(Debug, Clone, Default)]
pub struct ConnectorRegistry {
    by_name: HashMap<String, ConnectorRule>,
}

impl ConnectorRegistry {
    /// Build from config entries (no extra secret allowlist; only `bindings/{binding_id}/...` permitted).
    /// Invalid operator URLs are skipped (fail closed at use).
    #[must_use]
    pub fn from_entries(entries: &[(String, String)]) -> Self {
        let scoped: Vec<(String, String, Vec<String>)> = entries
            .iter()
            .map(|(name, url)| (name.clone(), url.clone(), Vec::new()))
            .collect();
        Self::from_scoped_entries(&scoped)
    }

    /// Build from config entries with optional per-connector `OpenBao` secret allowlists.
    /// Invalid operator URLs or invalid secret prefixes are skipped (fail closed at use).
    #[must_use]
    pub fn from_scoped_entries(entries: &[(String, String, Vec<String>)]) -> Self {
        let mut by_name = HashMap::new();
        for (name, url, secret_prefixes) in entries {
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
                    let allowed_secret_prefixes = secret_prefixes
                        .iter()
                        .filter(|prefix| is_valid_secret_prefix(prefix))
                        .cloned()
                        .collect();
                    by_name.insert(
                        name.clone(),
                        ConnectorRule {
                            raw: trimmed.to_owned(),
                            url: parsed,
                            allowed_secret_prefixes,
                        },
                    );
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
        self.lookup_entry(name).map(|rule| rule.raw.as_str())
    }

    fn lookup_entry(&self, name: &str) -> Result<&ConnectorRule, ConnectorError> {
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

    /// Verify that `binding_id` is authorized to inject `secret_path` into connector `name`.
    ///
    /// Allows connector-scoped binding secrets (`bindings/{binding_id}/connectors/{name}/...`)
    /// or an operator-allowlisted path/prefix explicitly bound to this connector.
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError::Unknown`] if the connector is unknown, or
    /// [`ConnectorError::Rejected`] if the secret path is outside the connector/binding scope.
    pub fn authorize_secret(
        &self,
        name: &str,
        binding_id: &str,
        secret_path: &str,
    ) -> Result<(), ConnectorError> {
        let rule = self.lookup_entry(name)?;
        if is_connector_binding_secret(binding_id, name, secret_path) {
            return Ok(());
        }
        if rule
            .allowed_secret_prefixes
            .iter()
            .any(|prefix| secret_path_matches_prefix(secret_path, prefix))
        {
            return Ok(());
        }
        Err(ConnectorError::Rejected)
    }

    /// Join an admitted base URL with a relative path (`/foo`), returning a validated [`Url`].
    ///
    /// Operator base path prefix is preserved. `..`, `://`, `%`, `?`, `#`, and host jumps are rejected.
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError::Rejected`] when `path` is absolute-URL shaped or tries to escape the prefix.
    pub fn join_url(&self, name: &str, path: &str) -> Result<Url, ConnectorError> {
        let base_url = &self.lookup_entry(name)?.url;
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

    /// Verify that `binding_id` may resolve and inject `secret_path` into connector `name`.
    ///
    /// Default fail-closed rule allows only `bindings/{binding_id}/...`.
    ///
    /// # Errors
    ///
    /// Returns [`ConnectorError::Rejected`] when `secret_path` is not authorized.
    fn authorize_secret(
        &self,
        name: &str,
        binding_id: &str,
        secret_path: &str,
    ) -> Result<(), ConnectorError> {
        if is_connector_binding_secret(binding_id, name, secret_path) {
            Ok(())
        } else {
            Err(ConnectorError::Rejected)
        }
    }
}

fn is_connector_binding_secret(binding_id: &str, connector_name: &str, secret_path: &str) -> bool {
    if !is_binding_scoped_secret(binding_id, secret_path)
        || connector_name.is_empty()
        || connector_name.contains('/')
        || connector_name.contains("..")
    {
        return false;
    }
    let prefix = format!("bindings/{binding_id}/connectors/{connector_name}/");
    secret_path
        .strip_prefix(&prefix)
        .is_some_and(|rest| !rest.is_empty())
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

    struct DefaultPolicyProxy;
    #[async_trait::async_trait]
    impl super::ConnectorProxy for DefaultPolicyProxy {
        async fn fetch(
            &self,
            _name: &str,
            _path: &str,
            _injected_bearer: Option<&[u8]>,
        ) -> Result<Vec<u8>, ConnectorError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn authorize_secret_enforces_binding_isolation_and_per_connector_allowlist() {
        let registry = ConnectorRegistry::from_scoped_entries(&[
            (
                "docs".to_owned(),
                "https://docs.example.test".to_owned(),
                vec!["ops/docs/".to_owned(), "ops/token".to_owned()],
            ),
            (
                "billing".to_owned(),
                "https://billing.example.test".to_owned(),
                vec![],
            ),
        ]);

        // Own binding secret MUST be scoped to the specific target connector.
        assert!(registry
            .authorize_secret(
                "billing",
                "binding-a",
                "bindings/binding-a/connectors/billing/stripe"
            )
            .is_ok());
        // Cross-connector confusion for the same binding is strictly rejected.
        assert_eq!(
            registry.authorize_secret(
                "docs",
                "binding-a",
                "bindings/binding-a/connectors/billing/stripe"
            ),
            Err(ConnectorError::Rejected)
        );
        // Unscoped binding-wide secret is strictly rejected.
        assert_eq!(
            registry.authorize_secret("billing", "binding-a", "bindings/binding-a/stripe"),
            Err(ConnectorError::Rejected)
        );
        // Cross-binding secret is strictly rejected.
        assert_eq!(
            registry.authorize_secret(
                "billing",
                "binding-a",
                "bindings/binding-b/connectors/billing/stripe"
            ),
            Err(ConnectorError::Rejected)
        );
        // Connector-allowlisted path/prefix works ONLY on the connector that declared it.
        assert!(registry
            .authorize_secret("docs", "binding-a", "ops/token")
            .is_ok());
        assert!(registry
            .authorize_secret("docs", "binding-a", "ops/docs/reader")
            .is_ok());
        assert_eq!(
            registry.authorize_secret("billing", "binding-a", "ops/token"),
            Err(ConnectorError::Rejected)
        );
        assert_eq!(
            registry.authorize_secret("docs", "binding-a", "ops/token-admin"),
            Err(ConnectorError::Rejected)
        );
        assert_eq!(
            registry.authorize_secret("docs", "binding-a", "iam/master-key"),
            Err(ConnectorError::Rejected)
        );
        assert_eq!(
            registry.authorize_secret(
                "unknown",
                "binding-a",
                "bindings/binding-a/connectors/unknown/stripe"
            ),
            Err(ConnectorError::Unknown)
        );

        let proxy = DefaultPolicyProxy;
        assert!(super::ConnectorProxy::authorize_secret(
            &proxy,
            "docs",
            "binding-a",
            "bindings/binding-a/connectors/docs/key",
        )
        .is_ok());
        assert_eq!(
            super::ConnectorProxy::authorize_secret(
                &proxy,
                "docs",
                "binding-a",
                "bindings/binding-a/connectors/billing/key",
            ),
            Err(ConnectorError::Rejected)
        );
        assert_eq!(
            super::ConnectorProxy::authorize_secret(&proxy, "docs", "binding-a", "ops/token"),
            Err(ConnectorError::Rejected)
        );
    }
}
