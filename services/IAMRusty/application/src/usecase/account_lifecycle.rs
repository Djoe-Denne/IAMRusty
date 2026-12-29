//! Application orchestration for IAM account suspension, deletion, follow-up, and erasure (ADR 0425).

use chrono::{DateTime, Utc};
use iam_domain::port::account_lifecycle::{
    AccountLifecycleStore, AccountLifecycleStoreError, AccountLifecycleSummary,
    CombinedResponsibilityReport, HiveLifecycleClient, IssuedFollowUpSession,
    IssuedLifecycleChallenge, LifecycleChallengePurpose, LifecyclePeerError, LifecycleProof,
    ManifestoLifecycleClient, PendingTransferSummary, ResponsibilityItem,
    ServiceResponsibilityReport, TransferScope,
};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const PEER_CHECK_TIMEOUT: Duration = Duration::from_secs(3);
const PEER_ERASURE_TIMEOUT: Duration = Duration::from_secs(15);
const ERASURE_DEFER_BACKOFF_SECS: i64 = 60;

/// Follow-up status response returned only to a verified `X-Account-Followup-Token`.
#[derive(Debug, Clone, Serialize)]
pub struct FollowUpStatusResponse {
    pub status: &'static str,
    pub deletion_requested_at: DateTime<Utc>,
    pub erasure_due_at: DateTime<Utc>,
    pub pending_transfers: Vec<PendingTransferSummary>,
    pub transfers_complete: bool,
}

/// Authenticated follow-up response (never issues an ordinary browser session cookie).
#[derive(Debug, Clone, Serialize)]
pub struct FollowUpAuthResponse {
    pub followup_token: String,
    pub expires_at: DateTime<Utc>,
    pub status: &'static str,
    pub deletion_requested_at: DateTime<Utc>,
    pub erasure_due_at: DateTime<Utc>,
    pub pending_transfers: Vec<PendingTransferSummary>,
    pub transfers_complete: bool,
}

/// Outcome of a due-erasure sweep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErasureSweepReport {
    pub erased_users: Vec<Uuid>,
    pub deferred_users: Vec<Uuid>,
}

/// Application errors for account lifecycle operations.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AccountLifecycleError {
    #[error("explicit acknowledgement of irreversible deletion effects is required")]
    AcknowledgementRequired,
    #[error("unresolved responsibilities prevent this lifecycle transition")]
    UnresolvedResponsibilities(Box<CombinedResponsibilityReport>),
    #[error("responsibility verification service unavailable")]
    ResponsibilityCheckUnavailable(Box<CombinedResponsibilityReport>),
    #[error("invalid lifecycle state transition")]
    InvalidState,
    #[error("invalid credentials or verification proof")]
    InvalidCredentials,
    #[error("invalid or expired follow-up token")]
    InvalidFollowUpToken,
    #[error("transfer already effective and cannot be cancelled")]
    TransferAlreadyEffective,
    #[error("resource or transfer not found")]
    NotFound,
    #[error("account lifecycle service unavailable")]
    Unavailable,
}

impl From<AccountLifecycleStoreError> for AccountLifecycleError {
    fn from(error: AccountLifecycleStoreError) -> Self {
        match error {
            AccountLifecycleStoreError::NotFound => Self::NotFound,
            AccountLifecycleStoreError::InvalidState => Self::InvalidState,
            AccountLifecycleStoreError::InvalidCredentials => Self::InvalidCredentials,
            AccountLifecycleStoreError::InvalidFollowUpToken => Self::InvalidFollowUpToken,
            AccountLifecycleStoreError::Unavailable => Self::Unavailable,
        }
    }
}

/// Orchestrates IAM account lifecycle transitions with Hive and Manifesto checks.
pub struct AccountLifecycleUseCase {
    store: Arc<dyn AccountLifecycleStore>,
    hive: Arc<dyn HiveLifecycleClient>,
    manifesto: Arc<dyn ManifestoLifecycleClient>,
    platform_issuer: String,
    grace_days: u32,
}

