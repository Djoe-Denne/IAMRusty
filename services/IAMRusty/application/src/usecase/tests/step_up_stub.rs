use super::BrowserSessionUseCase;
use crate::usecase::login::{LoginError, LoginUseCase};
use iam_domain::entity::oauth_transaction::ConsumedOAuthTransaction;
use iam_domain::entity::provider::Provider;
use iam_domain::port::browser_session::{
    AuthenticatorAction, AuthenticatorResult, BrowserChallenge, BrowserFactorAttempt, BrowserGrant,
    BrowserLoginBootstrap, BrowserOperation, BrowserPasswordOutcome, BrowserProviderResult,
    BrowserSessionError, BrowserSessionStore, BrowserSignupMetadata, EnterpriseSelection,
    EnterpriseSignupResult, EnterpriseStart,
};
use iam_domain::port::totp::{TotpEnrollment, TotpError, TotpStatus, VerifiedTotpStep};
use iam_domain::service::auth_service::{
    ResendVerificationEmailRequest, ResendVerificationEmailResponse, SignupRequest,
    VerifyEmailRequest, VerifyEmailResponse,
};
use iam_domain::service::password_authentication::PreparedPasswordAuthentication;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

type StepUpAuthorizeResult =
    Result<(Uuid, Option<chrono::DateTime<chrono::Utc>>), BrowserSessionError>;

struct StepUpStoreStub {
    totp: Mutex<Option<Result<chrono::DateTime<chrono::Utc>, BrowserSessionError>>>,
    authorize: Mutex<Option<StepUpAuthorizeResult>>,
    commit: Mutex<Option<Result<chrono::DateTime<chrono::Utc>, BrowserSessionError>>>,
}

#[async_trait::async_trait]
impl BrowserSessionStore for StepUpStoreStub {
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
        self.totp.lock().expect("lock").take().expect("totp result")
    }
    async fn authorize_step_up(
        &self,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<(BrowserGrant, Option<chrono::DateTime<chrono::Utc>>), BrowserSessionError> {
        let (uid, deadline) = self
            .authorize
            .lock()
            .expect("lock")
            .take()
            .expect("authorize result")?;
        Ok((
            BrowserGrant {
                reference_hash: "ref-hash".into(),
                operation: BrowserOperation::StepUp,
                user_id: Some(uid),
            },
            deadline,
        ))
    }
    async fn commit_step_up_password(
        &self,
        _: &BrowserGrant,
        _: &PreparedPasswordAuthentication,
        _: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<chrono::DateTime<chrono::Utc>, BrowserSessionError> {
        self.commit
            .lock()
            .expect("lock")
            .take()
            .expect("commit result")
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

enum LoginOutcome {
    Ok(Uuid),
    InvalidCredentials,
    UserNotFound,
    BackendError,
}

struct StepUpLoginStub(LoginOutcome);

#[async_trait::async_trait]
impl LoginUseCase for StepUpLoginStub {
    async fn signup(&self, _: SignupRequest) -> Result<String, LoginError> {
        Err(LoginError::AuthServiceError("unused".into()))
    }
    async fn prepare_browser_password(
        &self,
        _: &str,
        _: &str,
    ) -> Result<PreparedPasswordAuthentication, LoginError> {
        match self.0 {
            LoginOutcome::Ok(user_id) => Ok(PreparedPasswordAuthentication {
                user_id,
                auth_epoch: 1,
                verified_email_id: Uuid::new_v4(),
                password_hash: "hash".into(),
            }),
            LoginOutcome::InvalidCredentials => Err(LoginError::InvalidCredentials),
            LoginOutcome::UserNotFound => Err(LoginError::UserNotFound),
            LoginOutcome::BackendError => Err(LoginError::AuthServiceError("down".into())),
        }
    }
    async fn prepare_browser_password_for_user(
        &self,
        expected_user_id: Uuid,
        email: &str,
        password: &str,
    ) -> Result<PreparedPasswordAuthentication, LoginError> {
        let prepared = self.prepare_browser_password(email, password).await?;
        if prepared.user_id != expected_user_id {
            return Err(LoginError::InvalidCredentials);
        }
        Ok(prepared)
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
async fn step_up_totp_and_password_delegate_and_map_login_errors() {
    let now = chrono::Utc::now();
    let uid = Uuid::new_v4();
    let mk = |totp, authorize, login| {
        BrowserSessionUseCase::new(
            Arc::new(StepUpStoreStub {
                totp: Mutex::new(Some(totp)),
                authorize: Mutex::new(Some(authorize)),
                commit: Mutex::new(Some(Ok(now))),
            }),
            Arc::new(StepUpLoginStub(login)),
        )
    };

    let ok_uc = mk(Ok(now), Ok((uid, Some(now))), LoginOutcome::Ok(uid));
    assert_eq!(
        ok_uc
            .step_up_totp("ref", "proof", "123456", false)
            .await
            .expect("totp ok"),
        now
    );
    assert_eq!(
        ok_uc
            .step_up_password(
                "ref",
                "proof",
                "u@example.invalid",
                "secret",
                true,
                || async { Ok(()) }
            )
            .await
            .expect("password ok"),
        now
    );

    let err_totp = mk(
        Err(BrowserSessionError::InvalidCode),
        Ok((uid, None)),
        LoginOutcome::Ok(uid),
    );
    assert!(matches!(
        err_totp.step_up_totp("ref", "proof", "000000", false).await,
        Err(BrowserSessionError::InvalidCode)
    ));

    let err_auth = mk(
        Ok(now),
        Err(BrowserSessionError::SessionUnavailable),
        LoginOutcome::Ok(uid),
    );
    assert!(matches!(
        err_auth
            .step_up_password("ref", "proof", "u@example.invalid", "pw", false, || async {
                Ok(())
            })
            .await,
        Err(BrowserSessionError::SessionUnavailable)
    ));

    let err_throttled = mk(Ok(now), Ok((uid, None)), LoginOutcome::Ok(uid));
    assert!(matches!(
        err_throttled
            .step_up_password("ref", "proof", "u@example.invalid", "pw", false, || async {
                Err::<(), _>(BrowserSessionError::Throttled)
            })
            .await,
        Err(BrowserSessionError::Throttled)
    ));

    for (outcome, expect_invalid) in [
        (LoginOutcome::InvalidCredentials, true),
        (LoginOutcome::UserNotFound, true),
        (LoginOutcome::BackendError, false),
    ] {
        let uc = mk(Ok(now), Ok((uid, None)), outcome);
        let res = uc
            .step_up_password("ref", "proof", "u@example.invalid", "pw", false, || async {
                Ok(())
            })
            .await;
        if expect_invalid {
            assert!(matches!(res, Err(BrowserSessionError::InvalidCredentials)));
        } else {
            assert!(matches!(res, Err(BrowserSessionError::Unavailable)));
        }
    }
}

struct MinimalLoginUseCase;

#[async_trait::async_trait]
impl LoginUseCase for MinimalLoginUseCase {
    async fn signup(&self, _: SignupRequest) -> Result<String, LoginError> {
        Err(LoginError::AuthServiceError("unused".into()))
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
async fn default_prepare_browser_password_for_user_fails_closed() {
    let uc = MinimalLoginUseCase;
    assert!(matches!(
        uc.prepare_browser_password_for_user(Uuid::new_v4(), "a@b.c", "pw")
            .await,
        Err(LoginError::AuthServiceError(_))
    ));
}
