//! Compiled fail-closed security invariants shared across oodhive services.

pub mod startup_policy;
#[cfg(feature = "wif")]
pub mod wif;

use anyhow::{bail, ensure};

#[cfg(feature = "http")]
pub use startup_policy::TlsPolicyProfile;
pub use startup_policy::{
    classify_runtime, is_strict_production_runtime, RuleOutcome, RuntimeProfile, StartupChecklist,
    StartupReport,
};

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

/// Verify server TLS invariants for a specific `RUN_ENV` and [`TlsPolicyProfile`].
///
/// Evaluates `HARDENED-002` (TLS enabled + cert/key), `HARDENED-003` (mTLS
/// client certificate & CA policy), and `HARDENED-004` (no plaintext dual-bind)
/// via [`StartupChecklist`].
///
/// # Errors
///
/// Returns an error enumerating every failing TLS or anti-dual-bind invariant.
#[cfg(feature = "http")]
pub fn validate_server_tls_invariants_for_env(
    config: &rustycog::config::ServerConfig,
    run_env: Option<&str>,
    profile: TlsPolicyProfile,
) -> anyhow::Result<()> {
    StartupChecklist::new("server", run_env)
        .rule_server_tls(config, profile)
        .enforce()?;
    Ok(())
}

/// Verify server TLS invariants against the current process `RUN_ENV` using
/// [`TlsPolicyProfile::MutualTls`] (fail-closed default for internal services).
///
/// # Errors
///
/// Returns an error if any mandatory TLS or anti-dual-bind invariant fails.
#[cfg(feature = "http")]
pub fn validate_server_tls_invariants(
    config: &rustycog::config::ServerConfig,
) -> anyhow::Result<()> {
    let run_env = std::env::var("RUN_ENV").ok();
    validate_server_tls_invariants_for_env(config, run_env.as_deref(), TlsPolicyProfile::MutualTls)
}

/// Serve a router only after enforcing [`StartupChecklist::rule_server_tls`]
/// for an explicit [`TlsPolicyProfile`].
///
/// # Errors
///
/// Returns an error when TLS invariants fail or the underlying server fails to bind/serve.
#[cfg(feature = "http")]
pub async fn serve_hardened_router_with_profile(
    app: axum::Router,
    config: rustycog::config::ServerConfig,
    profile: TlsPolicyProfile,
) -> anyhow::Result<()> {
    let run_env = std::env::var("RUN_ENV").ok();
    validate_server_tls_invariants_for_env(&config, run_env.as_deref(), profile)?;
    rustycog::http::serve_router(app, config).await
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
    serve_hardened_router_with_profile(app, config, TlsPolicyProfile::MutualTls).await
}

/// Start an SDK-owned HTTP/TLS server only after enforcing
/// [`StartupChecklist::rule_server_tls`] for an explicit [`TlsPolicyProfile`].
///
/// # Errors
///
/// Returns an error when TLS invariants fail or listener startup fails.
#[cfg(feature = "http")]
pub async fn start_hardened_router_owned_with_profile(
    app: axum::Router,
    config: rustycog::config::ServerConfig,
    profile: TlsPolicyProfile,
) -> anyhow::Result<rustycog::http::OwnedHttpServer> {
    let run_env = std::env::var("RUN_ENV").ok();
    validate_server_tls_invariants_for_env(&config, run_env.as_deref(), profile)?;
    rustycog::http::start_router_owned(app, config).await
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
    start_hardened_router_owned_with_profile(app, config, TlsPolicyProfile::MutualTls).await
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
        use super::{validate_server_tls_invariants_for_env, TlsPolicyProfile};
        use rustycog::config::ServerConfig;

        let mut cfg = ServerConfig::default();
        assert!(validate_server_tls_invariants_for_env(
            &cfg,
            Some("test"),
            TlsPolicyProfile::MutualTls
        )
        .is_ok());
        assert!(validate_server_tls_invariants_for_env(
            &cfg,
            Some("production"),
            TlsPolicyProfile::MutualTls
        )
        .is_err());

        cfg.tls_require_client_cert = true;
        assert!(validate_server_tls_invariants_for_env(
            &cfg,
            Some("test"),
            TlsPolicyProfile::MutualTls
        )
        .is_err());

        cfg.tls_enabled = true;
        assert!(validate_server_tls_invariants_for_env(
            &cfg,
            Some("test"),
            TlsPolicyProfile::MutualTls
        )
        .is_err());

        cfg.tls_client_ca_path = "/etc/certs/ca.crt".into();
        cfg.tls_cert_path = "/etc/certs/srv.crt".into();
        cfg.tls_key_path = "/etc/certs/srv.key".into();
        cfg.port = 8080;
        cfg.tls_port = 8443;
        assert!(
            validate_server_tls_invariants_for_env(&cfg, Some("test"), TlsPolicyProfile::MutualTls)
                .is_err(),
            "dual-bind HTTP:8080 + mTLS:8443 must fail closed"
        );

        cfg.port = 0;
        assert!(validate_server_tls_invariants_for_env(
            &cfg,
            Some("production"),
            TlsPolicyProfile::MutualTls
        )
        .is_ok());

        cfg.port = 8443;
        assert!(validate_server_tls_invariants_for_env(
            &cfg,
            Some("production"),
            TlsPolicyProfile::MutualTls
        )
        .is_ok());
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
