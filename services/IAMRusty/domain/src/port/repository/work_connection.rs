//! Single-writer organization sign-in administration. Inputs come from the
//! verified operator catalogue and a fresh organization administration check.

use std::collections::BTreeMap;

use async_trait::async_trait;
use uuid::Uuid;

use crate::entity::work_connection::{
    view::{ConnectionDetail, ConnectionSummary},
    Administration, ApprovedSlot, Operation, Receipt, Refusal, Registration,
};

/// The caller cannot supply Test evidence, a deadline or a rollback snapshot.
#[derive(Clone, Copy)]
pub enum Mutation<'a> {
    Create {
        label: &'a str,
    },
    Draft {
        label: &'a str,
        configuration_version: u64,
    },
    Test {
        revision: u64,
    },
    Finish {
        test_id: Uuid,
    },
    Enable {
        revision: u64,
    },
    Suspend,
    Revoke,
    Rollback {
        revision: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WriteError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("work connection writer unavailable")]
    Unavailable,
}

#[async_trait]
pub trait WorkConnectionRepository: Send + Sync {
    /// Current heads for approved connection IDs in the administrator's organization.
    async fn list(
        &self,
        authorization: Administration<'_>,
        approved: &BTreeMap<Uuid, Registration>,
    ) -> Result<Vec<ConnectionSummary>, WriteError>;

    async fn get(
        &self,
        authorization: Administration<'_>,
        registration: Registration,
    ) -> Result<Option<ConnectionDetail>, WriteError>;

    /// Resolve the operation on the writer before the actor-bound receipt read.
    async fn connection_for_operation(
        &self,
        authorization: Administration<'_>,
        operation_id: Uuid,
    ) -> Result<Option<Uuid>, WriteError>;

    /// Commit the decision, history, reservations and receipt together.
    /// A replay returns the original receipt without another transition.
    async fn apply(
        &self,
        slot: ApprovedSlot<'_>,
        authorization: Administration<'_>,
        operation: Operation,
        mutation: Mutation<'_>,
    ) -> Result<Receipt, WriteError>;

    /// Recover an uncertain outcome on the writer, scoped to the original
    /// registration and actor. Absence is distinct from a failed read.
    async fn receipt(
        &self,
        registration: Registration,
        authorization: Administration<'_>,
        operation_id: Uuid,
    ) -> Result<Option<Receipt>, WriteError>;
}