impl AccountLifecycleUseCase {
    #[must_use]
    pub const fn new(
        store: Arc<dyn AccountLifecycleStore>,
        hive: Arc<dyn HiveLifecycleClient>,
        manifesto: Arc<dyn ManifestoLifecycleClient>,
        platform_issuer: String,
        grace_days: u32,
    ) -> Self {
        Self {
            store,
            hive,
            manifesto,
            platform_issuer,
            grace_days,
        }
    }

    /// Fetch the caller's authoritative lifecycle summary.
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError`] if the user cannot be read.
    pub async fn summary(
        &self,
        user_id: Uuid,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleError> {
        self.store
            .get_summary(user_id, self.grace_days)
            .await
            .map_err(Into::into)
    }

    /// Query Hive and Manifesto concurrently with bounded timeout; never treats missing response as clear.
    pub async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> CombinedResponsibilityReport {
        let (hive_res, manifesto_res) = tokio::join!(
            tokio::time::timeout(
                PEER_CHECK_TIMEOUT,
                self.hive.assess_responsibilities(user_id, issuer)
            ),
            tokio::time::timeout(
                PEER_CHECK_TIMEOUT,
                self.manifesto.assess_responsibilities(user_id, issuer)
            ),
        );
        let hive = to_service_report(hive_res);
        let manifesto = to_service_report(manifesto_res);
        let all_clear = hive.is_clear() && manifesto.is_clear();
        CombinedResponsibilityReport {
            hive,
            manifesto,
            all_clear,
        }
    }

    /// Suspend an active account after synchronously verifying zero blocking responsibilities.
    ///
    /// # Errors
    /// Fails closed on unreachable Hive/Manifesto checks or unresolved blocking responsibilities.
    pub async fn suspend(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleError> {
        self.require_responsibilities_clear(user_id, issuer).await?;
        self.store
            .suspend_account(user_id, issuer, self.grace_days)
            .await
            .map_err(Into::into)
    }

    /// Move an active account into `pending_deletion` after acknowledgement and live checks.
    ///
    /// # Errors
    /// Fails closed on missing acknowledgement, unavailable peers, or unresolved responsibilities.
    pub async fn request_deletion(
        &self,
        user_id: Uuid,
        issuer: &str,
        acknowledge_irreversible_effects: bool,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleError> {
        if !acknowledge_irreversible_effects {
            return Err(AccountLifecycleError::AcknowledgementRequired);
        }
        self.require_responsibilities_clear(user_id, issuer).await?;
        self.store
            .request_deletion(user_id, issuer, self.grace_days)
            .await
            .map_err(Into::into)
    }

    /// Issue a single-use verified-email code for passwordless reactivation or follow-up.
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError::Unavailable`] only on infrastructure failure.
    pub async fn issue_challenge(
        &self,
        email: &str,
        purpose: LifecycleChallengePurpose,
    ) -> Result<Option<IssuedLifecycleChallenge>, AccountLifecycleError> {
        self.store
            .issue_challenge(email, purpose)
            .await
            .map_err(Into::into)
    }

    /// Reactivate a suspended account without automatically unarchiving any org or project.
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError::InvalidCredentials`] on invalid proof or non-suspended account.
    pub async fn reactivate(
        &self,
        proof: LifecycleProof<'_>,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleError> {
        self.store
            .reactivate_suspended(proof, &self.platform_issuer, self.grace_days)
            .await
            .map_err(Into::into)
    }

    /// Authenticate a hidden `pending_deletion` account for limited follow-up (never opens a session).
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError::InvalidCredentials`] on bad proof or wrong account state.
    pub async fn authenticate_followup(
        &self,
        proof: LifecycleProof<'_>,
    ) -> Result<FollowUpAuthResponse, AccountLifecycleError> {
        let IssuedFollowUpSession {
            user_id,
            token,
            expires_at,
            deletion_requested_at,
            erasure_due_at,
        } = self.store.authenticate_followup(proof).await?;
        let (pending_transfers, transfers_complete) = self
            .collect_pending_transfers(user_id, &self.platform_issuer)
            .await;
        Ok(FollowUpAuthResponse {
            followup_token: token,
            expires_at,
            status: "pending_deletion",
            deletion_requested_at,
            erasure_due_at,
            pending_transfers,
            transfers_complete,
        })
    }

    /// Inspect `pending_deletion` status and live pending transfers via follow-up token only.
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError::InvalidFollowUpToken`] if the token is missing, revoked, or expired.
    pub async fn followup_status(
        &self,
        token: &str,
    ) -> Result<FollowUpStatusResponse, AccountLifecycleError> {
        let verified = self.store.verify_followup_token(token).await?;
        let (pending_transfers, transfers_complete) = self
            .collect_pending_transfers(verified.user_id, &self.platform_issuer)
            .await;
        Ok(FollowUpStatusResponse {
            status: "pending_deletion",
            deletion_requested_at: verified.deletion_requested_at,
            erasure_due_at: verified.erasure_due_at,
            pending_transfers,
            transfers_complete,
        })
    }

    /// Immediately revoke a follow-up token server-side when the user closes follow-up (`S-11.4`).
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError::Unavailable`] if IAM storage fails.
    pub async fn close_followup(&self, token: &str) -> Result<(), AccountLifecycleError> {
        self.store
            .revoke_followup_token(token)
            .await
            .map_err(Into::into)
    }

    /// Cancel pending deletion and restore active account state without undoing completed transfers/archives.
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError`] if the follow-up token is invalid or account is not pending deletion.
    pub async fn cancel_deletion(
        &self,
        token: &str,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleError> {
        self.store
            .cancel_pending_deletion(token, &self.platform_issuer, self.grace_days)
            .await
            .map_err(Into::into)
    }

    /// Cancel one pending transfer during hidden-account follow-up without unarchiving its resource.
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError::TransferAlreadyEffective`] if the nominee already accepted.
    pub async fn cancel_pending_transfer(
        &self,
        token: &str,
        scope: TransferScope,
        resource_id: Uuid,
        transfer_id: Uuid,
    ) -> Result<(), AccountLifecycleError> {
        let verified = self.store.verify_followup_token(token).await?;
        let result = match scope {
            TransferScope::Organization => tokio::time::timeout(
                PEER_CHECK_TIMEOUT,
                self.hive.cancel_pending_transfer(
                    verified.user_id,
                    &self.platform_issuer,
                    resource_id,
                    transfer_id,
                ),
            )
            .await
            .unwrap_or(Err(LifecyclePeerError::Unavailable)),
            TransferScope::Project => tokio::time::timeout(
                PEER_CHECK_TIMEOUT,
                self.manifesto.cancel_pending_transfer(
                    verified.user_id,
                    &self.platform_issuer,
                    resource_id,
                    transfer_id,
                ),
            )
            .await
            .unwrap_or(Err(LifecyclePeerError::Unavailable)),
        };
        result.map_err(map_peer_error)
    }

    /// Execute definitive erasure for all `pending_deletion` accounts whose grace window has elapsed.
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError::Unavailable`] if IAM cannot enumerate due accounts.
    pub async fn run_due_erasures(
        &self,
        now: DateTime<Utc>,
    ) -> Result<ErasureSweepReport, AccountLifecycleError> {
        self.run_due_erasures_with_stop(now, None).await
    }

    /// Execute definitive erasure with cooperative shutdown checking between users.
    ///
    /// # Errors
    /// Returns [`AccountLifecycleError::Unavailable`] if IAM cannot enumerate due accounts.
    pub async fn run_due_erasures_with_stop(
        &self,
        now: DateTime<Utc>,
        stop: Option<&tokio::sync::watch::Receiver<bool>>,
    ) -> Result<ErasureSweepReport, AccountLifecycleError> {
        let due = self.store.list_due_erasures(now, 32).await?;
        let mut erased_users = Vec::new();
        let mut deferred_users = Vec::new();
        let next_attempt = now + chrono::Duration::seconds(ERASURE_DEFER_BACKOFF_SECS);
        for account in due {
            if stop.is_some_and(|rx| *rx.borrow() || rx.has_changed().is_err()) {
                let _ = self.store.defer_erasure(account.user_id, now).await;
                deferred_users.push(account.user_id);
                continue;
            }
            let (hive_res, manifesto_res) = tokio::join!(
                tokio::time::timeout(
                    PEER_ERASURE_TIMEOUT,
                    self.hive
                        .apply_account_erasure(account.user_id, &self.platform_issuer)
                ),
                tokio::time::timeout(
                    PEER_ERASURE_TIMEOUT,
                    self.manifesto
                        .apply_account_erasure(account.user_id, &self.platform_issuer)
                ),
            );
            let peers_ok = matches!((hive_res, manifesto_res), (Ok(Ok(())), Ok(Ok(()))));
            if !peers_ok {
                let _ = self
                    .store
                    .defer_erasure(account.user_id, next_attempt)
                    .await;
                deferred_users.push(account.user_id);
                continue;
            }
            if self
                .store
                .finalize_erasure(account.user_id, &self.platform_issuer)
                .await
                .is_ok()
            {
                erased_users.push(account.user_id);
            } else {
                let _ = self
                    .store
                    .defer_erasure(account.user_id, next_attempt)
                    .await;
                deferred_users.push(account.user_id);
            }
        }
        let _ = self.store.purge_published_lifecycle_outbox(now).await;
        Ok(ErasureSweepReport {
            erased_users,
            deferred_users,
        })
    }

    async fn require_responsibilities_clear(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), AccountLifecycleError> {
        let report = self.assess_responsibilities(user_id, issuer).await;
        if report.hive.is_unavailable() || report.manifesto.is_unavailable() {
            return Err(AccountLifecycleError::ResponsibilityCheckUnavailable(
                Box::new(report),
            ));
        }
        if !report.all_clear {
            return Err(AccountLifecycleError::UnresolvedResponsibilities(Box::new(
                report,
            )));
        }
        Ok(())
    }

    async fn collect_pending_transfers(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> (Vec<PendingTransferSummary>, bool) {
        let (hive_res, manifesto_res) = tokio::join!(
            tokio::time::timeout(
                PEER_CHECK_TIMEOUT,
                self.hive.list_pending_transfers(user_id, issuer)
            ),
            tokio::time::timeout(
                PEER_CHECK_TIMEOUT,
                self.manifesto.list_pending_transfers(user_id, issuer)
            ),
        );
        let mut transfers = Vec::new();
        let mut complete = true;
        if let Ok(Ok(mut list)) = hive_res {
            transfers.append(&mut list);
        } else {
            complete = false;
        }
        if let Ok(Ok(mut list)) = manifesto_res {
            transfers.append(&mut list);
        } else {
            complete = false;
        }
        (transfers, complete)
    }
}

fn to_service_report(
    outcome: Result<
        Result<Vec<ResponsibilityItem>, LifecyclePeerError>,
        tokio::time::error::Elapsed,
    >,
) -> ServiceResponsibilityReport {
    match outcome {
        Ok(Ok(items)) => {
            let blocking_count = items.iter().filter(|item| item.blocking).count();
            ServiceResponsibilityReport::Ready {
                items,
                blocking_count,
            }
        }
        _ => ServiceResponsibilityReport::Unavailable,
    }
}

const fn map_peer_error(error: LifecyclePeerError) -> AccountLifecycleError {
    match error {
        LifecyclePeerError::TransferAlreadyEffective => {
            AccountLifecycleError::TransferAlreadyEffective
        }
        LifecyclePeerError::NotFound => AccountLifecycleError::NotFound,
        LifecyclePeerError::Unavailable => AccountLifecycleError::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use iam_domain::{
        entity::user::AccountLifecycleStatus,
        port::account_lifecycle::{DueErasureAccount, VerifiedFollowUpSession},
    };
    use std::sync::Mutex;

    struct MockStore {
        status: Mutex<AccountLifecycleStatus>,
        due: Mutex<Vec<DueErasureAccount>>,
        erased: Mutex<Vec<Uuid>>,
    }

    impl MockStore {
        fn active() -> Self {
            Self {
                status: Mutex::new(AccountLifecycleStatus::Active),
                due: Mutex::new(Vec::new()),
                erased: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl AccountLifecycleStore for MockStore {
        async fn get_summary(
            &self,
            user_id: Uuid,
            grace_days: u32,
        ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
            Ok(AccountLifecycleSummary {
                user_id,
                status: *self.status.lock().unwrap(),
                suspended_at: None,
                deletion_requested_at: None,
                erasure_due_at: None,
                erased_at: None,
                deletion_grace_days: grace_days,
            })
        }

        async fn suspend_account(
            &self,
            user_id: Uuid,
            _issuer: &str,
            grace_days: u32,
        ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
            *self.status.lock().unwrap() = AccountLifecycleStatus::Suspended;
            Ok(AccountLifecycleSummary {
                user_id,
                status: AccountLifecycleStatus::Suspended,
                suspended_at: Some(Utc::now()),
                deletion_requested_at: None,
                erasure_due_at: None,
                erased_at: None,
                deletion_grace_days: grace_days,
            })
        }

        async fn request_deletion(
            &self,
            user_id: Uuid,
            _issuer: &str,
            grace_days: u32,
        ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
            *self.status.lock().unwrap() = AccountLifecycleStatus::PendingDeletion;
            Ok(AccountLifecycleSummary {
                user_id,
                status: AccountLifecycleStatus::PendingDeletion,
                suspended_at: None,
                deletion_requested_at: Some(Utc::now()),
                erasure_due_at: Some(Utc::now()),
                erased_at: None,
                deletion_grace_days: grace_days,
            })
        }

        async fn issue_challenge(
            &self,
            _email: &str,
            _purpose: LifecycleChallengePurpose,
        ) -> Result<Option<IssuedLifecycleChallenge>, AccountLifecycleStoreError> {
            Ok(None)
        }

        async fn reactivate_suspended(
            &self,
            _proof: LifecycleProof<'_>,
            _issuer: &str,
            grace_days: u32,
        ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
            *self.status.lock().unwrap() = AccountLifecycleStatus::Active;
            Ok(AccountLifecycleSummary {
                user_id: Uuid::nil(),
                status: AccountLifecycleStatus::Active,
                suspended_at: None,
                deletion_requested_at: None,
                erasure_due_at: None,
                erased_at: None,
                deletion_grace_days: grace_days,
            })
        }

        async fn authenticate_followup(
            &self,
            _proof: LifecycleProof<'_>,
        ) -> Result<IssuedFollowUpSession, AccountLifecycleStoreError> {
            Ok(IssuedFollowUpSession {
                user_id: Uuid::nil(),
                token: "followup-token-secret".into(),
                expires_at: Utc::now(),
                deletion_requested_at: Utc::now(),
                erasure_due_at: Utc::now(),
            })
        }

        async fn verify_followup_token(
            &self,
            token: &str,
        ) -> Result<VerifiedFollowUpSession, AccountLifecycleStoreError> {
            if token == "valid-token" {
                Ok(VerifiedFollowUpSession {
                    user_id: Uuid::nil(),
                    deletion_requested_at: Utc::now(),
                    erasure_due_at: Utc::now(),
                })
            } else {
                Err(AccountLifecycleStoreError::InvalidFollowUpToken)
            }
        }

        async fn revoke_followup_token(
            &self,
            _token: &str,
        ) -> Result<(), AccountLifecycleStoreError> {
            Ok(())
        }

        async fn cancel_pending_deletion(
            &self,
            token: &str,
            _issuer: &str,
            grace_days: u32,
        ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
            self.verify_followup_token(token).await?;
            *self.status.lock().unwrap() = AccountLifecycleStatus::Active;
            Ok(AccountLifecycleSummary {
                user_id: Uuid::nil(),
                status: AccountLifecycleStatus::Active,
                suspended_at: None,
                deletion_requested_at: None,
                erasure_due_at: None,
                erased_at: None,
                deletion_grace_days: grace_days,
            })
        }

        async fn list_due_erasures(
            &self,
            _now: DateTime<Utc>,
            _limit: u32,
        ) -> Result<Vec<DueErasureAccount>, AccountLifecycleStoreError> {
            Ok(self.due.lock().unwrap().clone())
        }

        async fn defer_erasure(
            &self,
            _user_id: Uuid,
            _next_attempt_at: DateTime<Utc>,
        ) -> Result<(), AccountLifecycleStoreError> {
            Ok(())
        }

        async fn finalize_erasure(
            &self,
            user_id: Uuid,
            _issuer: &str,
        ) -> Result<DateTime<Utc>, AccountLifecycleStoreError> {
            self.erased.lock().unwrap().push(user_id);
            Ok(Utc::now())
        }

        async fn purge_published_lifecycle_outbox(
            &self,
            _now: DateTime<Utc>,
        ) -> Result<u64, AccountLifecycleStoreError> {
            Ok(0)
        }
    }

    struct StubPeer {
        items: Result<Vec<ResponsibilityItem>, LifecyclePeerError>,
        cancel: Result<(), LifecyclePeerError>,
        erasure: Result<(), LifecyclePeerError>,
    }

    #[async_trait]
    impl HiveLifecycleClient for StubPeer {
        async fn assess_responsibilities(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
            self.items.clone()
        }
        async fn list_pending_transfers(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
            Ok(Vec::new())
        }
        async fn cancel_pending_transfer(
            &self,
            _: Uuid,
            _: &str,
            _: Uuid,
            _: Uuid,
        ) -> Result<(), LifecyclePeerError> {
            self.cancel
        }
        async fn apply_account_erasure(&self, _: Uuid, _: &str) -> Result<(), LifecyclePeerError> {
            self.erasure
        }
    }

    #[async_trait]
    impl ManifestoLifecycleClient for StubPeer {
        async fn assess_responsibilities(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
            self.items.clone()
        }
        async fn list_pending_transfers(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
            Ok(Vec::new())
        }
        async fn cancel_pending_transfer(
            &self,
            _: Uuid,
            _: &str,
            _: Uuid,
            _: Uuid,
        ) -> Result<(), LifecyclePeerError> {
            self.cancel
        }
        async fn apply_account_erasure(&self, _: Uuid, _: &str) -> Result<(), LifecyclePeerError> {
            self.erasure
        }
    }

    fn blocking_item(scope: TransferScope) -> ResponsibilityItem {
        ResponsibilityItem {
            scope,
            resource_id: Uuid::new_v4(),
            resource_name: "Core".into(),
            organization_id: None,
            archived: false,
            blocking: true,
            required_responsibility: "owner".into(),
            coverage: iam_domain::port::account_lifecycle::ResponsibilityCoverage {
                covered_by_other_admin: false,
                covered_by_org_inheritance: false,
                requires_direct_project_transfer: true,
            },
            allowed_actions: vec!["nominate_successor".into(), "archive".into()],
            eligible_successors: Vec::new(),
            pending_transfer: None,
        }
    }

    #[tokio::test]
    async fn suspend_and_deletion_fail_closed_when_peer_unavailable_or_blocking() {
        let store = Arc::new(MockStore::active());
        let uc = AccountLifecycleUseCase::new(
            store.clone(),
            Arc::new(StubPeer {
                items: Err(LifecyclePeerError::Unavailable),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            Arc::new(StubPeer {
                items: Ok(Vec::new()),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            "https://oodhive.test/iam".into(),
            30,
        );
        assert!(matches!(
            uc.suspend(Uuid::new_v4(), "https://oodhive.test/iam").await,
            Err(AccountLifecycleError::ResponsibilityCheckUnavailable(_))
        ));
        assert_eq!(
            *store.status.lock().unwrap(),
            AccountLifecycleStatus::Active
        );

        let uc_blocking = AccountLifecycleUseCase::new(
            store.clone(),
            Arc::new(StubPeer {
                items: Ok(vec![blocking_item(TransferScope::Organization)]),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            Arc::new(StubPeer {
                items: Ok(Vec::new()),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            "https://oodhive.test/iam".into(),
            30,
        );
        assert!(matches!(
            uc_blocking
                .request_deletion(Uuid::new_v4(), "https://oodhive.test/iam", false)
                .await,
            Err(AccountLifecycleError::AcknowledgementRequired)
        ));
        assert!(matches!(
            uc_blocking
                .request_deletion(Uuid::new_v4(), "https://oodhive.test/iam", true)
                .await,
            Err(AccountLifecycleError::UnresolvedResponsibilities(_))
        ));
    }

    #[tokio::test]
    async fn erasure_sweep_defers_user_when_downstream_peer_fails_and_erases_when_both_succeed() {
        let uid = Uuid::new_v4();
        let store = Arc::new(MockStore::active());
        store.due.lock().unwrap().push(DueErasureAccount {
            user_id: uid,
            erasure_due_at: Utc::now(),
        });
        let uc_fail = AccountLifecycleUseCase::new(
            store.clone(),
            Arc::new(StubPeer {
                items: Ok(Vec::new()),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            Arc::new(StubPeer {
                items: Ok(Vec::new()),
                cancel: Err(LifecyclePeerError::TransferAlreadyEffective),
                erasure: Err(LifecyclePeerError::Unavailable),
            }),
            "https://oodhive.test/iam".into(),
            30,
        );
        let report = uc_fail.run_due_erasures(Utc::now()).await.unwrap();
        assert_eq!(report.deferred_users, vec![uid]);
        assert_eq!(report.erased_users, Vec::<Uuid>::new());
        assert!(matches!(
            uc_fail
                .cancel_pending_transfer(
                    "valid-token",
                    TransferScope::Project,
                    Uuid::new_v4(),
                    Uuid::new_v4()
                )
                .await,
            Err(AccountLifecycleError::TransferAlreadyEffective)
        ));

        let uc_ok = AccountLifecycleUseCase::new(
            store.clone(),
            Arc::new(StubPeer {
                items: Ok(Vec::new()),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            Arc::new(StubPeer {
                items: Ok(Vec::new()),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            "https://oodhive.test/iam".into(),
            30,
        );
        let report_ok = uc_ok.run_due_erasures(Utc::now()).await.unwrap();
        assert_eq!(report_ok.erased_users, vec![uid]);
    }

    #[tokio::test]
    async fn usecase_maps_store_errors_and_delegates_summary_and_followup_operations() {
        for (store_err, expected) in [
            (
                AccountLifecycleStoreError::NotFound,
                AccountLifecycleError::NotFound,
            ),
            (
                AccountLifecycleStoreError::InvalidState,
                AccountLifecycleError::InvalidState,
            ),
            (
                AccountLifecycleStoreError::InvalidCredentials,
                AccountLifecycleError::InvalidCredentials,
            ),
            (
                AccountLifecycleStoreError::InvalidFollowUpToken,
                AccountLifecycleError::InvalidFollowUpToken,
            ),
            (
                AccountLifecycleStoreError::Unavailable,
                AccountLifecycleError::Unavailable,
            ),
        ] {
            assert_eq!(
                std::mem::discriminant(&AccountLifecycleError::from(store_err)),
                std::mem::discriminant(&expected)
            );
        }
        let store = Arc::new(MockStore::active());
        let uc = AccountLifecycleUseCase::new(
            store,
            Arc::new(StubPeer {
                items: Ok(Vec::new()),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            Arc::new(StubPeer {
                items: Ok(Vec::new()),
                cancel: Ok(()),
                erasure: Ok(()),
            }),
            "https://oodhive.test/iam".into(),
            30,
        );
        let uid = Uuid::new_v4();
        let summary = uc.summary(uid).await.expect("summary");
        assert_eq!(summary.user_id, uid);
        uc.issue_challenge("user@example.test", LifecycleChallengePurpose::Reactivate)
            .await
            .expect("challenge");
        let react = uc
            .reactivate(LifecycleProof::Password {
                email: "user@example.test",
                password: "pw",
                totp_code: None,
            })
            .await
            .expect("reactivate");
        assert_eq!(react.status, AccountLifecycleStatus::Active);
        let auth = uc
            .authenticate_followup(LifecycleProof::Password {
                email: "user@example.test",
                password: "pw",
                totp_code: None,
            })
            .await
            .expect("auth");
        assert_eq!(auth.status, "pending_deletion");
        let st = uc.followup_status("valid-token").await.expect("status");
        assert!(st.transfers_complete);
        uc.cancel_pending_transfer(
            "valid-token",
            TransferScope::Organization,
            Uuid::new_v4(),
            Uuid::new_v4(),
        )
        .await
        .expect("cancel org transfer");
        let cancelled = uc.cancel_deletion("valid-token").await.expect("cancel del");
        assert_eq!(cancelled.status, AccountLifecycleStatus::Active);
        uc.close_followup("valid-token").await.expect("close");
    }
}
