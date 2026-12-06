//! Browser protocol orchestration behind a private writer port.
//!
//! Business account reads use the shared command registry; atomic session commits
//! stay on the specialized writer path and never issue platform access tokens.

use std::{sync::Arc, time::Duration};

use iam_domain::port::browser_session::{
    BrowserChallenge, BrowserFactorAttempt, BrowserGrant, BrowserOperation, BrowserPasswordOutcome,
    BrowserProviderResult, BrowserSessionError, BrowserSessionStore,
};
use iam_domain::port::totp::{PasswordFactorProof, TotpError, VerifiedTotpStep};
use iam_domain::{entity::oauth_transaction::ConsumedOAuthTransaction, error::DomainError};

use super::login::{LoginError, LoginUseCase};
use super::oauth::{OAuthError, OAuthUseCase};
use super::user::UserProfile;
use crate::command::{user::GetUserCommand, CommandContext, GenericCommandService};

// Begin only after the writer commit: three seconds of proof age plus one
// second of Check delivery. HTTP separately enforces the eight-second response.
const LOGOUT_CONFIRMATION_HORIZON: Duration = Duration::from_secs(4);

pub enum BrowserCompletion {
    PendingFactor,
    Authenticated {
        reference: String,
        user: UserProfile,
        return_to: String,
        remaining: u32,
    },
}

/// Parsed browser input, not a credential and deliberately not serializable.
pub struct BrowserPasswordRequest<'a> {
    pub reference: &'a str,
    pub proof: &'a str,
    pub email: &'a str,
    pub password: &'a str,
    pub return_to: Option<&'a str>,
}

pub struct BrowserSessionUseCase {
    store: Arc<dyn BrowserSessionStore>,
    login: Arc<dyn LoginUseCase>,
}

impl BrowserSessionUseCase {
    #[must_use]
    pub const fn new(store: Arc<dyn BrowserSessionStore>, login: Arc<dyn LoginUseCase>) -> Self {
        Self { store, login }
    }

    /// Issue a challenge under the bounded writer budget.
    ///
    /// # Errors
    /// Preserves the store's protocol refusal or returns `Unavailable` on timeout.
    pub async fn challenge(
        &self,
        operation: BrowserOperation,
        reference: Option<&str>,
        public_jwk: Option<&str>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        writer_budget(self.store.challenge(operation, reference, public_jwk)).await
    }

    /// Consume a proof without admitting an account response.
    ///
    /// # Errors
    /// Preserves proof/state errors or returns `Unavailable` on timeout.
    async fn consume(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
    ) -> Result<BrowserGrant, BrowserSessionError> {
        writer_budget(self.store.consume(operation, reference, proof)).await
    }

    /// Execute the registered business command; replicated admission needs no writer.
    ///
    /// # Errors
    /// Returns `Unavailable` if the business command cannot complete.
    pub async fn read_account(
        commands: &GenericCommandService,
        user_id: uuid::Uuid,
    ) -> Result<UserProfile, BrowserSessionError> {
        let context = CommandContext::new()
            .with_user_id(user_id)
            .with_metadata("operation".into(), "get_user".into());
        commands
            .execute(GetUserCommand::new(user_id), context)
            .await
            .map_err(|_| BrowserSessionError::Unavailable)
    }

    /// Read the real account then apply the ordered, non-renewing writer fence.
    ///
    /// # Errors
    /// Returns the proof/fence refusal, or `Unavailable` for command/timeout failure.
    pub async fn account(
        &self,
        commands: &GenericCommandService,
        reference: &str,
        proof: &str,
    ) -> Result<UserProfile, BrowserSessionError> {
        let grant = self
            .consume(BrowserOperation::Account, reference, proof)
            .await?;
        let id = grant
            .user_id
            .ok_or(BrowserSessionError::SessionUnavailable)?;
        let user = Self::read_account(commands, id).await?;
        writer_budget(self.store.admit_account(&grant)).await?;
        Ok(user)
    }

