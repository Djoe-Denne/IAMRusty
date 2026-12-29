//! Instance-local dependencies projected into IAM request extensions.

use std::sync::Arc;

use iam_application::usecase::{
    account_lifecycle::AccountLifecycleUseCase, login::LoginUseCase,
    profile_email_verification::ProfileEmailVerification,
};

use crate::{
    handlers::{session_checkpoint::SessionCheckpoint, session_fallback::SessionFallback},
    oauth_browser::OAuthRouteContext,
    platform_user::PlatformIssuer,
    rate_limit::AuthRateLimiter,
};

/// Exact TLS 1.3 peer DNS SAN allowlists for internal IAM S2S routes.
#[derive(Clone, Debug)]
pub struct InternalPeerSans {
    pub hive: Vec<String>,
    pub ext_authz: Vec<String>,
    pub telegraph: Vec<String>,
    /// Explicit non-gateway callers permitted on `/internal/{provider}/token` and `/revoke`.
    /// Empty by default (deny-all) until a dedicated workload caller is configured.
    pub provider_token: Vec<String>,
    /// Explicit internal callers permitted to invoke due account erasure sweeps.
    pub erasure: Vec<String>,
}

impl InternalPeerSans {
    fn from_config(config: &iam_configuration::AppConfig) -> Result<Option<Self>, &'static str> {
        let tls_mtls_ready =
            config.server.tls_enabled && !config.server.tls_client_ca_path.trim().is_empty();
        if !tls_mtls_ready {
            if config.security.mode == iam_configuration::security::SecurityMode::Verified {
                return Err(
                    "Verified security mode requires TLS client CA verification for internal IAM routes",
                );
            }
            return Ok(None);
        }
        let gateway = config.auth.mesh.trusted_gateway_san.trim();
        let mut hive = parse_peer_sans(
            std::env::var("IAM_INTERNAL_HIVE_SAN").ok().as_deref(),
            &["hive-service", "hive"],
            gateway,
        )?;
        if let Some(work_san) = config
            .work_administration_hive_san
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            validate_internal_san(work_san, gateway)?;
            if !hive.iter().any(|s| s.eq_ignore_ascii_case(work_san)) {
                hive.push(work_san.to_owned());
            }
        }
        let ext_authz = parse_peer_sans(
            std::env::var("IAM_INTERNAL_EXT_AUTHZ_SAN").ok().as_deref(),
            &["ext-authz", "browser-check"],
            gateway,
        )?;
        let telegraph = parse_peer_sans(
            std::env::var("IAM_INTERNAL_TELEGRAPH_SAN").ok().as_deref(),
            &["telegraph-service", "telegraph"],
            gateway,
        )?;
        let provider_token = parse_peer_sans(
            std::env::var("IAM_INTERNAL_PROVIDER_TOKEN_SAN")
                .ok()
                .as_deref(),
            &[],
            gateway,
        )?;
        let erasure = parse_peer_sans(
            std::env::var("IAM_INTERNAL_ERASURE_SAN")
                .ok()
                .as_deref()
                .or(config
                    .account_lifecycle
                    .internal_erasure_peer_san
                    .as_deref()),
            &[],
            gateway,
        )?;
        Ok(Some(Self {
            hive,
            ext_authz,
            telegraph,
            provider_token,
            erasure,
        }))
    }
}

fn validate_internal_san(name: &str, gateway_san: &str) -> Result<(), &'static str> {
    if !crate::directory_enrollment::valid_dns_name(name)
        || name.eq_ignore_ascii_case("envoy-mesh")
        || (!gateway_san.is_empty() && name.eq_ignore_ascii_case(gateway_san))
    {
        return Err("Internal IAM peer SAN must be a valid non-gateway DNS name");
    }
    Ok(())
}

fn parse_peer_sans(
    override_env: Option<&str>,
    defaults: &[&str],
    gateway_san: &str,
) -> Result<Vec<String>, &'static str> {
    let mut names: Vec<String> = defaults.iter().map(|s| (*s).to_owned()).collect();
    if let Some(raw) = override_env
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            validate_internal_san(part, gateway_san)?;
            if !names
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(part))
            {
                names.push(part.to_owned());
            }
        }
    }
    for name in &names {
        validate_internal_san(name, gateway_san)?;
    }
    Ok(names)
}

/// Validated dependencies shared by every router of one IAM application.
pub struct IamHttpSecurityContext {
    pub(crate) verified_address: Option<crate::verified_address::AddressCheck>,
    hive_peer: Option<Arc<crate::handlers::work_administration::HivePeer>>,
    internal_peer_sans: Option<InternalPeerSans>,
    pub(crate) directory_enrollment: Option<crate::directory_enrollment::DirectoryEnrollment>,
    platform_issuer: PlatformIssuer,
    rate_limiter: Arc<AuthRateLimiter>,
    oauth: Arc<OAuthRouteContext>,
    profile_email_verification: Arc<ProfileEmailVerification>,
    totp: Arc<dyn LoginUseCase>,
    session_checkpoint: Option<Arc<SessionCheckpoint>>,
    session_fallback: Option<Arc<SessionFallback>>,
    reset_delivery: Option<Arc<crate::handlers::reset_delivery::ResetDeliveryCapability>>,
    browser: Option<Arc<crate::browser_session::BrowserHttpContext>>,
    account_lifecycle: Option<Arc<AccountLifecycleUseCase>>,
}

