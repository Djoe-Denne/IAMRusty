use rustycog::config::ServerConfig;

pub struct MonolithConfig {
    pub server: ServerConfig,
    pub iam: iam_configuration::AppConfig,
    pub telegraph: telegraph_configuration::TelegraphConfig,
    pub hive: hive_configuration::AppConfig,
    pub manifesto: manifesto_configuration::AppConfig,
    pub lazaret: lazaret_configuration::AppConfig,
}

/// Overlay TLS for `rustycog` dual-bind (HTTP 8080 + HTTPS `tls_port`).
/// Default off so host J1 (`just monolith`) stays plain HTTP.
///
/// When enabled (J3 kind overlay), Lazaret nest `ensure_boot_tls` and identity CA
/// paths are aligned to the same files rustycog uses as `tls_client_ca_path`.
///
/// # Errors
///
/// Returns an error if any nested service config cannot be loaded.
pub fn load_monolith_config() -> anyhow::Result<MonolithConfig> {
    let iam = iam_configuration::load_config()?;
    let telegraph = telegraph_configuration::load_config()?;
    let hive = hive_configuration::load_config()?;
    let manifesto = manifesto_configuration::load_config()?;
    let mut lazaret = lazaret_configuration::load_config()?;
    validate_principal_policies(
        &iam.jwt.platform_issuer(),
        &[
            &hive.auth.jwt,
            &telegraph.auth.jwt,
            &manifesto.auth.jwt,
            &lazaret.auth.jwt,
        ],
    )?;

    let run_env = std::env::var("RUN_ENV").ok();
    let port_override = std::env::var("OODHIVE_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok());
    let require_client_cert = env_truthy("OODHIVE_TLS_REQUIRE_CLIENT_CERT");
    let overlay = overlay_tls_from_env();
    if let Some(tls) = &overlay {
        apply_lazaret_tls_overlay(&mut lazaret, tls);
    }
    let server = build_monolith_server_config(
        run_env.as_deref(),
        overlay,
        port_override,
        require_client_cert,
    )?;

    Ok(MonolithConfig {
        server,
        iam,
        telegraph,
        hive,
        manifesto,
        lazaret,
    })
}

fn validate_principal_policies(
    expected_platform_issuer: &str,
    configs: &[&rustycog::config::JwtAuthConfig],
) -> anyhow::Result<()> {
    let mut historical_window = None;
    for config in configs {
        let issuer = config
            .platform_issuer
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("PRINCIPAL_POLICY_UNAVAILABLE"))?;
        let historical = config
            .allow_historical_platform_issuer
            .ok_or_else(|| anyhow::anyhow!("PRINCIPAL_POLICY_UNAVAILABLE"))?;
        rustycog::permission::PrincipalPolicy::new(issuer, historical)?;
        if issuer != expected_platform_issuer
            || historical_window.is_some_and(|previous| previous != historical)
        {
            anyhow::bail!("PRINCIPAL_INVALID");
        }
        historical_window = Some(historical);
    }
    Ok(())
}

fn build_monolith_server_config(
    run_env: Option<&str>,
    overlay: Option<OverlayTls>,
    port_override: Option<u16>,
    require_client_cert: bool,
) -> anyhow::Result<ServerConfig> {
    let hardened = security_invariants::is_hardened_runtime(run_env);
    let tls_enabled = overlay.is_some();
    let default_port = if tls_enabled || hardened { 0 } else { 8080 };
    let port = port_override.unwrap_or(default_port);
    let server = match overlay {
        None => ServerConfig {
            host: "0.0.0.0".to_string(),
            port,
            tls_enabled: false,
            tls_cert_path: String::new(),
            tls_key_path: String::new(),
            tls_client_ca_path: String::new(),
            tls_require_client_cert: require_client_cert,
            tls_port: 0,
        },
        Some(tls) => ServerConfig {
            host: "0.0.0.0".to_string(),
            port,
            tls_enabled: true,
            tls_cert_path: tls.cert_path,
            tls_key_path: tls.key_path,
            tls_client_ca_path: tls.client_ca_path,
            tls_require_client_cert: require_client_cert,
            tls_port: tls.port,
        },
    };
    let tls_profile = if server.tls_require_client_cert {
        security_invariants::TlsPolicyProfile::MutualTls
    } else {
        security_invariants::TlsPolicyProfile::TlsOptionalClientCert
    };
    security_invariants::StartupChecklist::new("oodhive-monolith", run_env)
        .rule_run_env_explicit()
        .rule_server_tls(&server, tls_profile)
        .enforce()?;
    Ok(server)
}

struct OverlayTls {
    port: u16,
    cert_path: String,
    key_path: String,
    client_ca_path: String,
    ca_key_path: String,
}

