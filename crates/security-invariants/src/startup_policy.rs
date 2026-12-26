//! Generic declarative startup rule engine and hardened checklist for oodhive services.
//!
//! Every service or runtime binary evaluates a [`StartupChecklist`] before
//! binding listeners or connecting external adapters. When [`RuntimeProfile`]
//! is hardened (`production`, `staging`, `k6`, or any unknown/unset value),
//! every registered rule is evaluated and startup is refused if **any** rule
//! fails, emitting the full checklist of violations in one report.

use anyhow::bail;

use crate::{is_hardened_runtime, reject_placeholder_secret, require_run_env_value};

/// Effective runtime hardening tier derived from `RUN_ENV`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeProfile {
    /// Explicit local profile (`development`, `dev`, `test`, `local`).
    Local,
    /// Ephemeral Kind E2E harness (`k6`): hardened transport/secrets without
    /// breaking fixture-specific optional client-cert listeners.
    HardenedK6,
    /// Production, staging, unknown, or unset `RUN_ENV`: all hardened rules enforced.
    HardenedProduction,
}

/// Classify `RUN_ENV` fail-closed into a [`RuntimeProfile`].
#[must_use]
pub fn classify_runtime(run_env: Option<&str>) -> RuntimeProfile {
    if !is_hardened_runtime(run_env) {
        return RuntimeProfile::Local;
    }
    if run_env
        .map(str::trim)
        .is_some_and(|env| env.eq_ignore_ascii_case("k6"))
    {
        return RuntimeProfile::HardenedK6;
    }
    RuntimeProfile::HardenedProduction
}

/// Return `true` when `RUN_ENV` represents a strict production/staging profile
/// (anything outside `development`, `dev`, `test`, `local`, and `k6`).
#[must_use]
pub fn is_strict_production_runtime(run_env: Option<&str>) -> bool {
    matches!(
        classify_runtime(run_env),
        RuntimeProfile::HardenedProduction
    )
}

/// Listener TLS policy required by a service in hardened runtimes.
#[cfg(feature = "http")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsPolicyProfile {
    /// Internal mesh service: requires mandatory mTLS (`tls_require_client_cert = true`)
    /// in strict production and forbids plaintext dual-bind in all hardened runtimes.
    MutualTls,
    /// Mixed enrollment/mTLS listener (e.g. `Lazaret`, `oodhive-monolith`):
    /// serves uncertified enrollment endpoints alongside client-cert routes on
    /// one TLS port, so hardened mode requires TLS, a configured client CA for
    /// peer verification, and forbids plaintext dual-bind.
    TlsOptionalClientCert,
    /// Browser/SCIM TLS listener (e.g. `WorkConnect`): requires server TLS with
    /// no plaintext dual-bind in hardened runtimes; enforces full mTLS whenever
    /// `tls_require_client_cert` is enabled (such as the directory control plane).
    TlsServerOnly,
}

/// Single evaluated checklist entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleOutcome {
    /// Stable rule identifier (e.g. `HARDENED-001`).
    pub id: &'static str,
    /// Short human-readable invariant description.
    pub description: &'static str,
    /// Whether the rule passed for the current runtime profile.
    pub passed: bool,
    /// Actionable failure reason when `passed` is `false`.
    pub detail: Option<String>,
}

/// Aggregated evaluation of a [`StartupChecklist`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupReport {
    /// Service or binary name.
    pub service: String,
    /// Resolved runtime profile.
    pub profile: RuntimeProfile,
    /// Individual rule outcomes in evaluation order.
    pub checks: Vec<RuleOutcome>,
}

impl StartupReport {
    /// Return `true` if every evaluated rule passed.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.checks.iter().all(|c| c.passed)
    }

    /// Return the failing rule outcomes.
    #[must_use]
    pub fn failures(&self) -> Vec<&RuleOutcome> {
        self.checks.iter().filter(|c| !c.passed).collect()
    }
}

/// Declarative startup policy engine collecting all hardened rule checks for a
/// service before enforcing them atomically.
#[derive(Debug, Clone)]
pub struct StartupChecklist {
    service: String,
    run_env: Option<String>,
    profile: RuntimeProfile,
    checks: Vec<RuleOutcome>,
}

