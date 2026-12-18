//! Validated Link recency input, not a grant of linking authority.
use super::browser_session::{EnterpriseSelection, ProviderAuthentication};
use crate::entity::oauth_transaction::ConsumedOAuthTransaction;
use crate::entity::provider::Provider;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::{num::NonZeroU32, time::Duration};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BrowserLinkError {
    #[error("Session unavailable")]
    SessionUnavailable,
    #[error("Reauthentication required")]
    ReauthenticationRequired,
    #[error("Verified existing address required")]
    VerifiedAddressRequired,
    #[error("Link attempt unavailable")]
    FlowUnavailable,
    #[error("Provider already linked")]
    ProviderAlreadyLinked,
    #[error("Provider email conflict")]
    ProviderEmailConflict,
    #[error("Invalid link request")]
    InvalidRequest,
    #[error("Link unavailable")]
    Unavailable,
}

/// Server-only START result. Never serialize this ticket to the browser.
pub struct BrowserLinkStart {
    pub attempt_id: Uuid,
    pub user_id: Uuid,
}

/// Private result of matching a previously authorized Test to the initiating
/// session. The caller cannot select a provider, candidate or organization.
pub struct WorkTestStart {
    pub provider: Provider,
    pub binding: [u8; 32],
    pub expires_at: i64,
}

impl std::fmt::Debug for BrowserLinkStart {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BrowserLinkStart([redacted])")
    }
}

pub struct BrowserLinkPreview {
    pub provider_login: Option<String>,
    pub email: Option<String>,
}

impl std::fmt::Debug for BrowserLinkPreview {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BrowserLinkPreview([redacted])")
    }
}

/// Proof-consuming entry points finish replay I/O before taking writer locks.
/// Callback preparation requires the committed, explicitly staged Link context.
#[async_trait]
pub trait BrowserLinkStore: Send + Sync {
    /// Discard this exact preview and its encrypted preparation without
    /// ending the established session or cancelling a later attempt.
    async fn cancel_work_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        attempt_id: Uuid,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), BrowserLinkError>;

    async fn start_work_test(
        &self,
        reference: &str,
        proof: &str,
        test_id: Uuid,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<WorkTestStart, BrowserLinkError>;

    /// Validate before provider I/O and again under the same locks as the
    /// immutable result insert. None is a read, never a successful exchange.
    async fn work_test_callback(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        outcome: Option<crate::entity::work_connection::TestOutcome>,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), BrowserLinkError>;

    /// Begin an explicit LDAP association from the proved current session.
    async fn start_work_link(
        &self,
        reference: &str,
        proof: &str,
        selection: EnterpriseSelection,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(BrowserLinkStart, Provider), BrowserLinkError>;

    /// Check that the bound work Link is still current before caller I/O.
    async fn check_work_link(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), BrowserLinkError>;

    /// Preview or commit the identity-only association with a fresh proof.
    async fn finish_work_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        stage: WorkLinkStage,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<WorkLinkPreview, BrowserLinkError>;

    /// Begin only after consuming an exact established START proof.
    ///
    /// # Errors
    /// Returns session, policy, proof, conflict or storage refusal.
    async fn start_link(
        &self,
        reference: &str,
        proof: &str,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<BrowserLinkStart, BrowserLinkError>;

    /// Bind an OAuth transaction created by IAM, before exposing its authorize URL.
    ///
    /// # Errors
    /// Rejects stale tickets, mismatched targets or unavailable policy/storage.
    async fn bind_link(
        &self,
        reference: &str,
        start: &BrowserLinkStart,
        oauth_state_hash: [u8; 32],
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), BrowserLinkError>;

    /// Prepare private provider data; no account or method is changed here.
    ///
    /// # Errors
    /// Returns callback-binding, policy, conflict or storage refusal.
    async fn prepare_link(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        authentication: ProviderAuthentication,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), BrowserLinkError>;

    /// Return display-only metadata after consuming an exact COMPLETE proof.
    ///
    /// # Errors
    /// Returns session, preparation, policy, conflict or proof refusal.
    async fn preview_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        policy: Option<BrowserLinkRecency>,
    ) -> Result<BrowserLinkPreview, BrowserLinkError>;

    /// Consume an exact CONFIRM proof and commit only insert-only business writes.
    ///
    /// # Errors
    /// Never reports success before a confirmed commit; preserves safe conflicts.
    async fn confirm_link(
        &self,
        reference: &str,
        proof: &str,
        browser_hash: [u8; 32],
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), BrowserLinkError>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WorkLinkStage {
    Preview,
    Confirm { attempt_id: Uuid },
}

pub struct WorkLinkPreview {
    pub connection_id: Uuid,
    pub attempt_id: Uuid,
    pub label: String,
}

/// A checked deployment policy supplies the age for the writer to enforce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrowserLinkRecency {
    maximum_age_seconds: NonZeroU32,
}

impl BrowserLinkRecency {
    #[must_use]
    pub const fn new(maximum_age_seconds: NonZeroU32) -> Self {
        Self {
            maximum_age_seconds,
        }
    }

    #[must_use]
    pub const fn maximum_age_seconds(self) -> NonZeroU32 {
        self.maximum_age_seconds
    }

    /// Future authentication timestamps and the exact expiry boundary are refused.
    /// Renewal timestamps must never be supplied as authentication timestamps.
    #[must_use]
    pub fn allows(self, authenticated_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
        now.signed_duration_since(authenticated_at)
            .to_std()
            .is_ok_and(|age| age < Duration::from_secs(u64::from(self.maximum_age_seconds.get())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn link_freshness_ends_at_the_configured_age() {
        let policy = BrowserLinkRecency::new(NonZeroU32::new(600).expect("positive age"));
        let authenticated_at = DateTime::from_timestamp(1_800_000_000, 0).expect("fixture time");

        assert!(policy.allows(
            authenticated_at,
            authenticated_at + TimeDelta::milliseconds(599_999)
        ));
        assert!(!policy.allows(authenticated_at, authenticated_at + TimeDelta::seconds(600)));
        assert!(!policy.allows(
            authenticated_at,
            authenticated_at - TimeDelta::milliseconds(1)
        ));
    }
}