    /// Finalize a committed sign-in with the real account and final writer fence.
    ///
    /// # Errors
    /// Preserves fence errors; missing expiry or command failure is `Unavailable`.
    async fn finalize(
        &self,
        commands: &GenericCommandService,
        outcome: BrowserPasswordOutcome,
    ) -> Result<BrowserCompletion, BrowserSessionError> {
        let BrowserPasswordOutcome::Authenticated {
            reference,
            user_id,
            return_to,
            admission,
            expires_at,
            password_login_email,
        } = outcome
        else {
            return Ok(BrowserCompletion::PendingFactor);
        };
        let user = Self::read_account(commands, user_id).await?;
        writer_budget(self.store.admit_account(&admission)).await?;
        let remaining = u32::try_from((expires_at - chrono::Utc::now()).num_seconds())
            .ok()
            .filter(|remaining| *remaining > 0)
            .ok_or(BrowserSessionError::Unavailable)?;
        if let Some(email) = password_login_email {
            self.record_password_login(user_id, email).await;
        }
        Ok(BrowserCompletion::Authenticated {
            reference,
            user,
            return_to,
            remaining,
        })
    }

    /// Apply explicit renewal/logout, including the replicated logout horizon.
    ///
    /// # Errors
    /// Rejects other operations and preserves proof, replay and writer errors.
    pub async fn lifecycle(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
        replicated: bool,
    ) -> Result<(), BrowserSessionError> {
        if !matches!(
            operation,
            BrowserOperation::Renew | BrowserOperation::Logout
        ) {
            return Err(BrowserSessionError::InvalidRequest);
        }
        if replicated {
            return await_established_confirmation(
                operation,
                self.store
                    .established_lifecycle(operation, reference, proof),
            )
            .await;
        }
        let grant = self.consume(operation, reference, proof).await?;
        if operation == BrowserOperation::Logout {
            writer_budget(self.store.logout(&grant)).await
        } else {
            writer_budget(self.store.renew(&grant)).await
        }
    }

    /// Finish an already linked provider flow without issuing platform tokens.
    ///
    /// # Errors
    /// Preserves proof/provider state errors or returns `Unavailable` on timeout.
    pub async fn complete_github(
        &self,
        commands: &GenericCommandService,
        reference: &str,
        proof: &str,
    ) -> Result<BrowserCompletion, BrowserSessionError> {
        let grant = self
            .consume(BrowserOperation::Complete, reference, proof)
            .await?;
        let outcome = writer_budget(self.store.finish_github(&grant)).await?;
        self.finalize(commands, outcome).await
    }

    /// Check the pending binding before calling the provider, then record its result.
    ///
    /// # Errors
    /// Preserves pending state errors or returns `Unavailable` on timeout.
    pub async fn github_callback(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
        oauth: &dyn OAuthUseCase,
        consumed: &ConsumedOAuthTransaction,
        code: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), BrowserSessionError> {
        if consumed.provider().as_str() != "github" {
            return Err(BrowserSessionError::Unavailable);
        }
        tokio::time::timeout(Duration::from_secs(30), async {
            writer_budget(self.store.check_github_callback(reference, flow_hash)).await?;
            let result = provider_result(oauth, consumed, code, error).await;
            writer_budget(self.store.record_github_callback(flow_hash, result)).await
        })
        .await
        .map_err(|_| BrowserSessionError::Unavailable)?
    }