impl StartupChecklist {
    /// Create a checklist for an explicit `RUN_ENV` value (ideal for unit tests).
    #[must_use]
    pub fn new(service: impl Into<String>, run_env: Option<&str>) -> Self {
        Self {
            service: service.into(),
            run_env: run_env.map(str::to_owned),
            profile: classify_runtime(run_env),
            checks: Vec::new(),
        }
    }

    /// Create a checklist bound to the current process's `RUN_ENV`.
    #[must_use]
    pub fn for_process(service: impl Into<String>) -> Self {
        let env = std::env::var("RUN_ENV").ok();
        Self::new(service, env.as_deref())
    }

    /// Return the resolved [`RuntimeProfile`].
    #[must_use]
    pub const fn profile(&self) -> RuntimeProfile {
        self.profile
    }

    fn record(&mut self, id: &'static str, description: &'static str, result: Result<(), String>) {
        match result {
            Ok(()) => self.checks.push(RuleOutcome {
                id,
                description,
                passed: true,
                detail: None,
            }),
            Err(detail) => self.checks.push(RuleOutcome {
                id,
                description,
                passed: false,
                detail: Some(detail),
            }),
        }
    }

    /// `HARDENED-001`: Require an explicit, non-blank `RUN_ENV` in all profiles.
    #[must_use]
    pub fn rule_run_env_explicit(mut self) -> Self {
        let res = require_run_env_value(self.run_env.as_deref())
            .map(|_| ())
            .map_err(|e| e.to_string());
        self.record("HARDENED-001", "Explicit RUN_ENV must be set", res);
        self
    }

    /// `HARDENED-002`..`004`: Enforce listener TLS, client-cert CA, and
    /// anti-dual-bind invariants according to [`TlsPolicyProfile`].
    #[cfg(feature = "http")]
    #[must_use]
    pub fn rule_server_tls(
        mut self,
        config: &rustycog::config::ServerConfig,
        tls_profile: TlsPolicyProfile,
    ) -> Self {
        let hardened = self.profile != RuntimeProfile::Local;
        let strict_prod = self.profile == RuntimeProfile::HardenedProduction;
        let require_tls = hardened || config.tls_require_client_cert;
        self.record(
            "HARDENED-002",
            "TLS listener must be enabled with certificate and key",
            check_tls_enabled(config, require_tls),
        );
        let require_client_cert = config.tls_require_client_cert
            || (strict_prod && tls_profile == TlsPolicyProfile::MutualTls);
        let require_client_ca = require_client_cert
            || (hardened && tls_profile == TlsPolicyProfile::TlsOptionalClientCert);
        self.record(
            "HARDENED-003",
            "Mutual TLS client certificate and CA requirements",
            check_client_cert_policy(config, require_client_cert, require_client_ca),
        );
        let forbid_dual_bind = hardened || config.tls_require_client_cert;
        self.record(
            "HARDENED-004",
            "Plaintext dual-bind port forbidden alongside TLS/mTLS",
            check_no_dual_bind(config, forbid_dual_bind),
        );
        self
    }

    /// `HARDENED-005`: Require an `https://` endpoint URL in hardened runtimes.
    #[must_use]
    pub fn rule_https_endpoint(mut self, id: &'static str, label: &str, url: &str) -> Self {
        let res = if self.profile == RuntimeProfile::Local
            || url.trim().to_ascii_lowercase().starts_with("https://")
        {
            Ok(())
        } else {
            Err(format!("{label} must use https:// in hardened runtimes"))
        };
        self.record(
            id,
            "Outbound endpoint must use HTTPS in hardened runtimes",
            res,
        );
        self
    }

    /// `HARDENED-006`: Require TLS (`rediss://` + CA cert) and file-backed
    /// password for Redis KV in hardened runtimes.
    #[must_use]
    pub fn rule_redis_tls(
        mut self,
        label: &str,
        url: &str,
        has_ca_cert: bool,
        has_password_file: bool,
    ) -> Self {
        let res = if self.profile == RuntimeProfile::Local {
            Ok(())
        } else if !url.trim().to_ascii_lowercase().starts_with("rediss://") {
            Err(format!("{label} must use rediss:// in hardened runtimes"))
        } else if !has_ca_cert {
            Err(format!(
                "{label} requires tls_ca_cert_path in hardened runtimes"
            ))
        } else if !has_password_file {
            Err(format!(
                "{label} requires password_file in hardened runtimes"
            ))
        } else {
            Ok(())
        };
        self.record(
            "HARDENED-006",
            "Redis KV must use TLS (rediss://), CA bundle, and password_file",
            res,
        );
        self
    }

