//! Narrow browser transport authority. None of these internal inputs come from
//! a client principal or constitute a platform Bearer credential.

use super::super::entity::provider::Provider;
use super::super::service::password_authentication::PreparedPasswordAuthentication;
use async_trait::async_trait;
pub use idp_connect_contract::ProviderAuthentication;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BrowserOperation {
    Password,
    Account,
    Mfa,
    Authenticator,
    Renew,
    Logout,
    StepUp,
    GithubStart,
    EnterpriseStart,
    Complete,
    Signup,
    SignupComplete,
    GithubSignupStart,
    GithubSignupComplete,
    GithubSignupConfirm,
    EnterpriseSignupStart,
    EnterpriseSignupComplete,
    EnterpriseSignupConfirm,
    EnterpriseSignupCancel,
    GithubLinkStart,
    GithubLinkComplete,
    GithubLinkConfirm,
    EnterpriseLinkStart,
    EnterpriseLinkComplete,
    EnterpriseLinkConfirm,
    EnterpriseLinkCancel,
    EnterpriseTestStart,
}

impl BrowserOperation {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Account => "account",
            Self::Mfa => "mfa",
            Self::Authenticator => "authenticator",
            Self::Renew => "renew",
            Self::Logout => "logout",
            Self::StepUp => "step_up",
            Self::GithubStart => "github_start",
            Self::EnterpriseStart => "enterprise_start",
            Self::Complete => "complete",
            Self::Signup => "signup",
            Self::SignupComplete => "signup_complete",
            Self::GithubSignupStart => "github_signup_start",
            Self::GithubSignupComplete => "github_signup_complete",
            Self::GithubSignupConfirm => "github_signup_confirm",
            Self::EnterpriseSignupStart => "enterprise_signup_start",
            Self::EnterpriseSignupComplete => "enterprise_signup_complete",
            Self::EnterpriseSignupConfirm => "enterprise_signup_confirm",
            Self::EnterpriseSignupCancel => "enterprise_signup_cancel",
            Self::GithubLinkStart => "github_link_start",
            Self::GithubLinkComplete => "github_link_complete",
            Self::GithubLinkConfirm => "github_link_confirm",
            Self::EnterpriseLinkStart => "enterprise_link_start",
            Self::EnterpriseLinkComplete => "enterprise_link_complete",
            Self::EnterpriseLinkConfirm => "enterprise_link_confirm",
            Self::EnterpriseLinkCancel => "enterprise_link_cancel",
            Self::EnterpriseTestStart => "enterprise_test_start",
        }
    }

    #[must_use]
    pub const fn method(self) -> &'static str {
        match self {
            Self::Account => "GET",
            _ => "POST",
        }
    }

    #[must_use]
    pub const fn route(self) -> &'static str {
        match self {
            Self::GithubStart => "github/start",
            Self::EnterpriseStart => "enterprise/start",
            Self::SignupComplete => "signup/complete",
            Self::GithubSignupStart => "github/signup/start",
            Self::GithubSignupComplete => "github/signup/complete",
            Self::GithubSignupConfirm => "github/signup/confirm",
            Self::EnterpriseSignupStart => "enterprise/signup/start",
            Self::EnterpriseSignupComplete => "enterprise/signup/complete",
            Self::EnterpriseSignupConfirm => "enterprise/signup/confirm",
            Self::EnterpriseSignupCancel => "enterprise/signup/cancel",
            Self::GithubLinkStart => "github/link/start",
            Self::GithubLinkComplete => "github/link/complete",
            Self::GithubLinkConfirm => "github/link/confirm",
            Self::EnterpriseLinkStart => "enterprise/link/start",
            Self::EnterpriseLinkComplete => "enterprise/link/complete",
            Self::EnterpriseLinkConfirm => "enterprise/link/confirm",
            Self::EnterpriseLinkCancel => "enterprise/link/cancel",
            Self::EnterpriseTestStart => "enterprise/test/start",
            Self::StepUp => "step-up",
            _ => self.name(),
        }
    }

    #[must_use]
    pub const fn uses_pending_reference(self) -> bool {
        !matches!(
            self,
            Self::Account
                | Self::Authenticator
                | Self::Renew
                | Self::Logout
                | Self::StepUp
                | Self::GithubLinkStart
                | Self::GithubLinkComplete
                | Self::GithubLinkConfirm
                | Self::EnterpriseLinkStart
                | Self::EnterpriseLinkComplete
                | Self::EnterpriseLinkConfirm
                | Self::EnterpriseLinkCancel
                | Self::EnterpriseTestStart
        )
    }
}