impl IamHttpSecurityContext {
    #[must_use]
    pub fn new(
        platform_issuer: PlatformIssuer,
        rate_limiter: Arc<AuthRateLimiter>,
        oauth: Arc<OAuthRouteContext>,
        profile_email_verification: Arc<ProfileEmailVerification>,
        totp: Arc<dyn LoginUseCase>,
    ) -> Self {
        Self {
            verified_address: None,
            hive_peer: None,
            internal_peer_sans: None,
            directory_enrollment: None,
            platform_issuer,
            rate_limiter,
            oauth,
            profile_email_verification,
            totp,
            session_checkpoint: None,
            session_fallback: None,
            reset_delivery: None,
            browser: None,
            account_lifecycle: None,
        }
    }

    /// # Errors
    /// Refuses unverified or ambiguous workload authority at startup.
    pub fn with_work_administration(
        mut self,
        config: &iam_configuration::AppConfig,
    ) -> Result<Self, &'static str> {
        if let Some(name) = config.work_administration_hive_san.as_deref() {
            if !config.server.tls_enabled
                || config.server.tls_client_ca_path.trim().is_empty()
                || name.eq_ignore_ascii_case(&config.auth.mesh.trusted_gateway_san)
                || name.len() > 253
                || !name.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return Err(
                    "Work administration requires a dedicated Hive DNS SAN and verified client TLS",
                );
            }
            self.hive_peer = Some(Arc::new(crate::handlers::work_administration::HivePeer {
                san: name.to_owned(),
            }));
        }
        Ok(self)
    }

    pub(crate) fn hive_peer(&self) -> Option<Arc<crate::handlers::work_administration::HivePeer>> {
        self.hive_peer.clone()
    }

    /// Derive mTLS peer SAN guards for internal IAM S2S routes.
    ///
    /// # Errors
    /// Fails closed in verified security mode without TLS client CA auth or on invalid SANs.
    pub fn with_internal_peer_sans(
        mut self,
        config: &iam_configuration::AppConfig,
    ) -> Result<Self, &'static str> {
        self.internal_peer_sans = InternalPeerSans::from_config(config)?;
        Ok(self)
    }

    #[must_use]
    pub const fn internal_peer_sans(&self) -> Option<&InternalPeerSans> {
        self.internal_peer_sans.as_ref()
    }

    /// # Errors
    /// Refuses a standalone peer without a dedicated, authenticated client identity.
    pub fn with_verified_address(
        mut self,
        config: &iam_configuration::AppConfig,
        authority: Arc<dyn iam_domain::port::verified_address::VerifiedAddressAuthority>,
    ) -> Result<Self, &'static str> {
        self.verified_address = Some(crate::verified_address::AddressCheck::new(
            config, authority,
        )?);
        Ok(self)
    }

    #[must_use]
    pub fn verified_address(
        &self,
    ) -> Option<Arc<dyn iam_domain::port::verified_address::VerifiedAddressAuthority>> {
        self.verified_address
            .as_ref()
            .map(|check| check.authority.clone())
    }

    /// # Errors
    /// Rejects invalid private transport settings for an enabled capability.
    pub fn with_directory_enrollment(
        mut self,
        config: &iam_configuration::AppConfig,
        commands: Arc<rustycog::command::GenericCommandService>,
    ) -> Result<Self, &'static str> {
        if config.directory_enrollment.enabled {
            let fence =
                iam_application::command::directory_enrollment::DirectoryCommands::new(commands);
            self.directory_enrollment = Some(
                crate::directory_enrollment::DirectoryEnrollment::new(config, Arc::new(fence))?,
            );
        }
        Ok(self)
    }

    /// Trusted in-process capability, independent of HTTP credentials.
    #[must_use]
    pub fn directory_enrollment_fence(
        &self,
    ) -> Option<Arc<dyn iam_domain::port::directory_enrollment::DirectoryEnrollmentFence>> {
        self.directory_enrollment
            .as_ref()
            .map(|ctx| ctx.fence.clone())
    }

    #[must_use]
    pub fn with_session_checkpoint(mut self, checkpoint: SessionCheckpoint) -> Self {
        self.session_checkpoint = Some(Arc::new(checkpoint));
        self
    }

    pub(crate) fn session_checkpoint(&self) -> Option<Arc<SessionCheckpoint>> {
        self.session_checkpoint.clone()
    }

    /// Opt in with one reserved lane shared by all routers of this IAM application.
    #[must_use]
    pub fn with_session_fallback(mut self, fallback: SessionFallback) -> Self {
        self.session_fallback = Some(Arc::new(fallback));
        self
    }

    pub(crate) fn session_fallback(&self) -> Option<Arc<SessionFallback>> {
        self.session_fallback.clone()
    }

    #[must_use]
    pub fn with_reset_delivery(
        mut self,
        capability: crate::handlers::reset_delivery::ResetDeliveryCapability,
    ) -> Self {
        self.reset_delivery = Some(Arc::new(capability));
        self
    }

    pub(crate) fn reset_delivery(
        &self,
    ) -> Option<Arc<crate::handlers::reset_delivery::ResetDeliveryCapability>> {
        self.reset_delivery.clone()
    }

    pub(crate) fn platform_issuer(&self) -> PlatformIssuer {
        self.platform_issuer.clone()
    }

    #[must_use]
    pub fn with_browser_sessions(
        mut self,
        context: crate::browser_session::BrowserHttpContext,
    ) -> Self {
        self.browser = Some(Arc::new(context));
        self
    }

    pub(crate) fn browser(&self) -> Option<Arc<crate::browser_session::BrowserHttpContext>> {
        self.browser.clone()
    }

    pub(crate) fn rate_limiter(&self) -> Arc<AuthRateLimiter> {
        self.rate_limiter.clone()
    }

    pub(crate) fn oauth(&self) -> Arc<OAuthRouteContext> {
        self.oauth.clone()
    }

    pub(crate) fn profile_email_verification(&self) -> Arc<ProfileEmailVerification> {
        self.profile_email_verification.clone()
    }

    pub(crate) fn totp(&self) -> Arc<dyn LoginUseCase> {
        self.totp.clone()
    }

    #[must_use]
    pub fn with_account_lifecycle(mut self, lifecycle: Arc<AccountLifecycleUseCase>) -> Self {
        self.account_lifecycle = Some(lifecycle);
        self
    }

    pub(crate) fn account_lifecycle(&self) -> Option<Arc<AccountLifecycleUseCase>> {
        self.account_lifecycle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_peer_sans, validate_internal_san, InternalPeerSans};

    #[test]
    fn internal_peer_sans_fail_closed_in_verified_mode_and_accept_tls_mtls() {
        let mut cfg = iam_configuration::AppConfig::default();
        cfg.server.tls_enabled = false;
        cfg.server.tls_client_ca_path = String::new();
        cfg.security.mode = iam_configuration::security::SecurityMode::IsolatedTest;
        assert!(InternalPeerSans::from_config(&cfg)
            .expect("isolated ok")
            .is_none());

        cfg.security.mode = iam_configuration::security::SecurityMode::Verified;
        assert!(InternalPeerSans::from_config(&cfg).is_err());

        cfg.server.tls_enabled = true;
        cfg.server.tls_client_ca_path = "/app/certs/ca.crt".into();
        cfg.auth.mesh.trusted_gateway_san = "envoy-mesh".into();
        cfg.work_administration_hive_san = Some("hive-mesh.internal".into());
        let peers = InternalPeerSans::from_config(&cfg)
            .expect("mtls ok")
            .expect("some peers");
        assert!(peers.hive.iter().any(|s| s == "hive-mesh.internal"));
        assert!(peers.ext_authz.iter().any(|s| s == "ext-authz"));
        assert!(peers.telegraph.iter().any(|s| s == "telegraph"));

        cfg.work_administration_hive_san = Some("envoy-mesh".into());
        assert!(InternalPeerSans::from_config(&cfg).is_err());

        cfg.work_administration_hive_san = None;
        for colliding_gateway in ["hive", "ext-authz", "telegraph"] {
            cfg.auth.mesh.trusted_gateway_san = colliding_gateway.into();
            assert!(InternalPeerSans::from_config(&cfg).is_err());
        }
    }

    #[test]
    fn parse_peer_sans_validates_overrides_and_rejects_gateway_and_invalid_dns() {
        let parsed = parse_peer_sans(
            Some("peer-a.internal, PEER-A.internal, peer-b.internal"),
            &["default-peer"],
            "custom-gw",
        )
        .expect("valid overrides");
        assert_eq!(
            parsed,
            vec![
                "default-peer".to_owned(),
                "peer-a.internal".to_owned(),
                "peer-b.internal".to_owned()
            ]
        );
        assert!(validate_internal_san("envoy-mesh", "custom-gw").is_err());
        assert!(validate_internal_san("custom-gw", "custom-gw").is_err());
        assert!(validate_internal_san("-bad..label", "custom-gw").is_err());
        assert!(parse_peer_sans(Some("envoy-mesh"), &["default-peer"], "gw").is_err());
    }
}
