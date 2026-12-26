//! Browser protocol orchestration behind a private writer port.
//!
//! Business account reads use the shared command registry; atomic session commits
//! stay on the specialized writer path and never issue platform access tokens.

mod enterprise_signup;
mod github_signup;
mod link;
pub use enterprise_signup::EnterpriseSignupCallback;
pub use github_signup::BrowserGithubSignupCallback;

use std::{sync::Arc, time::Duration};

use iam_domain::port::browser_session::{
    BrowserChallenge, BrowserFactorAttempt, BrowserGrant, BrowserOperation, BrowserPasswordOutcome,
    BrowserProviderResult, BrowserSessionError, BrowserSessionStore, EnterpriseSelection,
    EnterpriseStart,
};
use iam_domain::port::totp::{PasswordFactorProof, TotpError, VerifiedTotpStep};
use iam_domain::{entity::oauth_transaction::ConsumedOAuthTransaction, error::DomainError};

use super::login::{LoginError, LoginUseCase};
use super::oauth::{OAuthError, OAuthUseCase};
use super::registration::{RegistrationError, RegistrationUseCase};
use super::user::UserProfile;
use crate::command::{user::GetUserCommand, CommandContext, GenericCommandService};
use iam_domain::service::auth_service::SignupRequest;

// Begin only after the writer commit: three seconds of proof age plus one
// second of Check delivery. HTTP separately enforces the eight-second response.
const LOGOUT_CONFIRMATION_HORIZON: Duration = Duration::from_secs(4);
// Factor rotation also covers the deployment's elapsed-time uncertainty.
const FACTOR_CONFIRMATION_HORIZON: Duration = Duration::from_secs(5);

pub enum BrowserCompletion {
    PendingFactor,
    Authenticated {
        reference: String,
        user: Box<UserProfile>,
        return_to: String,
        remaining: u32,
        recommend_totp: bool,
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
    registration: Option<Arc<dyn RegistrationUseCase>>,
    link_recency: Option<iam_domain::port::browser_link::BrowserLinkRecency>,
    link_store: Option<Arc<dyn iam_domain::port::browser_link::BrowserLinkStore>>,
}

impl BrowserSessionUseCase {
    #[must_use]
    pub const fn new(store: Arc<dyn BrowserSessionStore>, login: Arc<dyn LoginUseCase>) -> Self {
        Self {
            store,
            login,
            registration: None,
            link_recency: None,
            link_store: None,
        }
    }

    #[must_use]
    pub fn with_registration(mut self, registration: Arc<dyn RegistrationUseCase>) -> Self {
        self.registration = Some(registration);
        self
    }

    #[must_use]
    pub fn with_link_store(
        mut self,
        store: Arc<dyn iam_domain::port::browser_link::BrowserLinkStore>,
    ) -> Self {
        self.link_store = Some(store);
        self
    }

    /// Inject policy only; this does not authorize or enable a Link writer.
    #[must_use]
    pub const fn with_link_recency(
        mut self,
        policy: Option<iam_domain::port::browser_link::BrowserLinkRecency>,
    ) -> Self {
        self.link_recency = policy;
        self
    }

    /// Missing or disabled Link policy cannot admit a Link operation.
    ///
    /// # Errors
    /// Returns `Unavailable` until an explicit, positive policy is configured.
    pub fn require_link_recency(
        &self,
    ) -> Result<iam_domain::port::browser_link::BrowserLinkRecency, BrowserSessionError> {
        self.link_recency.ok_or(BrowserSessionError::Unavailable)
    }

    /// Register using the existing application boundary after consuming possession.
    ///
    /// # Errors
    /// Rejects invalid input/flow; uncertain persistence never returns success.
    pub async fn signup<P: Send, F>(
        &self,
        reference: &str,
        proof: &str,
        email: String,
        password: String,
        admit: impl FnOnce() -> F + Send,
    ) -> Result<(), BrowserSessionError>
    where
        F: std::future::Future<Output = Result<P, BrowserSessionError>> + Send,
    {
        // Refuse misconfigured adapters before creating any registration state.
        self.registration
            .as_ref()
            .ok_or(BrowserSessionError::Unavailable)?;
        let grant = self
            .consume(BrowserOperation::Signup, reference, proof)
            .await?;
        let _permit = admit().await?;
        writer_budget(self.store.begin_signup(&grant)).await?;
        let registration_token = self
            .login
            .signup(SignupRequest { email, password })
            .await
            .map_err(|error| match error {
                LoginError::InvalidEmail
                | LoginError::WeakPassword
                | LoginError::UserAlreadyExists => BrowserSessionError::InvalidRequest,
                _ => BrowserSessionError::Unavailable,
            })?;
        writer_budget(self.store.save_signup(&grant, &registration_token)).await
    }