#[derive(Debug, Error)]
pub enum BrowserSessionError {
    #[error("Invalid browser request")]
    InvalidRequest,
    #[error("Browser session unavailable")]
    SessionUnavailable,
    #[error("Browser flow unavailable")]
    FlowUnavailable,
    #[error("Invalid credentials")]
    InvalidCredentials,
    #[error("Registration incomplete")]
    RegistrationIncomplete,
    #[error("Username already taken")]
    UsernameTaken,
    #[error("Email not verified")]
    EmailNotVerified,
    #[error("Existing account")]
    ExistingAccount,
    #[error("Provider sign-in required")]
    ProviderSignInRequired,
    #[error("Invalid authenticator code")]
    InvalidCode,
    #[error("Provider sign-in cancelled")]
    ProviderCancelled,
    #[error("Provider sign-in did not complete")]
    ProviderAuthenticationFailed,
    #[error("Too many browser attempts")]
    Throttled,
    #[error("Browser authentication unavailable")]
    Unavailable,
    #[error("Fresh step-up verification required")]
    StepUpRequired(&'static str),
}

/// Private transport secrets deliberately have no Debug/Serialize implementation.
pub struct BrowserChallenge {
    pub nonce: String,
    pub key_id: String,
    pub server_time: i64,
    pub flow_reference: Option<String>,
    /// Only returned when a new Login generation was created, never on a retry.
    pub new_generation: Option<String>,
}

/// Cookie hints are not authority. The writer creates and closes Login generations.
pub struct BrowserLoginBootstrap<'a> {
    pub operation: BrowserOperation,
    pub public_jwk: &'a str,
    pub generation: Option<&'a str>,
    pub pending: Option<&'a str>,
    pub session: Option<&'a str>,
    pub guided_existing: bool,
}

/// A consumed proof, still requiring a final writer fence.
pub struct BrowserGrant {
    pub reference_hash: String,
    pub operation: BrowserOperation,
    pub user_id: Option<Uuid>,
}

#[derive(Clone, Copy)]
pub struct EnterpriseSelection {
    pub connection_id: Uuid,
    pub entry_digest: [u8; 32],
}

pub struct EnterpriseStart {
    pub provider: Provider,
    pub flow_hash: [u8; 32],
}

/// Exclusive private completion capability. Never serialize or log its token.
pub struct BrowserSignupClaim {
    pub claim_id: Uuid,
    pub registration_token: String,
    pub public_jwk: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub enum BrowserPasswordOutcome {
    PendingFactor,
    Authenticated {
        reference: String,
        user_id: Uuid,
        return_to: String,
        admission: BrowserGrant,
        expires_at: chrono::DateTime<chrono::Utc>,
        password_login_email: Option<String>,
    },
}

/// Provider completion against an already consumed OAuth transaction.
pub enum BrowserProviderResult {
    Linked {
        user_id: Uuid,
        auth_epoch: u64,
        subject: String,
    },
    Cancelled,
    Rejected,
    Unavailable,
}

pub struct BrowserSignupMetadata {
    pub username_suggestion: String,
    pub email: Option<String>,
}

pub enum BrowserSignupProviderResult {
    Authenticated(ProviderAuthentication),
    Cancelled,
    Rejected,
    Unavailable,
}

/// Only identity evidence crosses the enterprise preparation boundary.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct EnterpriseSignupProfile {
    pub subject: String,
    pub username: String,
    pub email: Option<String>,
    pub email_verified: bool,
}

pub enum EnterpriseSignupResult {
    Authenticated(EnterpriseSignupProfile),
    Cancelled,
    Rejected,
    Unavailable,
}

