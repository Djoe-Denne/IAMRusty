//! Compiled fail-closed security invariants shared across oodhive services.

use anyhow::{bail, ensure};

/// Return `true` when `RUN_ENV` is unset, empty, or anything outside explicit
/// local development/test profiles (`development`, `dev`, `test`, `local`).
///
/// Every security gate must call this helper rather than hand-rolling a
/// fail-open allowlist check.
#[must_use]
pub fn is_hardened_runtime(run_env: Option<&str>) -> bool {
    let Some(env) = run_env.map(str::trim).filter(|env| !env.is_empty()) else {
        return true;
    };
    !(env.eq_ignore_ascii_case("development")
        || env.eq_ignore_ascii_case("dev")
        || env.eq_ignore_ascii_case("test")
        || env.eq_ignore_ascii_case("local"))
}

/// Convenience wrapper reading `RUN_ENV` from the current process environment.
#[must_use]
pub fn is_hardened_process_env() -> bool {
    is_hardened_runtime(std::env::var("RUN_ENV").ok().as_deref())
}

/// Require an explicit non-empty `RUN_ENV` value before starting a service binary.
///
/// # Errors
///
/// Returns an error when `run_env` is `None`, empty, or whitespace-only so no
/// service can silently start under an implicit development profile.
pub fn require_run_env_value(run_env: Option<&str>) -> anyhow::Result<String> {
    let Some(env) = run_env.map(str::trim).filter(|env| !env.is_empty()) else {
        bail!("RUN_ENV must be explicitly set before starting oodhive services (refusing implicit startup)");
    };
    Ok(env.to_owned())
}

/// Require `RUN_ENV` to be explicitly set in the current process environment.
///
/// # Errors
///
/// Returns an error when `RUN_ENV` is absent or whitespace-only.
pub fn require_run_env() -> anyhow::Result<String> {
    require_run_env_value(std::env::var("RUN_ENV").ok().as_deref())
}

/// Reject empty or placeholder secret values in hardened runtimes.
///
/// # Errors
///
/// Returns an error when `is_hardened_runtime(run_env)` is `true` and `value`
/// is empty or matches a known development placeholder prefix.
pub fn reject_placeholder_secret(
    name: &str,
    value: &str,
    run_env: Option<&str>,
) -> anyhow::Result<()> {
    if !is_hardened_runtime(run_env) {
        return Ok(());
    }
    let trimmed = value.trim();
    ensure!(
        !trimmed.is_empty(),
        "{name} must be configured in hardened runtimes"
    );
    let lower = trimmed.to_ascii_lowercase();
    for forbidden in ["change-me", "changeme", "replace-me", "example-secret"] {
        if lower.contains(forbidden) {
            bail!("{name} must not use a placeholder value in hardened runtimes");
        }
    }
    Ok(())
}

/// Verify server TLS invariants before binding any listening socket.
///
/// Forbids:
/// - `tls_require_client_cert = true` when TLS is disabled.
/// - `tls_require_client_cert = true` without a client CA bundle.
/// - Plaintext dual-bind (`port != 0 && port != tls_port`) when
///   `tls_require_client_cert = true`, preventing unauthenticated cleartext
///   bypass alongside an mTLS listener.
///
/// # Errors
///
/// Returns an error if any mandatory TLS or anti-dual-bind invariant fails.
#[cfg(feature = "http")]
pub fn validate_server_tls_invariants(
    config: &rustycog::config::ServerConfig,
) -> anyhow::Result<()> {
    if config.tls_require_client_cert {
        ensure!(
            config.tls_enabled,
            "tls_require_client_cert requires tls_enabled = true (fail-closed)"
        );
        ensure!(
            !config.tls_client_ca_path.trim().is_empty(),
            "tls_require_client_cert requires tls_client_ca_path (fail-closed)"
        );
        let dual_bind = config.port != 0 && config.port != config.tls_port;
        ensure!(
            !dual_bind,
            "tls_require_client_cert forbids plaintext dual-bind (set port = 0 or port == tls_port)"
        );
    }
    Ok(())
}

/// Serve a router only after enforcing [`validate_server_tls_invariants`].
///
/// Services must call this helper (or [`start_hardened_router_owned`] /
/// `rustycog::http::start_workload_router_owned`) instead of calling
/// `rustycog::http::serve_router` or `rustycog::http::start_router_owned` directly.
///
/// # Errors
///
/// Returns an error when TLS invariants fail or the underlying server fails to bind/serve.
#[cfg(feature = "http")]
pub async fn serve_hardened_router(
    app: axum::Router,
    config: rustycog::config::ServerConfig,
) -> anyhow::Result<()> {
    validate_server_tls_invariants(&config)?;
    rustycog::http::serve_router(app, config).await
}

