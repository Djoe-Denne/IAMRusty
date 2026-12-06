use super::{return_target, writer_budget, BrowserCompletion, BrowserSessionUseCase, OAuthUseCase};
use crate::command::GenericCommandService;
use iam_domain::{
    entity::oauth_transaction::{ConsumedOAuthTransaction, OAuthOperation},
    port::{
        browser_session::{
            BrowserOperation, BrowserSessionError as Error, BrowserSignupMetadata,
            BrowserSignupProviderResult,
        },
        repository::oauth_transaction_repository::ProviderSignupError,
    },
};
use std::time::Duration;

pub struct BrowserGithubSignupCallback<'a> {
    pub reference: &'a str,
    pub flow_hash: [u8; 32],
    pub consumed: &'a ConsumedOAuthTransaction,
    pub browser_hash: [u8; 32],
    pub code: Option<&'a str>,
    pub error: Option<&'a str>,
}

impl BrowserSessionUseCase {
    /// Begin only after possession proof, binding Signup rather than Login.
    ///
    /// # Errors
    /// Refuses stale proof or unavailable pending state.
    pub async fn start_github_signup(
        &self,
        reference: &str,
        proof: &str,
        return_to: Option<&str>,
    ) -> Result<[u8; 32], Error> {
        let grant = self
            .consume(BrowserOperation::GithubSignupStart, reference, proof)
            .await?;
        writer_budget(
            self.store
                .start_github_signup(&grant, return_target(return_to)),
        )
        .await
    }

    /// Exchange once after both independent browser bindings were checked.
    ///
    /// # Errors
    /// Refuses invalid mode/binding and never returns preparation secrets.
    pub async fn github_signup_callback(
        &self,
        oauth: &dyn OAuthUseCase,
        request: &BrowserGithubSignupCallback<'_>,
    ) -> Result<(), Error> {
        if request.consumed.operation() != &OAuthOperation::Signup
            || request.consumed.provider().as_str() != "github"
        {
            return Err(Error::FlowUnavailable);
        }
        tokio::time::timeout(Duration::from_secs(30), async {
            writer_budget(
                self.store
                    .check_github_signup_callback(request.reference, request.flow_hash),
            )
            .await?;
            let result = if let Some(error) = request.error {
                if error == "access_denied" {
                    BrowserSignupProviderResult::Cancelled
                } else {
                    BrowserSignupProviderResult::Rejected
                }
            } else if let Some(code) = request.code.filter(|code| !code.trim().is_empty()) {
                match oauth
                    .authenticate_browser_signup(code, request.consumed)
                    .await
                {
                    Ok(authentication) => {
                        BrowserSignupProviderResult::Authenticated(authentication)
                    }
                    Err(ProviderSignupError::Storage) => BrowserSignupProviderResult::Unavailable,
                    Err(_) => BrowserSignupProviderResult::Rejected,
                }
            } else {
                BrowserSignupProviderResult::Rejected
            };
            writer_budget(self.store.record_github_signup(
                request.reference,
                request.consumed,
                request.browser_hash,
                result,
            ))
            .await
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }

    /// Read safe metadata without consuming the provider preparation.
    ///
    /// # Errors
    /// Returns safe occupied/linked guidance or a protocol/dependency refusal.
    pub async fn complete_github_signup(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
    ) -> Result<BrowserSignupMetadata, Error> {
        let grant = self
            .consume(BrowserOperation::GithubSignupComplete, reference, proof)
            .await?;
        writer_budget(
            self.store
                .github_signup_metadata(&grant, reference, browser_hash),
        )
        .await
    }

    /// Commit account, link and first browser session together, without platform tokens.
    ///
    /// # Errors
    /// Rejects invalid values and preserves atomic writer/proof refusals.
    pub async fn confirm_github_signup(
        &self,
        commands: &GenericCommandService,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        username: String,
        email: Option<String>,
    ) -> Result<BrowserCompletion, Error> {
        let grant = self
            .consume(BrowserOperation::GithubSignupConfirm, reference, proof)
            .await?;
        iam_domain::service::registration_service::UsernameValidator::validate(&username)
            .map_err(|_| Error::InvalidRequest)?;
        let outcome = writer_budget(self.store.confirm_github_signup(
            &grant,
            reference,
            browser_hash,
            username,
            email,
        ))
        .await?;
        self.finalize(commands, outcome).await
    }
}