pub enum BrowserFactorAttempt {
    Password(PreparedPasswordAuthentication),
    Github,
}

/// No credential, setup material or recovery code is printable.
pub enum AuthenticatorAction {
    Request,
    Begin { request_id: Uuid },
    Recover { recovery_code: String },
    Confirm { enrollment_id: Uuid, code: String },
    Cancel { enrollment_id: Uuid },
}

pub enum AuthenticatorResult {
    Requested(Uuid),
    Prepared(super::totp::TotpEnrollment),
    Confirmed(String),
    Cancelled,
}

#[async_trait]
pub trait BrowserSessionStore: Send + Sync {
    /// A retained cookie is safe for Signup only after the writer confirms
    /// that it refers to a terminated or expired session of this issuer.
    async fn require_inactive_signup_session(
        &self,
        reference: &str,
    ) -> Result<(), BrowserSessionError>;

    async fn start_enterprise_signup(
        &self,
        grant: &BrowserGrant,
        selection: EnterpriseSelection,
        return_to: &str,
    ) -> Result<EnterpriseStart, BrowserSessionError>;

    async fn check_enterprise_signup(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
        provider: &Provider,
    ) -> Result<(), BrowserSessionError>;

    async fn record_enterprise_signup(
        &self,
        reference: &str,
        consumed: &crate::entity::oauth_transaction::ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        result: EnterpriseSignupResult,
    ) -> Result<(), BrowserSessionError>;

    async fn enterprise_signup_metadata(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
    ) -> Result<BrowserSignupMetadata, BrowserSessionError>;