    /// Prepare a password snapshot and commit only against its locked epoch.
    ///
    /// # Errors
    /// Returns `InvalidCredentials`, writer protocol errors, or `Unavailable`.
    pub async fn password<P: Send>(
        &self,
        commands: &GenericCommandService,
        request: &BrowserPasswordRequest<'_>,
        admit: impl FnOnce() -> Result<P, BrowserSessionError> + Send,
    ) -> Result<BrowserCompletion, BrowserSessionError> {
        let grant = self
            .consume(BrowserOperation::Password, request.reference, request.proof)
            .await?;
        // HTTP owns the limiter implementation; application owns its ordering and
        // holds its permit through command execution and the final writer fence.
        let _permit = admit()?;
        let snapshot = self
            .login
            .prepare_browser_password(request.email, request.password)
            .await
            .map_err(|error| match error {
                LoginError::InvalidCredentials => BrowserSessionError::InvalidCredentials,
                _ => BrowserSessionError::Unavailable,
            })?;
        let outcome = writer_budget(self.store.finish_password(
            &grant,
            &snapshot,
            return_target(request.return_to),
        ))
        .await?;
        self.finalize(commands, outcome).await
    }

    /// Start a pending provider flow with an allowlisted return target.
    ///
    /// # Errors
    /// Preserves pending-state errors or returns `Unavailable` on timeout.
    pub async fn start_github(
        &self,
        reference: &str,
        proof: &str,
        return_to: Option<&str>,
    ) -> Result<[u8; 32], BrowserSessionError> {
        let grant = self
            .consume(BrowserOperation::GithubStart, reference, proof)
            .await?;
        writer_budget(self.store.start_github(&grant, return_target(return_to))).await
    }

    /// Verify the factor and atomically commit its step with the session.
    ///
    /// # Errors
    /// Preserves retry, throttle, pending-flow and unavailable protocol semantics.
    pub async fn mfa(
        &self,
        commands: &GenericCommandService,
        reference: &str,
        proof: &str,
        code: &str,
    ) -> Result<BrowserCompletion, BrowserSessionError> {
        let grant = self
            .consume(BrowserOperation::Mfa, reference, proof)
            .await?;
        let snapshot = match writer_budget(self.store.pending_factor(&grant)).await? {
            BrowserFactorAttempt::Github => {
                let outcome = writer_budget(self.store.finish_github_factor(&grant, code)).await?;
                return self.finalize(commands, outcome).await;
            }
            BrowserFactorAttempt::Password(snapshot) => snapshot,
        };
        let proof = self
            .login
            .prepare_browser_password_factor(&snapshot, Some(code))
            .await
            .map_err(|error| map_factor_error(&error))?;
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
        let outcome = writer_budget(self.store.finish_mfa(&grant, &snapshot, proof)).await?;
        self.finalize(commands, outcome).await
    }

