use super::{
    BrowserChallenge, BrowserHttpContext, BrowserLoginBootstrap, BrowserOperation,
    BrowserRejection, BrowserSessionUseCase,
};
use axum::{
    body::{to_bytes, Bytes},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iam_application::usecase::login::{LoginError, LoginUseCase};
use iam_domain::entity::oauth_transaction::ConsumedOAuthTransaction;
use iam_domain::entity::provider::Provider;
use iam_domain::port::browser_session::{
    AuthenticatorAction, AuthenticatorResult, BrowserFactorAttempt, BrowserGrant,
    BrowserPasswordOutcome, BrowserProviderResult, BrowserSessionError, BrowserSessionStore,
    BrowserSignupMetadata, EnterpriseSelection, EnterpriseSignupResult, EnterpriseStart,
};
use iam_domain::port::totp::{TotpEnrollment, TotpError, TotpStatus, VerifiedTotpStep};
use iam_domain::service::auth_service::{
    ResendVerificationEmailRequest, ResendVerificationEmailResponse, SignupRequest,
    VerifyEmailRequest, VerifyEmailResponse,
};
use iam_domain::service::password_authentication::PreparedPasswordAuthentication;
use std::sync::Arc;
use uuid::Uuid;

struct HttpStepUpStoreStub(chrono::DateTime<chrono::Utc>);

#[async_trait::async_trait]
impl BrowserSessionStore for HttpStepUpStoreStub {
    async fn require_inactive_signup_session(&self, _: &str) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn start_enterprise_signup(
        &self,
        _: &BrowserGrant,
        _: EnterpriseSelection,
        _: &str,
    ) -> Result<EnterpriseStart, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn check_enterprise_signup(
        &self,
        _: &str,
        _: [u8; 32],
        _: &Provider,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn record_enterprise_signup(
        &self,
        _: &str,
        _: &ConsumedOAuthTransaction,
        _: [u8; 32],
        _: EnterpriseSignupResult,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn enterprise_signup_metadata(
        &self,
        _: &BrowserGrant,
        _: &str,
        _: [u8; 32],
    ) -> Result<BrowserSignupMetadata, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn confirm_enterprise_signup(
        &self,
        _: &BrowserGrant,
        _: &str,
        _: [u8; 32],
        _: String,
        _: Option<String>,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn cancel_enterprise_signup(&self, _: &BrowserGrant) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn challenge(
        &self,
        _: BrowserOperation,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn challenge_login(
        &self,
        _: BrowserLoginBootstrap<'_>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn consume(
        &self,
        _: BrowserOperation,
        _: &str,
        _: &str,
    ) -> Result<BrowserGrant, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn finish_password(
        &self,
        _: &BrowserGrant,
        _: &PreparedPasswordAuthentication,
        _: &str,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn admit_account(&self, _: &BrowserGrant) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn finish_sign_in(&self, _: &BrowserGrant) -> Result<bool, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn change_authenticator(
        &self,
        _: BrowserOperation,
        _: &str,
        _: &str,
        _: AuthenticatorAction,
    ) -> Result<AuthenticatorResult, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn pending_factor(
        &self,
        _: &BrowserGrant,
    ) -> Result<BrowserFactorAttempt, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn finish_mfa(
        &self,
        _: &BrowserGrant,
        _: &PreparedPasswordAuthentication,
        _: VerifiedTotpStep,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn renew(&self, _: &BrowserGrant) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn logout(&self, _: &BrowserGrant) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn complete_step_up_totp(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<chrono::DateTime<chrono::Utc>, BrowserSessionError> {
        Ok(self.0)
    }
    async fn authorize_step_up(
        &self,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<(BrowserGrant, Option<chrono::DateTime<chrono::Utc>>), BrowserSessionError> {
        Ok((
            BrowserGrant {
                reference_hash: "ref-hash".into(),
                operation: BrowserOperation::StepUp,
                user_id: Some(Uuid::new_v4()),
            },
            None,
        ))
    }
    async fn commit_step_up_password(
        &self,
        _: &BrowserGrant,
        _: &PreparedPasswordAuthentication,
        _: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<chrono::DateTime<chrono::Utc>, BrowserSessionError> {
        Ok(self.0)
    }
    async fn start_github(
        &self,
        _: &BrowserGrant,
        _: &str,
    ) -> Result<[u8; 32], BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn check_github_callback(&self, _: &str, _: [u8; 32]) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn record_github_callback(
        &self,
        _: [u8; 32],
        _: BrowserProviderResult,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn finish_github(
        &self,
        _: &BrowserGrant,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
    async fn finish_github_factor(
        &self,
        _: &BrowserGrant,
        _: &str,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }
}

struct HttpStepUpLoginStub;

#[async_trait::async_trait]
impl LoginUseCase for HttpStepUpLoginStub {
    async fn signup(&self, _: SignupRequest) -> Result<String, LoginError> {
        Err(LoginError::AuthServiceError("unused".into()))
    }
    async fn prepare_browser_password(
        &self,
        _: &str,
        _: &str,
    ) -> Result<PreparedPasswordAuthentication, LoginError> {
        Ok(PreparedPasswordAuthentication {
            user_id: Uuid::new_v4(),
            auth_epoch: 1,
            verified_email_id: Uuid::new_v4(),
            password_hash: "hash".into(),
        })
    }
    async fn prepare_browser_password_for_user(
        &self,
        expected_user_id: Uuid,
        _: &str,
        _: &str,
    ) -> Result<PreparedPasswordAuthentication, LoginError> {
        Ok(PreparedPasswordAuthentication {
            user_id: expected_user_id,
            auth_epoch: 1,
            verified_email_id: Uuid::new_v4(),
            password_hash: "hash".into(),
        })
    }
    async fn totp_status(&self, _: Uuid) -> Result<TotpStatus, TotpError> {
        Err(TotpError::Unavailable)
    }
    async fn begin_totp(&self, _: Uuid) -> Result<TotpEnrollment, TotpError> {
        Err(TotpError::Unavailable)
    }
    async fn confirm_totp(&self, _: Uuid, _: Uuid, _: &str, _: &str) -> Result<String, TotpError> {
        Err(TotpError::Unavailable)
    }
    async fn cancel_totp(&self, _: Uuid, _: Uuid) -> Result<(), TotpError> {
        Err(TotpError::Unavailable)
    }
    async fn verify_email(&self, _: VerifyEmailRequest) -> Result<VerifyEmailResponse, LoginError> {
        Err(LoginError::AuthServiceError("unused".into()))
    }
    async fn resend_verification_email(
        &self,
        _: ResendVerificationEmailRequest,
    ) -> Result<ResendVerificationEmailResponse, LoginError> {
        Err(LoginError::AuthServiceError("unused".into()))
    }
}

#[tokio::test]
async fn step_up_handler_and_rejection_enforce_contract() {
    let now = chrono::Utc::now();
    let service = Arc::new(BrowserSessionUseCase::new(
        Arc::new(HttpStepUpStoreStub(now)),
        Arc::new(HttpStepUpLoginStub),
    ));
    let limiter = Arc::new(
        crate::rate_limit::AuthRateLimiter::new(
            iam_configuration::security::AuthRateLimitConfig::default(),
            iam_configuration::security::SecurityMode::IsolatedTest,
        )
        .expect("limiter"),
    );
    let ctx = BrowserHttpContext::new(service, "https://iam.example.invalid", limiter)
        .expect("ctx")
        .with_replicated_account();
    let reference = URL_SAFE_NO_PAD.encode([7_u8; 32]);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::COOKIE,
        format!("__Host-oodhive_session={reference}")
            .parse()
            .expect("cookie"),
    );
    headers.insert("dpop", "proof-jwt".parse().expect("dpop"));

    let peer = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    let mut with_auth = headers.clone();
    with_auth.insert(header::AUTHORIZATION, "Bearer x".parse().expect("auth"));
    assert_eq!(
        super::step_up(
            &ctx,
            Ok(peer),
            &with_auth,
            &Bytes::from_static(br#"{"code":"123456"}"#)
        )
        .await
        .unwrap_err()
        .0,
        StatusCode::BAD_REQUEST
    );
    for bad in [
        br#"{"code":"12345"}"#.as_slice(),
        br#"{"code":"123456","email":"a@b.invalid"}"#.as_slice(),
        br#"{"email":" ","password":"secret"}"#.as_slice(),
        br#"{"unknown":true}"#.as_slice(),
    ] {
        assert_eq!(
            super::step_up(&ctx, Ok(peer), &headers, &Bytes::from_static(bad))
                .await
                .unwrap_err()
                .0,
            StatusCode::BAD_REQUEST
        );
    }

    for ok_body in [
        br#"{"code":"123456"}"#.as_slice(),
        br#"{"email":"a@example.invalid","password":"secret"}"#.as_slice(),
    ] {
        let resp = super::step_up(&ctx, Ok(peer), &headers, &Bytes::from_static(ok_body))
            .await
            .expect("step-up ok");
        assert_eq!(resp.status(), StatusCode::OK);
        let parsed: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024).await.expect("body"))
                .expect("json");
        assert_eq!(parsed["step_up_verified_at"], now.to_rfc3339());
        assert_eq!(parsed["max_age_secs"], 300);
    }

    let denied = BrowserRejection::from(BrowserSessionError::StepUpRequired(
        "change_mfa_or_recovery_factors",
    ))
    .into_response();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(denied.headers()[header::CACHE_CONTROL], "no-store");
    let parsed: serde_json::Value = serde_json::from_slice(
        &to_bytes(denied.into_body(), 1024)
            .await
            .expect("denied body"),
    )
    .expect("denied json");
    assert_eq!(parsed["error_code"], "step_up_required");
    assert_eq!(parsed["action"], "change_mfa_or_recovery_factors");
}