    /// Exclusively claim the continuation before token-free registration completion.
    ///
    /// # Errors
    /// Only definite username collisions permit retry; uncertain commits fail closed.
    pub async fn complete_signup(
        &self,
        reference: &str,
        proof: &str,
        username: String,
    ) -> Result<(), BrowserSessionError> {
        let registration = self
            .registration
            .as_ref()
            .ok_or(BrowserSessionError::Unavailable)?;
        let grant = self
            .consume(BrowserOperation::SignupComplete, reference, proof)
            .await?;
        iam_domain::service::registration_service::UsernameValidator::validate(&username)
            .map_err(|_| BrowserSessionError::InvalidRequest)?;
        let claim = writer_budget(self.store.claim_signup(&grant)).await?;
        match registration
            .complete_browser_registration(&claim.registration_token, username)
            .await
        {
            Ok(()) => writer_budget(self.store.finish_signup(&grant, &claim)).await,
            Err(RegistrationError::DomainError(DomainError::UsernameTaken)) => {
                writer_budget(self.store.release_signup_username(&grant, &claim)).await?;
                Err(BrowserSessionError::UsernameTaken)
            }
            Err(error) => Err(match error {
                RegistrationError::DomainError(
                    DomainError::InvalidToken
                    | DomainError::TokenExpired
                    | DomainError::UserNotFound
                    | DomainError::RegistrationAlreadyComplete,
                ) => BrowserSessionError::FlowUnavailable,
                RegistrationError::DomainError(_) => BrowserSessionError::Unavailable,
            }),
        }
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

    /// Preserve a bootstrap restriction across pending keys and reauthentication.
    ///
    /// # Errors
    /// Rejects non-login operations and unsupported preservation implementations.
    pub async fn challenge_for_auth(
        &self,
        operation: BrowserOperation,
        reference: Option<&str>,
        public_jwk: Option<&str>,
        guided_existing: bool,
        session_reference: Option<&str>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        if !matches!(
            operation,
            BrowserOperation::Password
                | BrowserOperation::GithubStart
                | BrowserOperation::EnterpriseStart
        ) {
            return Err(BrowserSessionError::InvalidRequest);
        }
        writer_budget(self.store.challenge_for_auth(
            operation,
            reference,
            public_jwk,
            guided_existing,
            session_reference,
        ))
        .await
    }

    /// Bootstrap a sign-in attempt in the shared browser Login generation.
    ///
    /// # Errors
    /// Rejects invalid keys, closed generations and unavailable writer state.
    pub async fn challenge_login(
        &self,
        bootstrap: iam_domain::port::browser_session::BrowserLoginBootstrap<'_>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        writer_budget(self.store.challenge_login(bootstrap)).await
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
        let recommend_totp = writer_budget(self.store.finish_sign_in(&admission)).await?;
        let remaining = u32::try_from((expires_at - chrono::Utc::now()).num_seconds())
            .ok()
            .filter(|remaining| *remaining > 0)
            .ok_or(BrowserSessionError::Unavailable)?;
        if let Some(email) = password_login_email {
            self.record_password_login(user_id, email).await;
        }
        Ok(BrowserCompletion::Authenticated {
            reference,
            user: Box::new(user),
            return_to,
            remaining,
            recommend_totp,
        })
    }

    /// Stage or commit a change after verifying the corresponding browser authority.
    ///
    /// # Errors
    /// Rejects invalid or expired proofs and unavailable writer state.
    pub async fn change_authenticator(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
        action: iam_domain::port::browser_session::AuthenticatorAction,
        replicated: bool,
    ) -> Result<iam_domain::port::browser_session::AuthenticatorResult, BrowserSessionError> {
        use iam_domain::port::browser_session::AuthenticatorResult;
        let result = writer_budget(
            self.store
                .change_authenticator(operation, reference, proof, action),
        )
        .await?;
        if replicated && matches!(result, AuthenticatorResult::Confirmed(_)) {
            tokio::time::sleep(FACTOR_CONFIRMATION_HORIZON).await;
        }
        Ok(result)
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

    /// Refresh `step_up_verified_at` via an active TOTP authenticator code.
    ///
    /// # Errors
    /// Rejects invalid codes, throttling, expired sessions, or unavailable writers.
    pub async fn step_up_totp(
        &self,
        reference: &str,
        proof: &str,
        code: &str,
        replicated: bool,
    ) -> Result<chrono::DateTime<chrono::Utc>, BrowserSessionError> {
        writer_budget(
            self.store
                .complete_step_up_totp(reference, proof, code, replicated),
        )
        .await
    }

    /// Refresh `step_up_verified_at` via current password for accounts without TOTP.
    ///
    /// # Errors
    /// Rejects accounts with TOTP enabled, throttled attempts, wrong credentials, or session mismatches.
    pub async fn step_up_password<F, Fut, P>(
        &self,
        reference: &str,
        proof: &str,
        email: &str,
        password: &str,
        replicated: bool,
        admit: F,
    ) -> Result<chrono::DateTime<chrono::Utc>, BrowserSessionError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<P, BrowserSessionError>>,
    {
        let _permit = admit().await?;
        let (grant, deadline) =
            writer_budget(self.store.authorize_step_up(reference, proof, replicated)).await?;
        let expected_user_id = grant
            .user_id
            .ok_or(BrowserSessionError::SessionUnavailable)?;
        let snapshot = self
            .login
            .prepare_browser_password_for_user(expected_user_id, email, password)
            .await
            .map_err(|err| match err {
                LoginError::InvalidCredentials | LoginError::UserNotFound => {
                    BrowserSessionError::InvalidCredentials
                }
                _ => BrowserSessionError::Unavailable,
            })?;
        writer_budget(
            self.store
                .commit_step_up_password(&grant, &snapshot, deadline),
        )
        .await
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
    /// Returns generic credential refusal, verified pending-stage feedback,
    /// writer protocol errors, or `Unavailable`.
    pub async fn password<P: Send, F>(
        &self,
        commands: &GenericCommandService,
        request: &BrowserPasswordRequest<'_>,
        admit: impl FnOnce() -> F + Send,
    ) -> Result<BrowserCompletion, BrowserSessionError>
    where
        F: std::future::Future<Output = Result<P, BrowserSessionError>> + Send,
    {
        let grant = self
            .consume(BrowserOperation::Password, request.reference, request.proof)
            .await?;
        // HTTP owns the limiter implementation; application owns its ordering and
        // holds its permit through command execution and the final writer fence.
        let _permit = admit().await?;
        let snapshot = self
            .login
            .prepare_browser_password(request.email, request.password)
            .await
            .map_err(|error| match error {
                LoginError::InvalidCredentials => BrowserSessionError::InvalidCredentials,
                LoginError::RegistrationIncomplete => BrowserSessionError::RegistrationIncomplete,
                LoginError::EmailNotVerified => BrowserSessionError::EmailNotVerified,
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

    /// # Errors
    /// Rejects an invalid browser proof or an unavailable organization connection.
    pub async fn start_enterprise(
        &self,
        reference: &str,
        proof: &str,
        entry: &str,
        connection_id: uuid::Uuid,
        return_to: Option<&str>,
    ) -> Result<EnterpriseStart, BrowserSessionError> {
        let entry_digest = super::work_connection::entry_digest(entry)
            .ok_or(BrowserSessionError::FlowUnavailable)?;
        let grant = self
            .consume(BrowserOperation::EnterpriseStart, reference, proof)
            .await?;
        let selection = EnterpriseSelection {
            connection_id,
            entry_digest,
        };
        writer_budget(
            self.store
                .start_enterprise(&grant, selection, return_target(return_to)),
        )
        .await
    }

    /// # Errors
    /// Rejects an obsolete or mismatched admission before any provider exchange,
    /// and rechecks the admission when recording the result.
    pub async fn enterprise_callback(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
        oauth: &dyn OAuthUseCase,
        consumed: &ConsumedOAuthTransaction,
        code: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), BrowserSessionError> {
        let provider = consumed.provider();
        tokio::time::timeout(Duration::from_secs(30), async {
            writer_budget(
                self.store
                    .check_enterprise_callback(reference, flow_hash, provider),
            )
            .await?;
            let result = provider_result(oauth, consumed, code, error).await;
            writer_budget(
                self.store
                    .record_enterprise_callback(flow_hash, provider, result),
            )
            .await
        })
        .await
        .map_err(|_| BrowserSessionError::Unavailable)?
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

fn return_target(return_to: Option<&str>) -> &str {
    match return_to {
        Some(path @ ("/status" | "/status/" | "/account/settings")) => path,
        Some(path) if canonical_project_path(path) => path,
        _ => "/",
    }
}

fn canonical_project_path(path: &str) -> bool {
    path.strip_prefix("/projects/").is_some_and(|id| {
        uuid::Uuid::try_parse(id).is_ok_and(|uuid| {
            id == uuid
                .hyphenated()
                .encode_lower(&mut uuid::Uuid::encode_buffer())
        })
    })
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
    use super::{
        await_established_confirmation, map_factor_error, provider_failure, return_target,
    };
    use iam_domain::{
        error::DomainError,
        port::{
            browser_session::{BrowserOperation, BrowserProviderResult, BrowserSessionError},
            totp::TotpError,
        },
    };
    use std::time::Duration;

    #[test]
    fn public_project_return_requires_the_canonical_page_path() {
        let project = "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc";
        assert_eq!(return_target(Some(project)), project);
        for invalid in [
            "/projects/6F31CF47-09E7-4321-9998-F97423CB57BC",
            "/projects/6f31cf4709e743219998f97423cb57bc",
            "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc/",
            "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc?x=1",
            "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc#section",
            "/projects/%36f31cf47-09e7-4321-9998-f97423cb57bc",
            "//projects/6f31cf47-09e7-4321-9998-f97423cb57bc",
        ] {
            assert_eq!(return_target(Some(invalid)), "/", "{invalid}");
        }
    }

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

#[cfg(test)]
#[path = "tests/step_up_stub.rs"]
mod step_up_tests;
