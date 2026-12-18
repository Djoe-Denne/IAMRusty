//! Staged, insert-only Link authority. No HTTP adapter is registered here.
use super::{PostgresBrowserSessionStore, StateRow};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use iam_domain::entity::oauth_transaction::ConsumedOAuthTransaction;
use iam_domain::port::{
    browser_link::{
        BrowserLinkError as Error, BrowserLinkPreview, BrowserLinkRecency, BrowserLinkStart,
        BrowserLinkStore, WorkLinkPreview, WorkLinkStage,
    },
    browser_session::{
        BrowserOperation, BrowserSessionError, EnterpriseSelection, ProviderAuthentication,
    },
};
use sea_orm::{DatabaseTransaction, DbErr};
use uuid::Uuid;

mod attempt;
mod business;
mod crypto;
mod session;
mod work;
mod work_test;

struct Context {
    tx: DatabaseTransaction,
    session: StateRow,
    user_id: Uuid,
    proof_deadline: Option<DateTime<Utc>>,
    authenticated_at: DateTime<Utc>,
    policy: BrowserLinkRecency,
}

fn storage(_: DbErr) -> Error {
    Error::Unavailable
}

const fn session_error(error: &BrowserSessionError) -> Error {
    match error {
        BrowserSessionError::SessionUnavailable => Error::SessionUnavailable,
        BrowserSessionError::InvalidRequest => Error::InvalidRequest,
        BrowserSessionError::FlowUnavailable => Error::FlowUnavailable,
        _ => Error::Unavailable,
    }
}

