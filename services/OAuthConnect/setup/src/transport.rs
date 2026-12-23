//! Startup-only HTTP construction; no permissive test/production fallback.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use oauth_connect_configuration::{
    validate_config, AppConfig, OpenBaoAuthConfig, OpenBaoConfig, ProviderConfig, SecretsMode,
    VendorTransportSecurity,
};
use oauth_connect_infra::{HTTP_CONNECT_TIMEOUT, HTTP_REQUEST_TIMEOUT};
use reqwest::Client;
use rustycog::core::error::DomainError;

const CA_CERT_LIMIT: u64 = 1024 * 1024;

/// Build one injected HTTP client using the provider's explicit transport/CA mode.
///
/// Verification is enabled by default. Redirects, retries and ambient proxies are
/// disabled; only gzip decompression is enabled, with infra's fixed timeouts.
/// Infra must separately bound the decompressed body before parsing.
///
/// # Errors
/// Returns a sanitized domain error for an invalid provider, an unreadable,
/// nonregular, oversized or invalid PEM roots file, or client construction failure.
pub fn build_http_client(provider: &ProviderConfig) -> Result<Client, DomainError> {
    let run_env = std::env::var("RUN_ENV").ok();
    build_http_client_for_env(provider, run_env.as_deref())
}

fn is_hardened_runtime(run_env: Option<&str>) -> bool {
    run_env.is_some_and(|env| {
        let trimmed = env.trim();
        trimmed.eq_ignore_ascii_case("production")
            || trimmed.eq_ignore_ascii_case("prod")
            || trimmed.eq_ignore_ascii_case("staging")
    })
}

/// Build an injected HTTP client while refusing insecure vendor TLS modes in
/// production or staging runtimes.
///
/// # Errors
/// Returns a sanitized domain error when transport verification is disabled in
/// production/staging or client construction fails.
pub fn build_http_client_for_env(
    provider: &ProviderConfig,
    run_env: Option<&str>,
) -> Result<Client, DomainError> {
    validate_provider_declaration(provider)?;
    let insecure = provider.transport_security != VendorTransportSecurity::Verified;
    if insecure && is_hardened_runtime(run_env) {
        return Err(invalid());
    }
    let mut builder = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(HTTP_REQUEST_TIMEOUT)
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .gzip(true)
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .danger_accept_invalid_certs(insecure)
        .danger_accept_invalid_hostnames(insecure);
    if let Some(path) = &provider.ca_cert_file {
        let pem = read_roots(path)?;
        let certificates = reqwest::Certificate::from_pem_bundle(&pem).map_err(|_| invalid())?;
        if certificates.is_empty() {
            return Err(invalid());
        }
        for certificate in certificates {
            builder = builder.add_root_certificate(certificate);
        }
    }
    builder.build().map_err(|_| invalid())
}

fn validate_provider_declaration(provider: &ProviderConfig) -> Result<(), DomainError> {
    // This API has no global OpenBao input and must not resolve secrets. Supply
    // a shape-only, in-memory block to reuse the entire provider validator while
    // preserving the original mode/references. No token file is opened here.
    // resolve_secrets validates the *actual* global block before any acquisition.
    let openbao = (provider.secrets_mode == SecretsMode::Openbao).then(|| OpenBaoConfig {
        endpoint: "https://declarative-validation.invalid".to_owned(),
        auth: OpenBaoAuthConfig::TokenFile {
            path: PathBuf::from("declarative-validation-only"),
        },
        allow_loopback_http: false,
        ca_cert_file: None,
    });
    let declaration = AppConfig {
        providers: vec![provider.clone()],
        openbao,
        ..AppConfig::default()
    };
    validate_config(&declaration).map_err(|_| invalid())
}

fn read_roots(path: &Path) -> Result<Vec<u8>, DomainError> {
    let metadata = std::fs::metadata(path).map_err(|_| invalid())?;
    if !metadata.is_file() || metadata.len() > CA_CERT_LIMIT {
        return Err(invalid());
    }
    let file = File::open(path).map_err(|_| invalid())?;
    let metadata = file.metadata().map_err(|_| invalid())?;
    if !metadata.is_file() || metadata.len() > CA_CERT_LIMIT {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(CA_CERT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > CA_CERT_LIMIT {
        return Err(invalid());
    }
    Ok(bytes)
}

fn invalid() -> DomainError {
    DomainError::InvalidInput {
        message: "OAuthConnect HTTP client construction failed".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::build_http_client_for_env;
    use oauth_connect_configuration::{
        OidcProfile, ProviderConfig, ProviderProfile, SecretsMode, TokenAuthMethod,
        VendorTransportSecurity,
    };

    fn sample_provider(security: VendorTransportSecurity) -> ProviderConfig {
        ProviderConfig {
            id: "corp".to_owned(),
            client_id: "client-id".to_owned(),
            redirect_uris: vec!["https://app.example.invalid/callback".to_owned()],
            scopes: vec!["openid".to_owned()],
            pkce_supported: true,
            secrets_mode: SecretsMode::Direct,
            client_secret: Some("unit-client-value".to_owned()),
            hmac_secret: Some("0123456789abcdef0123456789abcdef".to_owned()),
            client_secret_ref: None,
            hmac_secret_ref: None,
            transport_security: security,
            ca_cert_file: None,
            token_auth_method: TokenAuthMethod::ClientSecretBasic,
            profile: ProviderProfile::Oidc(OidcProfile {
                issuer: "https://idp.example.invalid".to_owned(),
                allowed_endpoint_origins: vec!["https://idp.example.invalid".to_owned()],
            }),
        }
    }

    #[test]
    fn production_and_staging_refuse_insecure_vendor_transport() {
        for mode in [
            VendorTransportSecurity::LocalInsecure,
            VendorTransportSecurity::IsolatedTest,
        ] {
            let provider = sample_provider(mode);
            assert!(build_http_client_for_env(&provider, Some("production")).is_err());
            assert!(build_http_client_for_env(&provider, Some("staging")).is_err());
            assert!(build_http_client_for_env(&provider, Some("test")).is_ok());
        }
        let verified = sample_provider(VendorTransportSecurity::Verified);
        assert!(build_http_client_for_env(&verified, Some("production")).is_ok());
    }
}
