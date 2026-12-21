//! Instance-local dependencies projected into IAM request extensions.

use std::sync::Arc;

use iam_application::usecase::{
    login::LoginUseCase, profile_email_verification::ProfileEmailVerification,
};

use crate::{
    handlers::{session_checkpoint::SessionCheckpoint, session_fallback::SessionFallback},
    oauth_browser::OAuthRouteContext,
    platform_user::PlatformIssuer,
    rate_limit::AuthRateLimiter,
};

/// Validated dependencies shared by every router of one IAM application.
pub struct IamHttpSecurityContext {
    pub(crate) verified_address: Option<crate::verified_address::AddressCheck>,
    hive_peer: Option<Arc<crate::handlers::work_administration::HivePeer>>,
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
                || config.internal_service_token.trim().is_empty()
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
                return Err("Work administration requires a dedicated Hive DNS SAN, verified client TLS and an internal credential");
            }
            self.hive_peer = Some(Arc::new(crate::handlers::work_administration::HivePeer {
                san: name.to_owned(),
                token: config.internal_service_token.clone(),
            }));
        }
        Ok(self)
    }

    pub(crate) fn hive_peer(&self) -> Option<Arc<crate::handlers::work_administration::HivePeer>> {
        self.hive_peer.clone()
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
}