#[async_trait]
impl BrowserLinkStore for PostgresBrowserSessionStore {
    async fn cancel_work_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        attempt_id: Uuid,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), Error> {
        let context = self
            .authorized_link_context(
                BrowserOperation::EnterpriseLinkCancel,
                reference,
                proof,
                policy,
            )
            .await?;
        let attempt = attempt::ready(&context, browser_hash, true).await?;
        if attempt.id != attempt_id {
            return Err(Error::FlowUnavailable);
        }
        session::invalidate(&context).await?;
        self.commit_link_context(context).await
    }

    async fn start_work_test(
        &self,
        reference: &str,
        proof: &str,
        test_id: Uuid,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<iam_domain::port::browser_link::WorkTestStart, Error> {
        let context = self
            .authorized_link_context(
                BrowserOperation::EnterpriseTestStart,
                reference,
                proof,
                policy,
            )
            .await?;
        let start = self.pending_test(&context, test_id).await?;
        self.commit_link_context(context).await?;
        Ok(start)
    }

    async fn work_test_callback(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        outcome: Option<iam_domain::entity::work_connection::TestOutcome>,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), Error> {
        self.validate_or_record_test(reference, consumed, outcome, policy)
            .await
    }

    async fn start_work_link(
        &self,
        reference: &str,
        proof: &str,
        selection: EnterpriseSelection,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(BrowserLinkStart, iam_domain::entity::provider::Provider), Error> {
        self.begin_work_link(reference, proof, selection, policy)
            .await
    }

    async fn check_work_link(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), Error> {
        let context = self.link_context(reference, policy, None).await?;
        let attempt = attempt::callback(&context, consumed, browser_hash).await?;
        self.verify_work_link(&context, &attempt).await?;
        self.commit_link_context(context).await
    }

    async fn finish_work_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        stage: WorkLinkStage,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<WorkLinkPreview, Error> {
        let operation = match stage {
            WorkLinkStage::Preview => BrowserOperation::EnterpriseLinkComplete,
            WorkLinkStage::Confirm { .. } => BrowserOperation::EnterpriseLinkConfirm,
        };
        let context = self
            .authorized_link_context(operation, reference, proof, policy)
            .await?;
        let attempt = attempt::ready(&context, browser_hash, true).await?;
        let preview = self.verify_work_link(&context, &attempt).await?;
        let connection = preview.connection_id;
        let prepared: work::PreparedWorkLink = crypto::open(&attempt, reference)?;
        if prepared.connection_id != connection || prepared.provider != attempt.provider {
            return Err(Error::FlowUnavailable);
        }
        business::check_work(&context, &attempt.provider, &prepared.subject).await?;
        if let WorkLinkStage::Confirm { attempt_id } = stage {
            if attempt.id != attempt_id {
                return Err(Error::FlowUnavailable);
            }
            business::insert_work(&context, &attempt.provider, prepared.subject, connection)
                .await?;
            attempt::consume(&context, attempt.id).await?;
        } else if Utc::now() >= attempt.expires_at {
            return Err(Error::FlowUnavailable);
        }
        self.commit_link_context(context).await?;
        Ok(preview)
    }

    async fn start_link(
        &self,
        reference: &str,
        proof: &str,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<BrowserLinkStart, Error> {
        if policy.is_none() {
            return Err(Error::Unavailable);
        }
        self.cleanup()
            .await
            .map_err(|error| session_error(&error))?;
        let context = self
            .authorized_link_context(BrowserOperation::GithubLinkStart, reference, proof, policy)
            .await?;
        let start = attempt::start(&context).await?;
        self.commit_link_context(context).await?;
        Ok(start)
    }

    async fn bind_link(
        &self,
        reference: &str,
        start: &BrowserLinkStart,
        oauth_state_hash: [u8; 32],
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), Error> {
        let context = self.link_context(reference, policy, None).await?;
        attempt::bind(&context, start, oauth_state_hash).await?;
        self.commit_link_context(context).await
    }

    async fn prepare_link(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        mut authentication: ProviderAuthentication,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), Error> {
        let context = self.link_context(reference, policy, None).await?;
        let attempt = attempt::callback(&context, consumed, browser_hash).await?;
        if attempt.work_admission.is_some() {
            return self
                .prepare_work_link(
                    context,
                    &attempt,
                    reference,
                    consumed.id(),
                    authentication.profile.id,
                )
                .await;
        }
        if attempt.provider != "github" {
            return Err(Error::FlowUnavailable);
        }
        authentication.profile.email = authentication
            .profile
            .email
            .filter(|email| !email.trim().is_empty());
        if let Err(error) = business::check(&context, &authentication).await {
            if matches!(
                error,
                Error::ProviderAlreadyLinked | Error::ProviderEmailConflict
            ) {
                attempt::fail(&context, attempt.id, &error).await?;
                self.commit_link_context(context).await?;
            }
            return Err(error);
        }
        crypto::prepare(
            &context,
            &attempt,
            reference,
            consumed.id(),
            &authentication,
        )
        .await?;
        self.commit_link_context(context).await
    }

    async fn preview_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        policy: Option<BrowserLinkRecency>,
    ) -> Result<BrowserLinkPreview, Error> {
        let context = self
            .authorized_link_context(
                BrowserOperation::GithubLinkComplete,
                reference,
                proof,
                policy,
            )
            .await?;
        let attempt = attempt::ready(&context, browser_hash, false).await?;
        let authentication = crypto::open(&attempt, reference)?;
        business::check(&context, &authentication).await?;
        let preview = BrowserLinkPreview {
            provider_login: (!authentication.profile.username.trim().is_empty())
                .then_some(authentication.profile.username),
            email: authentication.profile.email,
        };
        if Utc::now() >= attempt.expires_at {
            return Err(Error::FlowUnavailable);
        }
        self.commit_link_context(context).await?;
        Ok(preview)
    }

    async fn confirm_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), Error> {
        let context = self
            .authorized_link_context(
                BrowserOperation::GithubLinkConfirm,
                reference,
                proof,
                policy,
            )
            .await?;
        let attempt = attempt::ready(&context, browser_hash, false).await?;
        let authentication = crypto::open(&attempt, reference)?;
        business::insert(&context, authentication).await?;
        attempt::consume(&context, attempt.id).await?;
        self.commit_link_context(context).await
    }
}
