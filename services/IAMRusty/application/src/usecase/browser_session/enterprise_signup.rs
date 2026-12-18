//! Explicit Signup is not a fallback from an unlinked enterprise Login.
use super::{
    return_target, writer_budget, BrowserCompletion, BrowserOperation,
    BrowserSessionError as Error, BrowserSessionUseCase, ConsumedOAuthTransaction,
    EnterpriseSelection, EnterpriseStart, GenericCommandService, OAuthUseCase,
};
use iam_domain::{
    entity::oauth_transaction::OAuthOperation,
    port::{
        browser_session::{
            BrowserSignupMetadata, EnterpriseSignupProfile, EnterpriseSignupResult as ResultState,
        },
        repository::oauth_transaction_repository::ProviderSignupError,
    },
    service::registration_service::UsernameValidator,
};
use std::time::Duration;
use uuid::Uuid;

pub struct EnterpriseSignupCallback<'a> {
    pub reference: &'a str,
    pub consumed: &'a ConsumedOAuthTransaction,
    pub browser_hash: [u8; 32],
    pub code: Option<&'a str>,
    pub error: Option<&'a str>,
}

impl EnterpriseSignupCallback<'_> {
    async fn exchange(&self, oauth: &dyn OAuthUseCase) -> ResultState {
        let code = match (self.error, self.code) {
            (Some("access_denied"), None) => return ResultState::Cancelled,
            (None, Some(code)) if !code.trim().is_empty() => code,
            _ => return ResultState::Rejected,
        };
        match oauth.authenticate_browser_signup(code, self.consumed).await {
            Ok(authentication) => {
                let profile = authentication.profile;
                ResultState::Authenticated(EnterpriseSignupProfile {
                    subject: profile.id,
                    username: profile.username,
                    email: profile.email.filter(|email| !email.trim().is_empty()),
                    email_verified: profile.email_verified,
                })
            }
            Err(ProviderSignupError::Storage) => ResultState::Unavailable,
            Err(_) => ResultState::Rejected,
        }
    }
}

impl BrowserSessionUseCase {
    /// # Errors
    /// Refuses live sessions and references whose inactivity cannot be confirmed.
    pub async fn require_inactive_signup_session(&self, reference: &str) -> Result<(), Error> {
        writer_budget(self.store.require_inactive_signup_session(reference)).await
    }

    /// # Errors
    /// Rejects invalid proof, selection, admission or return binding.
    pub async fn start_enterprise_signup(
        &self,
        reference: &str,
        proof: &str,
        entry: &str,
        connection_id: Uuid,
        return_to: Option<&str>,
    ) -> Result<EnterpriseStart, Error> {
        let grant = self
            .consume(BrowserOperation::EnterpriseSignupStart, reference, proof)
            .await?;
        let selection = EnterpriseSelection {
            connection_id,
            entry_digest: super::super::work_connection::entry_digest(entry)
                .ok_or(Error::FlowUnavailable)?,
        };
        writer_budget(self.store.start_enterprise_signup(
            &grant,
            selection,
            return_target(return_to),
        ))
        .await
    }

    /// # Errors
    /// Rejects a selection withdrawn during authorization URL generation.
    pub async fn check_enterprise_signup_start(
        &self,
        reference: &str,
        start: &EnterpriseStart,
    ) -> Result<(), Error> {
        writer_budget(self.store.check_enterprise_signup(
            reference,
            start.flow_hash,
            &start.provider,
        ))
        .await
    }

    /// # Errors
    /// Rejects a stale flow or wrong intent before exchange and rechecks at staging.
    pub async fn enterprise_signup_callback(
        &self,
        oauth: &dyn OAuthUseCase,
        request: EnterpriseSignupCallback<'_>,
    ) -> Result<(), Error> {
        let consumed = request.consumed;
        if consumed.operation() != &OAuthOperation::Signup {
            return Err(Error::FlowUnavailable);
        }
        let flow = consumed.browser_flow_hash().ok_or(Error::FlowUnavailable)?;
        writer_budget(self.store.check_enterprise_signup(
            request.reference,
            flow,
            consumed.provider(),
        ))
        .await?;
        let result = tokio::time::timeout(Duration::from_secs(30), request.exchange(oauth))
            .await
            .map_err(|_| Error::Unavailable)?;
        writer_budget(self.store.record_enterprise_signup(
            request.reference,
            consumed,
            request.browser_hash,
            result,
        ))
        .await
    }

    /// # Errors
    /// Returns only protocol guidance when the preparation is not eligible.
    pub async fn complete_enterprise_signup(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
    ) -> Result<BrowserSignupMetadata, Error> {
        let grant = self
            .consume(BrowserOperation::EnterpriseSignupComplete, reference, proof)
            .await?;
        writer_budget(
            self.store
                .enterprise_signup_metadata(&grant, reference, browser_hash),
        )
        .await
    }

    /// # Errors
    /// Rejects invalid proof or input, stale admission and competing claims.
    pub async fn confirm_enterprise_signup(
        &self,
        commands: &GenericCommandService,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        username: String,
        email: Option<String>,
    ) -> Result<BrowserCompletion, Error> {
        let grant = self
            .consume(BrowserOperation::EnterpriseSignupConfirm, reference, proof)
            .await?;
        UsernameValidator::validate(&username).map_err(|_| Error::InvalidRequest)?;
        let outcome = writer_budget(self.store.confirm_enterprise_signup(
            &grant,
            reference,
            browser_hash,
            username,
            email,
        ))
        .await?;
        self.finalize(commands, outcome).await
    }

    /// # Errors
    /// Rejects invalid proof or a different, expired or already consumed attempt.
    pub async fn cancel_enterprise_signup(
        &self,
        reference: &str,
        proof: &str,
    ) -> Result<(), Error> {
        let grant = self
            .consume(BrowserOperation::EnterpriseSignupCancel, reference, proof)
            .await?;
        writer_budget(self.store.cancel_enterprise_signup(&grant)).await
    }
}
