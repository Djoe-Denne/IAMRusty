use super::{
    AuthenticatorAction, AuthenticatorResult, BrowserChallenge, BrowserFactorAttempt, BrowserGrant,
    BrowserLoginBootstrap, BrowserOperation, BrowserPasswordOutcome, BrowserProviderResult,
    BrowserSessionError, BrowserSessionStore, BrowserSignupMetadata, EnterpriseSelection,
    EnterpriseSignupResult, EnterpriseStart,
};
use crate::entity::oauth_transaction::ConsumedOAuthTransaction;
use crate::entity::provider::Provider;
use crate::port::totp::VerifiedTotpStep;
use crate::service::password_authentication::PreparedPasswordAuthentication;
use async_trait::async_trait;
use uuid::Uuid;

struct DefaultStepUpStub;

#[async_trait]
impl BrowserSessionStore for DefaultStepUpStub {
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

#[tokio::test]
async fn default_step_up_store_methods_fail_closed() {
    let stub = DefaultStepUpStub;
    let grant = BrowserGrant {
        reference_hash: "ref-hash".into(),
        operation: BrowserOperation::StepUp,
        user_id: Some(Uuid::new_v4()),
    };
    let snapshot = PreparedPasswordAuthentication {
        user_id: Uuid::new_v4(),
        auth_epoch: 1,
        verified_email_id: Uuid::new_v4(),
        password_hash: "hash".into(),
    };
    assert_eq!(BrowserOperation::StepUp.name(), "step_up");
    assert_eq!(BrowserOperation::StepUp.route(), "step-up");
    assert!(!BrowserOperation::StepUp.uses_pending_reference());
    assert!(matches!(
        stub.complete_step_up_totp("ref", "proof", "123456", false)
            .await,
        Err(BrowserSessionError::Unavailable)
    ));
    assert!(matches!(
        stub.authorize_step_up("ref", "proof", true).await,
        Err(BrowserSessionError::Unavailable)
    ));
    assert!(matches!(
        stub.commit_step_up_password(&grant, &snapshot, None).await,
        Err(BrowserSessionError::Unavailable)
    ));
}
