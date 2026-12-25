//! Exact public authentication matrix for the mesh allowlist (service prefix included).
//!
//! `{provider_name}` means one registered connector slug, not an `/iam/` wildcard.
//! GET routes also support HEAD implicitly in Axum. Browser callbacks require a
//! consumed, cookie-bound transaction in phase 2; public does not mean unchecked.

pub const PUBLIC_AUTH_ROUTES: &[(&str, &str)] = &[
    ("GET", "/iam/.well-known/jwks.json"),
    ("GET", "/iam/api/auth/verify"),
    ("POST", "/iam/api/auth/verify"),
    ("POST", "/iam/api/auth/resend-verification"),
    ("GET", "/iam/api/auth/username/check"),
    ("POST", "/iam/api/auth/password/reset-request"),
    ("POST", "/iam/api/auth/password/reset-validate"),
    ("POST", "/iam/api/auth/password/reset-confirm"),
    ("GET", "/iam/api/auth/{provider_name}/callback"),
    ("GET", "/iam/api/auth/{provider_name}/test-callback"),
    ("GET", "/iam/api/auth/{provider_name}/signup-callback"),
];

/// Distinct probe exemptions: GET/HEAD only, never an auth-route prefix exception.
pub const PUBLIC_PROBE_PATHS: &[&str] = &["/iam/health", "/iam/ready"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_matrix_has_no_account_mutation_or_internal_exemption() {
        assert_eq!(PUBLIC_AUTH_ROUTES.len(), 11);
        assert_eq!(PUBLIC_PROBE_PATHS, &["/iam/health", "/iam/ready"]);
        assert!(PUBLIC_PROBE_PATHS
            .iter()
            .all(|path| path.ends_with("/health") || path.ends_with("/ready")));
        for (_, path) in PUBLIC_AUTH_ROUTES {
            assert!(path.starts_with("/iam/"));
            assert!(!path.contains("/internal/") && !path.contains("/api/me"));
            assert!(
                !path.ends_with("/link")
                    && !path.contains("relink")
                    && !path.ends_with("reset-authenticated")
            );
        }
    }
}