    /// `HARDENED-007`: Reject empty or placeholder secrets in hardened runtimes.
    #[must_use]
    pub fn rule_no_placeholder_secret(mut self, id: &'static str, name: &str, value: &str) -> Self {
        let res = reject_placeholder_secret(name, value, self.run_env.as_deref())
            .map_err(|e| e.to_string());
        self.record(id, "Secret must not be empty or placeholder", res);
        self
    }

    /// `HARDENED-008`: Require runtime `PostgreSQL` pools to connect as a
    /// non-superuser `NOBYPASSRLS` role in hardened runtimes (`k6` and production)
    /// so `FORCE ROW LEVEL SECURITY` policies cannot be silently bypassed.
    #[must_use]
    pub fn rule_postgres_nobypassrls(
        mut self,
        role_name: &str,
        is_superuser: bool,
        can_bypass_rls: bool,
    ) -> Self {
        let trimmed = role_name.trim();
        let res = if self.profile == RuntimeProfile::Local {
            Ok(())
        } else if trimmed.is_empty() {
            Err("runtime PostgreSQL role name is empty".to_owned())
        } else if is_superuser || can_bypass_rls {
            Err(format!(
                "runtime PostgreSQL role `{trimmed}` must satisfy NOT rolsuper AND NOT rolbypassrls (rolsuper={is_superuser}, rolbypassrls={can_bypass_rls})"
            ))
        } else {
            Ok(())
        };
        self.record(
            "HARDENED-008",
            "Runtime PostgreSQL pool must connect as a non-superuser NOBYPASSRLS role",
            res,
        );
        self
    }

    /// Register a service-specific custom rule in the checklist.
    #[must_use]
    pub fn rule_custom(
        mut self,
        id: &'static str,
        description: &'static str,
        hardened_only: bool,
        passed: bool,
        remediation: impl Into<String>,
    ) -> Self {
        let res = if (hardened_only && self.profile == RuntimeProfile::Local) || passed {
            Ok(())
        } else {
            Err(remediation.into())
        };
        self.record(id, description, res);
        self
    }

    /// Evaluate and return the checklist report without aborting.
    #[must_use]
    pub fn evaluate(&self) -> StartupReport {
        StartupReport {
            service: self.service.clone(),
            profile: self.profile,
            checks: self.checks.clone(),
        }
    }

    /// Enforce every registered rule, refusing startup if **any** rule fails.
    ///
    /// # Errors
    ///
    /// Returns an error enumerating every failing checklist item.
    pub fn enforce(self) -> anyhow::Result<StartupReport> {
        let report = self.evaluate();
        let failures = report.failures();
        if failures.is_empty() {
            return Ok(report);
        }
        let mut lines = Vec::with_capacity(failures.len());
        for failure in failures {
            let reason = failure.detail.as_deref().unwrap_or(failure.description);
            lines.push(format!("  - [FAIL] {}: {reason}", failure.id));
        }
        bail!(
            "Refusing to start `{}` ({:?}): {} hardened startup rule(s) failed:\n{}",
            report.service,
            report.profile,
            lines.len(),
            lines.join("\n")
        );
    }
}

#[cfg(feature = "http")]
fn check_tls_enabled(
    config: &rustycog::config::ServerConfig,
    required: bool,
) -> Result<(), String> {
    if !required {
        return Ok(());
    }
    if !config.tls_enabled {
        return Err("tls_enabled must be true (fail-closed)".to_owned());
    }
    if config.tls_require_client_cert
        && config.tls_cert_path.trim().is_empty()
        && config.tls_key_path.trim().is_empty()
    {
        return Ok(());
    }
    if config.tls_cert_path.trim().is_empty() || config.tls_key_path.trim().is_empty() {
        return Err(
            "tls_cert_path and tls_key_path must be configured when TLS is mandatory".to_owned(),
        );
    }
    Ok(())
}