fn apply_lazaret_tls_overlay(lazaret: &mut lazaret_configuration::AppConfig, tls: &OverlayTls) {
    // Nest Lazaret: generate-if-absent leaf + write trust anchor (T13).
    lazaret.server.tls_enabled = true;
    lazaret.server.tls_cert_path.clone_from(&tls.cert_path);
    lazaret.server.tls_key_path.clone_from(&tls.key_path);
    lazaret
        .server
        .tls_client_ca_path
        .clone_from(&tls.client_ca_path);
    lazaret.server.tls_port = tls.port;
    // Same CA instance for enroll signing and rustycog client CA.
    lazaret
        .identity
        .ca_cert_pem_path
        .clone_from(&tls.client_ca_path);
    lazaret
        .identity
        .ca_key_pem_path
        .clone_from(&tls.ca_key_path);
}

fn overlay_tls_from_lookup(get: impl Fn(&str) -> Option<String>) -> Option<OverlayTls> {
    if !is_truthy(get("OODHIVE_TLS_ENABLED").as_deref()) {
        return None;
    }
    let port = get("OODHIVE_TLS_PORT")
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(8443);
    let cert_path = get("OODHIVE_TLS_CERT_PATH").unwrap_or_else(|| "/app/certs/server.crt".into());
    let key_path = get("OODHIVE_TLS_KEY_PATH").unwrap_or_else(|| "/app/certs/server.key".into());
    let client_ca_path =
        get("OODHIVE_TLS_CLIENT_CA_PATH").unwrap_or_else(|| "/app/certs/ca.crt".into());
    let ca_key_path = get("OODHIVE_TLS_CA_KEY_PATH").unwrap_or_else(|| "/app/certs/ca.key".into());
    Some(OverlayTls {
        port,
        cert_path,
        key_path,
        client_ca_path,
        ca_key_path,
    })
}

fn overlay_tls_from_env() -> Option<OverlayTls> {
    overlay_tls_from_lookup(|key| std::env::var(key).ok())
}

fn is_truthy(value: Option<&str>) -> bool {
    matches!(
        value,
        Some("1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON")
    )
}

fn env_truthy(key: &str) -> bool {
    is_truthy(std::env::var(key).ok().as_deref())
}

#[cfg(test)]
mod principal_policy_tests {
    use super::*;

    #[test]
    fn monolith_principal_policy_is_explicit_and_consistent() {
        let configured = rustycog::config::JwtAuthConfig {
            platform_issuer: Some("https://platform.example/iam".into()),
            allow_historical_platform_issuer: Some(false),
            ..Default::default()
        };
        assert!(validate_principal_policies(
            "https://platform.example/iam",
            &[&configured, &configured]
        )
        .is_ok());
        let mut foreign = configured.clone();
        foreign.platform_issuer = Some("https://independent.example/iam".into());
        assert!(validate_principal_policies(
            "https://platform.example/iam",
            &[&configured, &foreign]
        )
        .is_err());
        foreign = configured.clone();
        foreign.allow_historical_platform_issuer = Some(true);
        assert!(validate_principal_policies(
            "https://platform.example/iam",
            &[&configured, &foreign]
        )
        .is_err());
        assert!(validate_principal_policies(
            "https://platform.example/iam",
            &[&rustycog::config::JwtAuthConfig::default()]
        )
        .is_err());
    }

    #[test]
    fn monolith_server_config_enforces_hardened_startup_checklist() {
        let tls = || OverlayTls {
            port: 8443,
            cert_path: "/app/certs/server.crt".into(),
            key_path: "/app/certs/server.key".into(),
            client_ca_path: "/app/certs/ca.crt".into(),
            ca_key_path: "/app/certs/ca.key".into(),
        };
        assert!(
            build_monolith_server_config(Some("development"), None, None, false)
                .is_ok_and(|cfg| cfg.port == 8080 && !cfg.tls_enabled)
        );
        assert!(build_monolith_server_config(Some("production"), None, None, false).is_err());
        assert!(
            build_monolith_server_config(Some("production"), Some(tls()), Some(8080), false)
                .is_err()
        );
        assert!(
            build_monolith_server_config(Some("production"), Some(tls()), None, false)
                .is_ok_and(|cfg| cfg.port == 0 && cfg.tls_enabled && cfg.tls_port == 8443)
        );
        assert!(
            build_monolith_server_config(Some("production"), Some(tls()), None, true)
                .is_ok_and(|cfg| cfg.port == 0 && cfg.tls_require_client_cert)
        );
        assert!(build_monolith_server_config(None, Some(tls()), None, false).is_err());
        assert!(!env_truthy("OODHIVE_TEST_UNSET_ENV_KEY_XYZ"));
        assert!(overlay_tls_from_env().is_none());
        let resolved = overlay_tls_from_lookup(|k| match k {
            "OODHIVE_TLS_ENABLED" => Some("true".into()),
            "OODHIVE_TLS_PORT" => Some("9443".into()),
            _ => None,
        })
        .expect("overlay");
        assert_eq!(resolved.port, 9443);
        let mut lazaret = lazaret_configuration::AppConfig::default();
        apply_lazaret_tls_overlay(&mut lazaret, &resolved);
        assert!(lazaret.server.tls_enabled);
        assert_eq!(lazaret.server.tls_port, 9443);
        assert_eq!(lazaret.identity.ca_cert_pem_path, "/app/certs/ca.crt");
    }
}
