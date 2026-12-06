//! Narrow browser transport authority. None of these internal inputs come from
//! a client principal or constitute a platform Bearer credential.

use super::super::service::password_authentication::PreparedPasswordAuthentication;
use async_trait::async_trait;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BrowserOperation {
    Password,
    Account,
    Mfa,
    Renew,
    Logout,
    GithubStart,
    Complete,
}

impl BrowserOperation {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Account => "account",
            Self::Mfa => "mfa",
            Self::Renew => "renew",
            Self::Logout => "logout",
            Self::GithubStart => "github_start",
            Self::Complete => "complete",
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
            _ => self.name(),
        }
    }

    #[must_use]
    pub const fn uses_pending_reference(self) -> bool {
        !matches!(self, Self::Account | Self::Renew | Self::Logout)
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
}

/// Private transport secrets deliberately have no Debug/Serialize implementation.
pub struct BrowserChallenge {
    pub nonce: String,
    pub key_id: String,
    pub server_time: i64,
    pub flow_reference: Option<String>,
}

/// A consumed proof, still requiring a final writer fence.
pub struct BrowserGrant {
    pub reference_hash: String,
    pub operation: BrowserOperation,
    pub user_id: Option<Uuid>,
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

pub enum BrowserFactorAttempt {
    Password(PreparedPasswordAuthentication),
    Github,
}

#[async_trait]
pub trait BrowserSessionStore: Send + Sync {
    async fn challenge(
        &self,
        operation: BrowserOperation,
        reference: Option<&str>,
        public_jwk: Option<&str>,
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

    async fn start_github(
        &self,
        grant: &BrowserGrant,
        return_to: &str,
    ) -> Result<[u8; 32], BrowserSessionError>;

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