#[cfg(feature = "http")]
fn check_client_cert_policy(
    config: &rustycog::config::ServerConfig,
    require_client_cert: bool,
    require_client_ca: bool,
) -> Result<(), String> {
    if require_client_cert && !config.tls_require_client_cert {
        return Err(
            "tls_require_client_cert must be true for internal mesh services in production"
                .to_owned(),
        );
    }
    if require_client_ca && config.tls_client_ca_path.trim().is_empty() {
        return Err(
            "tls_client_ca_path must be configured when client certificates are enforced or verified (fail-closed)"
                .to_owned(),
        );
    }
    Ok(())
}

#[cfg(feature = "http")]
fn check_no_dual_bind(
    config: &rustycog::config::ServerConfig,
    forbid_dual_bind: bool,
) -> Result<(), String> {
    if !forbid_dual_bind {
        return Ok(());
    }
    let dual_bind = config.port != 0 && config.port != config.tls_port;
    if dual_bind {
        return Err(format!(
            "plaintext dual-bind forbidden (port={} != tls_port={}; set port = 0 or port == tls_port)",
            config.port, config.tls_port
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{classify_runtime, is_strict_production_runtime, RuntimeProfile, StartupChecklist};

    #[test]
    fn runtime_profile_classifies_local_k6_and_production_fail_closed() {
        assert_eq!(classify_runtime(Some("development")), RuntimeProfile::Local);
        assert_eq!(classify_runtime(Some("test")), RuntimeProfile::Local);
        assert_eq!(classify_runtime(Some("k6")), RuntimeProfile::HardenedK6);
        assert_eq!(
            classify_runtime(Some("production")),
            RuntimeProfile::HardenedProduction
        );
        assert_eq!(classify_runtime(None), RuntimeProfile::HardenedProduction);
        assert!(!is_strict_production_runtime(Some("k6")));
        assert!(is_strict_production_runtime(Some("production")));
        assert!(is_strict_production_runtime(None));
    }

    #[test]
    fn checklist_collects_all_failures_in_one_report_and_passes_when_valid() {
        let report = StartupChecklist::new("demo", Some("production"))
            .rule_run_env_explicit()
            .rule_https_endpoint("HARDENED-005", "Vault", "http://vault.internal:8200")
            .rule_redis_tls("Lazaret KV", "redis://127.0.0.1:6379", false, false)
            .rule_no_placeholder_secret("HARDENED-007", "HMAC", "change-me-dev")
            .rule_custom(
                "HARDENED-008",
                "Non-superuser DB",
                true,
                false,
                "Switch DB role to NOBYPASSRLS",
            )
            .enforce();
        let err = report.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains("4 hardened startup rule(s) failed"), "{err}");
        assert!(err.contains("HARDENED-005"), "{err}");
        assert!(err.contains("HARDENED-006"), "{err}");
        assert!(err.contains("HARDENED-007"), "{err}");
        assert!(err.contains("HARDENED-008"), "{err}");

        let ok = StartupChecklist::new("demo", Some("production"))
            .rule_run_env_explicit()
            .rule_https_endpoint("HARDENED-005", "Vault", "https://vault.internal:8200")
            .rule_redis_tls("Lazaret KV", "rediss://redis.internal:6379", true, true)
            .rule_no_placeholder_secret("HARDENED-007", "HMAC", "real-high-entropy-secret-value")
            .rule_custom("HARDENED-008", "Non-superuser DB", true, true, "unused")
            .enforce();
        assert!(ok.is_ok());

        let local_ok = StartupChecklist::new("demo", Some("development"))
            .rule_run_env_explicit()
            .rule_https_endpoint("HARDENED-005", "Vault", "http://127.0.0.1:8200")
            .rule_redis_tls("Lazaret KV", "redis://127.0.0.1:6379", false, false)
            .rule_no_placeholder_secret("HARDENED-007", "HMAC", "change-me-dev")
            .rule_custom("HARDENED-008", "Non-superuser DB", true, false, "skipped")
            .enforce();
        assert!(local_ok.is_ok());
    }

    #[cfg(feature = "http")]
    #[test]
    fn server_tls_rule_enforces_profiles_across_local_k6_and_production() {
        use super::TlsPolicyProfile;
        use rustycog::config::ServerConfig;

        let plain = ServerConfig::default();
        assert!(StartupChecklist::new("hive", Some("development"))
            .rule_server_tls(&plain, TlsPolicyProfile::MutualTls)
            .enforce()
            .is_ok());
        assert!(StartupChecklist::new("hive", Some("production"))
            .rule_server_tls(&plain, TlsPolicyProfile::MutualTls)
            .enforce()
            .is_err());

        let tls_no_client_cert = ServerConfig {
            port: 0,
            tls_enabled: true,
            tls_port: 8443,
            tls_cert_path: "/certs/srv.crt".into(),
            tls_key_path: "/certs/srv.key".into(),
            tls_client_ca_path: "/certs/ca.crt".into(),
            tls_require_client_cert: false,
            ..ServerConfig::default()
        };
        assert!(StartupChecklist::new("hive", Some("production"))
            .rule_server_tls(&tls_no_client_cert, TlsPolicyProfile::MutualTls)
            .enforce()
            .is_err());
        assert!(StartupChecklist::new("hive", Some("k6"))
            .rule_server_tls(&tls_no_client_cert, TlsPolicyProfile::MutualTls)
            .enforce()
            .is_ok());
        assert!(StartupChecklist::new("lazaret", Some("production"))
            .rule_server_tls(&tls_no_client_cert, TlsPolicyProfile::TlsOptionalClientCert)
            .enforce()
            .is_ok());
        assert!(StartupChecklist::new("work-connect", Some("production"))
            .rule_server_tls(&tls_no_client_cert, TlsPolicyProfile::TlsServerOnly)
            .enforce()
            .is_ok());

        let dual_bind = ServerConfig {
            port: 8080,
            ..tls_no_client_cert.clone()
        };
        assert!(StartupChecklist::new("lazaret", Some("production"))
            .rule_server_tls(&dual_bind, TlsPolicyProfile::TlsOptionalClientCert)
            .enforce()
            .is_err());

        let missing_ca = ServerConfig {
            tls_client_ca_path: String::new(),
            ..tls_no_client_cert.clone()
        };
        assert!(StartupChecklist::new("lazaret", Some("production"))
            .rule_server_tls(&missing_ca, TlsPolicyProfile::TlsOptionalClientCert)
            .enforce()
            .is_err());
        assert!(StartupChecklist::new("work-connect", Some("production"))
            .rule_server_tls(&missing_ca, TlsPolicyProfile::TlsServerOnly)
            .enforce()
            .is_ok());

        let full_mtls = ServerConfig {
            tls_require_client_cert: true,
            ..tls_no_client_cert
        };
        assert!(StartupChecklist::new("hive", Some("production"))
            .rule_server_tls(&full_mtls, TlsPolicyProfile::MutualTls)
            .enforce()
            .is_ok());
    }

    #[test]
    fn postgres_nobypassrls_rule_enforced_in_k6_and_production_only() {
        assert!(StartupChecklist::new("hive", Some("development"))
            .rule_postgres_nobypassrls("postgres", true, true)
            .enforce()
            .is_ok());
        assert!(StartupChecklist::new("hive", Some("k6"))
            .rule_postgres_nobypassrls("postgres", true, true)
            .enforce()
            .is_err());
        assert!(StartupChecklist::new("hive", Some("production"))
            .rule_postgres_nobypassrls("hive_bypass", false, true)
            .enforce()
            .is_err());
        assert!(StartupChecklist::new("hive", Some("production"))
            .rule_postgres_nobypassrls("   ", false, false)
            .enforce()
            .is_err());
        assert!(StartupChecklist::new("hive", Some("k6"))
            .rule_postgres_nobypassrls("hive_app", false, false)
            .enforce()
            .is_ok());
        assert!(StartupChecklist::new("manifesto", Some("production"))
            .rule_postgres_nobypassrls("manifesto_app", false, false)
            .enforce()
            .is_ok());
    }
}
