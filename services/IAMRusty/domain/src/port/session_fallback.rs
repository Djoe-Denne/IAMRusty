//! Completion contract for work admitted to the reserved writer lane.

use std::time::Instant;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustycog::http::{SessionLivenessError, SessionLivenessOutcome, SessionLivenessQuery};
use serde::Serialize;
use uuid::Uuid;

pub enum ReservedCompletion<T = SessionLivenessOutcome> {
    /// No SQL work was dispatched.
    NotDispatched,
    /// The database replied and the connection was confirmed ready for reuse.
    Drained(Result<T, SessionLivenessError>),
    /// No proof of completion. The HTTP lane must not return this permit.
    Unconfirmed,
}

impl<T> ReservedCompletion<T> {
    pub fn and_then<U>(
        self,
        decode: impl FnOnce(T) -> Result<U, SessionLivenessError>,
    ) -> ReservedCompletion<U> {
        match self {
            Self::NotDispatched => ReservedCompletion::NotDispatched,
            Self::Unconfirmed => ReservedCompletion::Unconfirmed,
            Self::Drained(result) => ReservedCompletion::Drained(result.and_then(decode)),
        }
    }
}

/// Minimal established session data returned only to an authenticated worker.
#[derive(Serialize)]
pub struct BrowserSessionView {
    pub issuer: String,
    pub user_id: Uuid,
    pub auth_epoch: u64,
    pub public_jwk: String,
    pub expires_at: DateTime<Utc>,
    pub idle_expires_at: DateTime<Utc>,
}

#[async_trait]
pub trait ReservedSessionChecker: Send + Sync {
    /// Run against the reserved writer and confirm terminal state by the
    /// absolute deadline. An ambiguous error must be `Unconfirmed`.
    async fn check_reserved(
        &self,
        query: &SessionLivenessQuery,
        deadline: Instant,
    ) -> ReservedCompletion;

    /// Fetch only a live session at the current account epoch, by reference digest.
    async fn lookup_browser_reserved(
        &self,
        _issuer: &str,
        _digest: &str,
        _deadline: Instant,
    ) -> ReservedCompletion<BrowserSessionView> {
        ReservedCompletion::NotDispatched
    }
}