/// Start an SDK-owned HTTP/TLS server only after enforcing
/// [`validate_server_tls_invariants`], preventing plaintext dual-bind alongside mTLS.
///
/// # Errors
///
/// Returns an error when TLS invariants fail or listener startup fails.
#[cfg(feature = "http")]
pub async fn start_hardened_router_owned(
    app: axum::Router,
    config: rustycog::config::ServerConfig,
) -> anyhow::Result<rustycog::http::OwnedHttpServer> {
    validate_server_tls_invariants(&config)?;
    rustycog::http::start_router_owned(app, config).await
}

#[cfg(test)]
mod tests {
    use super::{is_hardened_runtime, reject_placeholder_secret, require_run_env_value};

    #[test]
    fn require_run_env_refuses_missing_or_blank_and_accepts_explicit_values() {
        for missing in [None, Some(""), Some("   ")] {
            assert!(
                require_run_env_value(missing).is_err(),
                "expected refusal for {missing:?}"
            );
        }
        assert_eq!(
            require_run_env_value(Some(" production ")).ok().as_deref(),
            Some("production")
        );
        assert_eq!(
            require_run_env_value(Some("test")).ok().as_deref(),
            Some("test")
        );
    }

    #[test]
    fn hardened_runtime_fails_closed_for_none_empty_and_unknown_values() {
        for env in [
            None,
            Some(""),
            Some("   "),
            Some("production"),
            Some("prod"),
            Some("staging"),
            Some("preprod"),
            Some("custom-cluster"),
        ] {
            assert!(is_hardened_runtime(env), "expected hardened for {env:?}");
        }
        for local in [
            Some("development"),
            Some("DEV"),
            Some("test"),
            Some(" Local "),
        ] {
            assert!(!is_hardened_runtime(local), "expected local for {local:?}");
        }
    }

    #[test]
    fn placeholder_secret_rejected_only_in_hardened_runtimes() {
        assert!(reject_placeholder_secret("HMAC", "change-me-dev", Some("development")).is_ok());
        assert!(reject_placeholder_secret("HMAC", "", Some("test")).is_ok());
        assert!(reject_placeholder_secret("HMAC", "", None).is_err());
        assert!(
            reject_placeholder_secret("HMAC", "change-me-set-via-env", Some("production")).is_err()
        );
        assert!(reject_placeholder_secret("HMAC", "changeme123", None).is_err());
        assert!(
            reject_placeholder_secret("HMAC", "actual-high-entropy-value-0123456789", None).is_ok()
        );
    }

    #[cfg(feature = "http")]
    #[test]
    fn tls_invariants_forbid_plaintext_dual_bind_with_mandatory_mtls() {
        use super::validate_server_tls_invariants;
        use rustycog::config::ServerConfig;

        let mut cfg = ServerConfig::default();
        assert!(validate_server_tls_invariants(&cfg).is_ok());

        cfg.tls_require_client_cert = true;
        assert!(validate_server_tls_invariants(&cfg).is_err());

        cfg.tls_enabled = true;
        assert!(validate_server_tls_invariants(&cfg).is_err());

        cfg.tls_client_ca_path = "/etc/certs/ca.crt".into();
        cfg.port = 8080;
        cfg.tls_port = 8443;
        assert!(
            validate_server_tls_invariants(&cfg).is_err(),
            "dual-bind HTTP:8080 + mTLS:8443 must fail closed"
        );

        cfg.port = 0;
        assert!(validate_server_tls_invariants(&cfg).is_ok());

        cfg.port = 8443;
        assert!(validate_server_tls_invariants(&cfg).is_ok());
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn serve_hardened_router_rejects_dual_bind_before_binding_socket() {
        use super::{serve_hardened_router, start_hardened_router_owned};
        use rustycog::config::ServerConfig;

        let cfg = ServerConfig {
            tls_enabled: true,
            tls_require_client_cert: true,
            tls_client_ca_path: "/etc/certs/ca.crt".into(),
            port: 8080,
            tls_port: 8443,
            ..ServerConfig::default()
        };
        let err = serve_hardened_router(axum::Router::new(), cfg.clone())
            .await
            .expect_err("dual-bind under mandatory mTLS must fail closed");
        assert!(err.to_string().contains("dual-bind"));

        let owned_err = start_hardened_router_owned(axum::Router::new(), cfg)
            .await
            .err()
            .expect("owned dual-bind under mandatory mTLS must fail closed");
        assert!(owned_err.to_string().contains("dual-bind"));
    }
}
