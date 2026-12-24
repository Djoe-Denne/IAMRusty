//! Opaque secret references. Plaintext never enters plugin KV.

use async_trait::async_trait;
use thiserror::Error;

/// Failure to resolve an opaque secret reference.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// Reference syntax is not `secret:{path}#{field}`.
    #[error("invalid secret reference")]
    InvalidReference,
    /// Backend miss or transport failure (fail closed).
    #[error("secret resolve failed")]
    ResolveFailed,
}

/// Resolve an opaque reference to bytes. Inject only into a granted operation.
#[async_trait]
pub trait SecretResolver: Send + Sync {
    /// Resolve `secret:{path}#{field}`.
    async fn resolve(&self, reference: &str) -> Result<Vec<u8>, SecretError>;
}

/// Parse `secret:{path}#{field}`.
///
/// Path and field must match `^[A-Za-z0-9/_-]+$`. `.`, `..`, `//`, and `://`
/// are rejected.
///
/// # Errors
///
/// Returns [`SecretError::InvalidReference`] when the shape does not match.
pub fn parse_secret_reference(reference: &str) -> Result<(&str, &str), SecretError> {
    let rest = reference
        .strip_prefix("secret:")
        .ok_or(SecretError::InvalidReference)?;
    let (path, field) = rest.split_once('#').ok_or(SecretError::InvalidReference)?;
    if !is_allowed_secret_token(path) || !is_allowed_secret_token(field) {
        return Err(SecretError::InvalidReference);
    }
    Ok((path, field))
}

fn is_allowed_secret_token(value: &str) -> bool {
    if value.is_empty()
        || value.starts_with('/')
        || value.ends_with('/')
        || value.contains("//")
        || value.contains("://")
    {
        return false;
    }
    value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-'))
}

/// Validate an operator-configured `OpenBao` secret path or directory prefix.
///
/// Exact paths (`ops/token`) and directory prefixes (`ops/shared/`) are accepted.
/// Leading slashes, empty strings, `//`, and non-token characters are rejected.
#[must_use]
pub fn is_valid_secret_prefix(prefix: &str) -> bool {
    let normalized = prefix.strip_suffix('/').unwrap_or(prefix);
    is_allowed_secret_token(normalized)
}

/// Return `true` when `secret_path` is strictly scoped to `bindings/{binding_id}/...`.
#[must_use]
pub fn is_binding_scoped_secret(binding_id: &str, secret_path: &str) -> bool {
    if binding_id.is_empty()
        || binding_id.contains('/')
        || !is_allowed_secret_token(binding_id)
        || !is_allowed_secret_token(secret_path)
    {
        return false;
    }
    secret_path
        .strip_prefix("bindings/")
        .and_then(|rest| rest.strip_prefix(binding_id))
        .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
}

/// Return `true` when `secret_path` matches an operator-admitted exact path or segment prefix.
#[must_use]
pub fn secret_path_matches_prefix(secret_path: &str, prefix: &str) -> bool {
    if !is_allowed_secret_token(secret_path) || !is_valid_secret_prefix(prefix) {
        return false;
    }
    prefix.strip_suffix('/').map_or_else(
        || {
            secret_path == prefix
                || secret_path
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
        },
        |dir| {
            secret_path
                .strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{
        is_binding_scoped_secret, is_valid_secret_prefix, parse_secret_reference,
        secret_path_matches_prefix,
    };

    #[test]
    fn binding_scope_and_prefix_matching_enforce_segment_boundaries() {
        assert_eq!(
            parse_secret_reference("secret:ops/token#field").unwrap(),
            ("ops/token", "field")
        );
        assert!(parse_secret_reference("secret:/ops/token#field").is_err());
        assert!(parse_secret_reference("secret:ops/token/#field").is_err());
        assert!(is_binding_scoped_secret(
            "bind-1",
            "bindings/bind-1/partner/api-key"
        ));
        assert!(!is_binding_scoped_secret(
            "bind-1",
            "bindings/bind-10/partner/api-key"
        ));
        assert!(!is_binding_scoped_secret(
            "bind-1",
            "bindings/bind-2/partner/api-key"
        ));
        assert!(!is_binding_scoped_secret("bind-1", "ops/token"));

        assert!(is_valid_secret_prefix("ops/token"));
        assert!(is_valid_secret_prefix("ops/shared/"));
        assert!(!is_valid_secret_prefix("/ops/token"));
        assert!(!is_valid_secret_prefix("ops//token"));
        assert!(!is_valid_secret_prefix(""));

        assert!(secret_path_matches_prefix("ops/token", "ops/token"));
        assert!(secret_path_matches_prefix("ops/token/v2", "ops/token"));
        assert!(!secret_path_matches_prefix("ops/token-admin", "ops/token"));
        assert!(secret_path_matches_prefix("ops/shared/key", "ops/shared/"));
        assert!(!secret_path_matches_prefix("ops/shared", "ops/shared/"));
        assert!(!secret_path_matches_prefix(
            "ops/shared_other/key",
            "ops/shared/"
        ));
    }
}