    async fn record_password_login(&self, user_id: uuid::Uuid, email: String) {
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

async fn provider_result(
    oauth: &dyn OAuthUseCase,
    consumed: &ConsumedOAuthTransaction,
    code: Option<&str>,
    error: Option<&str>,
) -> BrowserProviderResult {
    if let Some(error) = error {
        return if error == "access_denied" {
            BrowserProviderResult::Cancelled
        } else {
            BrowserProviderResult::Rejected
        };
    }
    let Some(code) = code.filter(|value| !value.trim().is_empty()) else {
        return BrowserProviderResult::Rejected;
    };
    match oauth.prepare_linked_login(code, consumed).await {
        Ok(account) => BrowserProviderResult::Linked {
            user_id: account.user.id,
            auth_epoch: account.user.auth_epoch,
            subject: account.provider_subject,
        },
        Err(error) => provider_failure(&error),
    }
}

const fn provider_failure(error: &OAuthError) -> BrowserProviderResult {
    match error {
        OAuthError::DomainError(
            DomainError::RepositoryError(_) | DomainError::ConnectorNotConfigured(_),
        ) => BrowserProviderResult::Unavailable,
        _ => BrowserProviderResult::Rejected,
    }
}

fn return_target(return_to: Option<&str>) -> &'static str {
    match return_to {
        Some("/status") => "/status",
        Some("/status/") => "/status/",
        _ => "/",
    }
}

#[must_use]
pub const fn map_factor_error(error: &TotpError) -> BrowserSessionError {
    match error {
        TotpError::Required | TotpError::InvalidProof => BrowserSessionError::InvalidCode,
        TotpError::Throttled => BrowserSessionError::Throttled,
        TotpError::Unavailable => BrowserSessionError::Unavailable,
        TotpError::NotFound | TotpError::Conflict => BrowserSessionError::FlowUnavailable,
    }
}

/// Bound one writer operation without translating its protocol error.
///
/// # Errors
/// Returns the operation's error, or `Unavailable` when its budget expires.
async fn writer_budget<T>(
    work: impl std::future::Future<Output = Result<T, BrowserSessionError>>,
) -> Result<T, BrowserSessionError> {
    tokio::time::timeout(Duration::from_secs(3), work)
        .await
        .map_err(|_| BrowserSessionError::Unavailable)?
}

async fn await_established_confirmation(
    operation: BrowserOperation,
    work: impl std::future::Future<Output = Result<(), BrowserSessionError>>,
) -> Result<(), BrowserSessionError> {
    writer_budget(work).await?;
    if operation == BrowserOperation::Logout {
        tokio::time::sleep(LOGOUT_CONFIRMATION_HORIZON).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{await_established_confirmation, map_factor_error, provider_failure};
    use iam_domain::{
        error::DomainError,
        port::{
            browser_session::{BrowserOperation, BrowserProviderResult, BrowserSessionError},
            totp::TotpError,
        },
    };
    use std::time::Duration;

    #[test]
    fn provider_lookup_failure_is_not_an_identity_rejection() {
        assert!(matches!(
            provider_failure(&DomainError::RepositoryError("fixture failure".into()).into()),
            BrowserProviderResult::Unavailable
        ));
        assert!(matches!(
            provider_failure(&DomainError::UserNotFound.into()),
            BrowserProviderResult::Rejected
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn logout_confirmation_horizon_starts_only_after_the_writer_replies() {
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let (commit, committed) = tokio::sync::oneshot::channel();
        let reply = tokio::spawn(await_established_confirmation(
            BrowserOperation::Logout,
            async move {
                entered.send(()).expect("signal writer entry");
                committed.await.expect("confirm writer commit");
                Ok(())
            },
        ));
        waiting.await.expect("writer started");
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(!reply.is_finished());
        let commit_time = tokio::time::Instant::now();
        commit.send(()).expect("writer completed");
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(3999)).await;
        assert!(!reply.is_finished());
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(reply.await.expect("join browser response").is_ok());
        assert_eq!(commit_time.elapsed(), Duration::from_secs(4));
    }

    #[tokio::test(start_paused = true)]
    async fn renewal_has_no_logout_delay_and_refusal_never_confirms_logout() {
        let started = tokio::time::Instant::now();
        assert!(
            await_established_confirmation(BrowserOperation::Renew, async { Ok(()) })
                .await
                .is_ok()
        );
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert!(matches!(
            await_established_confirmation(BrowserOperation::Logout, async {
                Err(BrowserSessionError::SessionUnavailable)
            })
            .await,
            Err(BrowserSessionError::SessionUnavailable)
        ));
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[test]
    fn browser_factor_errors_preserve_retry_throttle_and_unavailability() {
        assert!(matches!(
            map_factor_error(&TotpError::InvalidProof),
            BrowserSessionError::InvalidCode
        ));
        assert!(matches!(
            map_factor_error(&TotpError::Required),
            BrowserSessionError::InvalidCode
        ));
        assert!(matches!(
            map_factor_error(&TotpError::Throttled),
            BrowserSessionError::Throttled
        ));
        assert!(matches!(
            map_factor_error(&TotpError::Unavailable),
            BrowserSessionError::Unavailable
        ));
        assert!(matches!(
            map_factor_error(&TotpError::Conflict),
            BrowserSessionError::FlowUnavailable
        ));
        assert!(matches!(
            map_factor_error(&TotpError::NotFound),
            BrowserSessionError::FlowUnavailable
        ));
    }
}
