//! Password preparation and browser writer commit remain separate from legacy
//! token issuance. No platform access/refresh token is created on this path.

use std::{sync::Arc, time::Duration};

use iam_domain::port::browser_session::{
    BrowserFactorAttempt, BrowserGrant, BrowserPasswordOutcome, BrowserSessionError,
    BrowserSessionStore,
};
use iam_domain::port::totp::{PasswordFactorProof, TotpError, VerifiedTotpStep};

use super::login::{LoginError, LoginUseCase};

pub struct BrowserSessionUseCase {
    pub store: Arc<dyn BrowserSessionStore>,
    login: Arc<dyn LoginUseCase>,
}

impl BrowserSessionUseCase {
    pub fn new(store: Arc<dyn BrowserSessionStore>, login: Arc<dyn LoginUseCase>) -> Self {
        Self { store, login }
    }

    pub async fn password(
        &self,
        grant: &BrowserGrant,
        email: &str,
        password: &str,
        return_to: Option<&str>,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        let snapshot = self
            .login
            .prepare_browser_password(email, password)
            .await
            .map_err(|error| match error {
                LoginError::InvalidCredentials => BrowserSessionError::InvalidCredentials,
                _ => BrowserSessionError::Unavailable,
            })?;
        writer_budget(
            self.store
                .finish_password(grant, &snapshot, return_target(return_to)),
        )
        .await
    }

    pub async fn start_github(
        &self,
        grant: &BrowserGrant,
        return_to: Option<&str>,
    ) -> Result<[u8; 32], BrowserSessionError> {
        writer_budget(self.store.start_github(grant, return_target(return_to))).await
    }

    pub async fn mfa(
        &self,
        grant: &BrowserGrant,
        code: &str,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        let snapshot = match writer_budget(self.store.pending_factor(grant)).await? {
            BrowserFactorAttempt::Github => {
                return writer_budget(self.store.finish_github_factor(grant, code)).await;
            }
            BrowserFactorAttempt::Password(snapshot) => snapshot,
        };
        let proof = self
            .login
            .prepare_browser_password_factor(&snapshot, Some(code))
            .await
            .map_err(map_factor_error)?;
        let proof = match proof {
            PasswordFactorProof::Verified {
                enrollment_id,
                step,
            } => VerifiedTotpStep {
                enrollment_id,
                step,
            },
            PasswordFactorProof::NotEnrolled => return Err(BrowserSessionError::FlowUnavailable),
        };
        writer_budget(self.store.finish_mfa(grant, &snapshot, proof)).await
    }

    pub async fn record_password_login(&self, user_id: uuid::Uuid, email: String) {
        // Event transport is best-effort and must not hold the browser response.
        if tokio::time::timeout(
            Duration::from_millis(250),
            self.login.publish_browser_password_login(user_id, email),
        )
        .await
        .is_err()
        {
            tracing::warn!("Timed out publishing browser password login event");
        }
    }
}

fn return_target(return_to: Option<&str>) -> &'static str {
    match return_to {
        Some("/status") => "/status",
        Some("/status/") => "/status/",
        _ => "/",
    }
}

pub fn map_factor_error(error: TotpError) -> BrowserSessionError {
    match error {
        TotpError::Required | TotpError::InvalidProof => BrowserSessionError::InvalidCode,
        TotpError::Throttled => BrowserSessionError::Throttled,
        TotpError::Unavailable => BrowserSessionError::Unavailable,
        TotpError::NotFound | TotpError::Conflict => BrowserSessionError::FlowUnavailable,
    }
}

pub async fn writer_budget<T>(
    work: impl std::future::Future<Output = Result<T, BrowserSessionError>>,
) -> Result<T, BrowserSessionError> {
    tokio::time::timeout(Duration::from_secs(3), work)
        .await
        .map_err(|_| BrowserSessionError::Unavailable)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_factor_errors_preserve_retry_throttle_and_unavailability() {
        assert!(matches!(
            map_factor_error(TotpError::InvalidProof),
            BrowserSessionError::InvalidCode
        ));
        assert!(matches!(
            map_factor_error(TotpError::Required),
            BrowserSessionError::InvalidCode
        ));
        assert!(matches!(
            map_factor_error(TotpError::Throttled),
            BrowserSessionError::Throttled
        ));
        assert!(matches!(
            map_factor_error(TotpError::Unavailable),
            BrowserSessionError::Unavailable
        ));
        assert!(matches!(
            map_factor_error(TotpError::Conflict),
            BrowserSessionError::FlowUnavailable
        ));
        assert!(matches!(
            map_factor_error(TotpError::NotFound),
            BrowserSessionError::FlowUnavailable
        ));
    }
}