    async fn confirm_enterprise_signup(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
        username: String,
        email: Option<String>,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError>;

    async fn cancel_enterprise_signup(
        &self,
        grant: &BrowserGrant,
    ) -> Result<(), BrowserSessionError>;

    async fn start_github_signup(
        &self,
        _grant: &BrowserGrant,
        _return_to: &str,
    ) -> Result<[u8; 32], BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn check_github_signup_callback(
        &self,
        _reference: &str,
        _flow_hash: [u8; 32],
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn record_github_signup(
        &self,
        _reference: &str,
        _consumed: &crate::entity::oauth_transaction::ConsumedOAuthTransaction,
        _browser_hash: [u8; 32],
        _result: BrowserSignupProviderResult,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn github_signup_metadata(
        &self,
        _grant: &BrowserGrant,
        _reference: &str,
        _browser_hash: [u8; 32],
    ) -> Result<BrowserSignupMetadata, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn confirm_github_signup(
        &self,
        _grant: &BrowserGrant,
        _reference: &str,
        _browser_hash: [u8; 32],
        _username: String,
        _email: Option<String>,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    /// Exclusively reserve a pending flow before registration work begins.
    async fn begin_signup(&self, _grant: &BrowserGrant) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    /// Keep only a purpose-limited completion token, never the submitted password.
    async fn save_signup(
        &self,
        _grant: &BrowserGrant,
        _registration_token: &str,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    /// Reserve completion exclusively; uncertainty must leave the claim blocked.
    async fn claim_signup(
        &self,
        _grant: &BrowserGrant,
    ) -> Result<BrowserSignupClaim, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    /// Release only this claim after a definite, mutation-free username collision.
    async fn release_signup_username(
        &self,
        _grant: &BrowserGrant,
        _claim: &BrowserSignupClaim,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    /// Burn the continuation after confirmed registration completion.
    async fn finish_signup(
        &self,
        _grant: &BrowserGrant,
        _claim: &BrowserSignupClaim,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn challenge(
        &self,
        operation: BrowserOperation,
        reference: Option<&str>,
        public_jwk: Option<&str>,
    ) -> Result<BrowserChallenge, BrowserSessionError>;

    /// Bootstrap an existing-account attempt with a restriction, never a principal.
    /// Implementations unable to preserve either supplied reference fail closed.
    async fn challenge_for_auth(
        &self,
        operation: BrowserOperation,
        reference: Option<&str>,
        public_jwk: Option<&str>,
        guided_existing: bool,
        session_reference: Option<&str>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        if guided_existing || session_reference.is_some() {
            return Err(BrowserSessionError::Unavailable);
        }
        self.challenge(operation, reference, public_jwk).await
    }

    /// Fence competing password, GitHub and enterprise attempts in one browser.
    async fn challenge_login(
        &self,
        bootstrap: BrowserLoginBootstrap<'_>,
    ) -> Result<BrowserChallenge, BrowserSessionError>;

    async fn consume(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
    ) -> Result<BrowserGrant, BrowserSessionError>;

    async fn finish_password(
        &self,
        grant: &BrowserGrant,
        snapshot: &PreparedPasswordAuthentication,
        return_to: &str,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError>;

    /// Final ordered fence after the real account command, before returning data.
    async fn admit_account(&self, grant: &BrowserGrant) -> Result<(), BrowserSessionError>;

    /// Only successful sign-in finalization may consume a pending account notice.
    async fn finish_sign_in(&self, grant: &BrowserGrant) -> Result<bool, BrowserSessionError>;

    async fn change_authenticator(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
        action: AuthenticatorAction,
    ) -> Result<AuthenticatorResult, BrowserSessionError>;

    async fn pending_factor(
        &self,
        grant: &BrowserGrant,
    ) -> Result<BrowserFactorAttempt, BrowserSessionError>;

    async fn finish_mfa(
        &self,
        grant: &BrowserGrant,
        snapshot: &PreparedPasswordAuthentication,
        proof: crate::port::totp::VerifiedTotpStep,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError>;

    async fn renew(&self, grant: &BrowserGrant) -> Result<(), BrowserSessionError>;
    async fn logout(&self, grant: &BrowserGrant) -> Result<(), BrowserSessionError>;

    /// Run an authoritative lifecycle operation with a shared-ledger challenge.
    async fn established_lifecycle(
        &self,
        _operation: BrowserOperation,
        _reference: &str,
        _proof: &str,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    /// Re-verify an interactive TOTP factor on an active session and refresh `step_up_verified_at`.
    async fn complete_step_up_totp(
        &self,
        _reference: &str,
        _proof: &str,
        _code: &str,
        _replicated: bool,
    ) -> Result<chrono::DateTime<chrono::Utc>, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    /// Authorize a `DPoP` proof for `BrowserOperation::StepUp` before verifying a password fallback.
    async fn authorize_step_up(
        &self,
        _reference: &str,
        _proof: &str,
        _replicated: bool,
    ) -> Result<(BrowserGrant, Option<chrono::DateTime<chrono::Utc>>), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    /// Refresh `step_up_verified_at` after verifying current password on an account without TOTP.
    async fn commit_step_up_password(
        &self,
        _grant: &BrowserGrant,
        _snapshot: &PreparedPasswordAuthentication,
        _deadline: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<chrono::DateTime<chrono::Utc>, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn start_github(
        &self,
        grant: &BrowserGrant,
        return_to: &str,
    ) -> Result<[u8; 32], BrowserSessionError>;

    async fn start_enterprise(
        &self,
        _grant: &BrowserGrant,
        _selection: EnterpriseSelection,
        _return_to: &str,
    ) -> Result<EnterpriseStart, BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn check_enterprise_callback(
        &self,
        _reference: &str,
        _flow_hash: [u8; 32],
        _provider: &Provider,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn record_enterprise_callback(
        &self,
        _flow_hash: [u8; 32],
        _provider: &Provider,
        _result: BrowserProviderResult,
    ) -> Result<(), BrowserSessionError> {
        Err(BrowserSessionError::Unavailable)
    }

    async fn check_github_callback(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
    ) -> Result<(), BrowserSessionError>;

    async fn record_github_callback(
        &self,
        flow_hash: [u8; 32],
        result: BrowserProviderResult,
    ) -> Result<(), BrowserSessionError>;

    async fn finish_github(
        &self,
        grant: &BrowserGrant,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError>;

    async fn finish_github_factor(
        &self,
        grant: &BrowserGrant,
        code: &str,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError>;
}

#[cfg(test)]
#[path = "tests/step_up_stub.rs"]
mod step_up_default_tests;
