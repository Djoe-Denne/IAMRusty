//! Completion contract for work admitted to the reserved writer lane.

use std::time::Instant;

use async_trait::async_trait;
use rustycog::http::{SessionLivenessError, SessionLivenessOutcome, SessionLivenessQuery};

pub enum ReservedCompletion {
    /// No SQL work was dispatched.
    NotDispatched,
    /// The database replied and the connection was confirmed ready for reuse.
    Drained(Result<SessionLivenessOutcome, SessionLivenessError>),
    /// No proof of completion. The HTTP lane must not return this permit.
    Unconfirmed,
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
}
