//! Link orchestration delegates to the dedicated proof-consuming writer port.
use super::BrowserSessionUseCase;
use iam_domain::{
    entity::oauth_transaction::ConsumedOAuthTransaction,
    port::{
        browser_link::{
            BrowserLinkError as Error, BrowserLinkPreview, BrowserLinkStart, BrowserLinkStore,
            WorkLinkPreview, WorkLinkStage,
        },
        browser_session::{EnterpriseSelection, ProviderAuthentication},
    },
};

impl BrowserSessionUseCase {
    /// # Errors
    /// Refuses unapproved connections, invalid references, or stale account proofs.
    pub async fn start_work_link(
        &self,
        reference: &str,
        proof: &str,
        entry: &str,
        connection_id: uuid::Uuid,
    ) -> Result<(BrowserLinkStart, iam_domain::entity::provider::Provider), Error> {
        let selection = EnterpriseSelection {
            connection_id,
            entry_digest: crate::usecase::work_connection::entry_digest(entry)
                .ok_or(Error::FlowUnavailable)?,
        };
        self.link_writer()?
            .start_work_link(reference, proof, selection, self.link_recency)
            .await
    }

    /// # Errors
    /// Refuses stale or mismatched callbacks before provider exchange.
    pub async fn check_work_link(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
    ) -> Result<(), Error> {
        self.link_writer()?
            .check_work_link(reference, consumed, browser_hash, self.link_recency)
            .await
    }

    /// # Errors
    /// Requires a fresh proof and current admission for preview and confirmation.
    pub async fn finish_work_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        stage: WorkLinkStage,
    ) -> Result<WorkLinkPreview, Error> {
        self.link_writer()?
            .finish_work_link(reference, proof, browser_hash, stage, self.link_recency)
            .await
    }

    fn link_writer(&self) -> Result<&dyn BrowserLinkStore, Error> {
        self.link_store.as_deref().ok_or(Error::Unavailable)
    }

    /// Begin an explicit attempt; proof replay is consumed before writer locks.
    ///
    /// # Errors
    /// Preserves policy, proof, session and writer refusals.
    pub async fn start_link(
        &self,
        reference: &str,
        proof: &str,
    ) -> Result<BrowserLinkStart, Error> {
        self.link_writer()?
            .start_link(reference, proof, self.link_recency)
            .await
    }

    /// Bind the server-created OAuth transaction before returning any authorize URL.
    ///
    /// # Errors
    /// Refuses a stale ticket, wrong target or unavailable policy.
    pub async fn bind_link(
        &self,
        reference: &str,
        start: &BrowserLinkStart,
        state_hash: [u8; 32],
    ) -> Result<(), Error> {
        self.link_writer()?
            .bind_link(reference, start, state_hash, self.link_recency)
            .await
    }

    /// Store authenticated provider data privately, without business mutations.
    ///
    /// # Errors
    /// Refuses wrong callback bindings, conflicts, stale authentication or storage failure.
    pub async fn prepare_link(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        authentication: ProviderAuthentication,
    ) -> Result<(), Error> {
        self.link_writer()?
            .prepare_link(
                reference,
                consumed,
                browser_hash,
                authentication,
                self.link_recency,
            )
            .await
    }

    /// Read safe metadata without consuming the preparation.
    ///
    /// # Errors
    /// Preserves proof, session, policy, transaction and conflict refusals.
    pub async fn preview_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
    ) -> Result<BrowserLinkPreview, Error> {
        self.link_writer()?
            .preview_link(reference, proof, browser_hash, self.link_recency)
            .await
    }

    /// Confirm only after the account/address/provider writes commit together.
    ///
    /// # Errors
    /// Never converts an uncertain commit or a policy refusal into success.
    pub async fn confirm_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
    ) -> Result<(), Error> {
        self.link_writer()?
            .confirm_link(reference, proof, browser_hash, self.link_recency)
            .await
    }
}
