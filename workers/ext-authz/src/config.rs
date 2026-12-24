//! Runtime knobs for the `ext_authz` Check service.

use std::time::Duration;

pub(super) fn reserved_fallback_from_env(config: &ExtAuthzConfig) -> Result<bool, String> {
    let setting = match std::env::var("EXT_AUTHZ_RESERVED_FALLBACK") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => return Err("EXT_AUTHZ_RESERVED_FALLBACK must be true or false".into()),
    };
    select_reserved_fallback(
        setting.as_deref(),
        std::env::var_os("EXT_AUTHZ_REPLICA_DSN").is_some(),
        &config.platform_issuer,
    )
}

fn select_reserved_fallback(
    setting: Option<&str>,
    has_replica: bool,
    issuer: &str,
) -> Result<bool, String> {
    match setting {
        None | Some("false") => return Ok(false),
        Some("true") => {}
        Some(_) => return Err("EXT_AUTHZ_RESERVED_FALLBACK must be true or false".into()),
    }
    if !has_replica {
        return Err("reserved fallback requires replica admission".into());
    }
    if issuer.is_empty() || issuer.chars().any(char::is_whitespace) {
        return Err("reserved fallback requires an exact platform issuer".into());
    }
    Ok(true)
}

/// Mesh `AuthN` configuration (JWKS URL + local cache intervals).
#[derive(Debug, Clone, Default)]
pub struct ExtAuthzConfig {
    /// IAM JWKS URL (`GET` — cached locally, never per known `kid`).
    pub jwks_url: String,
    /// JWT `aud` expected by rustycog `UserIdExtractor` (mandatory — fail-closed).
    pub audience: String,
    /// Exact platform issuer for browser-session admission.
    pub platform_issuer: String,
    /// Background poll interval for last-known-good refresh.
    pub poll_interval: Duration,
    /// TTL for unknown-`kid` negative cache after a successful fetch.
    pub negative_cache_ttl: Duration,
}

impl ExtAuthzConfig {
    /// Build from environment (`EXT_AUTHZ_JWKS_URL`, required `EXT_AUTHZ_AUDIENCE`,
    /// and required `EXT_AUTHZ_PLATFORM_ISSUER`).
    ///
    /// # Errors
    ///
    /// Returns an error when `EXT_AUTHZ_AUDIENCE` or `EXT_AUTHZ_PLATFORM_ISSUER`
    /// is missing, blank, or malformed.
    pub fn from_env() -> Result<Self, String> {
        let jwks_url = std::env::var("EXT_AUTHZ_JWKS_URL").unwrap_or_default();
        let audience = std::env::var("EXT_AUTHZ_AUDIENCE").unwrap_or_default();
        if audience.trim().is_empty() {
            return Err("EXT_AUTHZ_AUDIENCE is required (fail-closed)".into());
        }
        let platform_issuer = std::env::var("EXT_AUTHZ_PLATFORM_ISSUER").unwrap_or_default();
        if platform_issuer.is_empty() || platform_issuer.chars().any(char::is_whitespace) {
            return Err("EXT_AUTHZ_PLATFORM_ISSUER is required (fail-closed)".into());
        }
        let poll_secs = std::env::var("EXT_AUTHZ_JWKS_POLL_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(60);
        let neg_secs = std::env::var("EXT_AUTHZ_JWKS_NEGATIVE_TTL_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(30);
        Ok(Self {
            jwks_url,
            audience,
            platform_issuer,
            poll_interval: Duration::from_secs(poll_secs),
            negative_cache_ttl: Duration::from_secs(neg_secs),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::select_reserved_fallback;

    #[test]
    fn reserved_fallback_selection_is_explicit_and_rejects_invalid_profiles() {
        const ISSUER: &str = "https://iam.example.test/iam";

        assert_eq!(select_reserved_fallback(None, false, ""), Ok(false));
        assert_eq!(
            select_reserved_fallback(Some("false"), true, ISSUER),
            Ok(false)
        );
        assert_eq!(
            select_reserved_fallback(Some("true"), true, ISSUER),
            Ok(true)
        );
        for (mode, replica, issuer, expected) in [
            (
                "yes",
                true,
                ISSUER,
                "EXT_AUTHZ_RESERVED_FALLBACK must be true or false",
            ),
            (
                "",
                true,
                ISSUER,
                "EXT_AUTHZ_RESERVED_FALLBACK must be true or false",
            ),
            (
                "true",
                false,
                ISSUER,
                "reserved fallback requires replica admission",
            ),
            (
                "true",
                true,
                "",
                "reserved fallback requires an exact platform issuer",
            ),
            (
                "true",
                true,
                " https://iam.example.test/iam",
                "reserved fallback requires an exact platform issuer",
            ),
        ] {
            assert_eq!(
                select_reserved_fallback(Some(mode), replica, issuer)
                    .err()
                    .as_deref(),
                Some(expected)
            );
        }
    }
}
