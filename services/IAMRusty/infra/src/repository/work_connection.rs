//! The administrative writer never performs network authorization or a
//! provider exchange. All evidence, time and history reads follow the locks.

mod admission;
mod browser_test;
mod enrollment;
mod entry_reference;
mod history;
mod reads;

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use iam_domain::{
    entity::work_connection::{
        view::{ConnectionDetail, ConnectionSummary},
        Administration, ApprovedSlot, Change, Operation, Policy, Receipt, Refusal, Registration,
        TestOutcome, TestReport, WriterSnapshot, MAX_TEST_SECONDS,
    },
    port::repository::work_connection::{
        Mutation, VisibleWorkConnection, WorkConnectionRepository, WriteError,
    },
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use history::Lookup;

const CONNECTION_LOCK: &str = "iam.work.connection";

pub struct SeaOrmWorkConnectionRepository {
    writer: Arc<DatabaseConnection>,
}

fn storage(_: DbErr) -> WriteError {
    WriteError::Unavailable
}

fn number(value: u64) -> Result<i64, WriteError> {
    i64::try_from(value).map_err(|_| Refusal::Exhausted.into())
}

async fn lock_scope(
    tx: &DatabaseTransaction,
    namespace: &str,
    resource: Uuid,
) -> Result<(), WriteError> {
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2::uuid::text))",
        [namespace.into(), resource.into()],
    ))
    .await
    .map_err(storage)?;
    Ok(())
}

pub(super) async fn bounded_work_transaction(
    writer: &DatabaseConnection,
) -> Result<DatabaseTransaction, DbErr> {
    let tx = writer.begin().await?;
    tx.execute_unprepared(
        "SET TRANSACTION ISOLATION LEVEL READ COMMITTED;
         SET LOCAL lock_timeout = '2000ms'; SET LOCAL statement_timeout = '2500ms'",
    )
    .await?;
    Ok(tx)
}

impl SeaOrmWorkConnectionRepository {
    #[must_use]
    pub const fn new(writer: Arc<DatabaseConnection>) -> Self {
        Self { writer }
    }

    async fn writer_transaction(&self) -> Result<DatabaseTransaction, WriteError> {
        bounded_work_transaction(&self.writer)
            .await
            .map_err(storage)
    }

    async fn administration_transaction(
        &self,
        organization: Uuid,
    ) -> Result<DatabaseTransaction, WriteError> {
        let tx = self.writer_transaction().await?;
        enrollment::require_open(&tx, organization).await?;
        Ok(tx)
    }

    // Lock order: organization enrollment, operation, registration (including
    // absent rows), then connection. Separate statements give fresh reads.
    async fn lock(
        &self,
        registration: Registration,
        operation: Uuid,
    ) -> Result<(DatabaseTransaction, bool), WriteError> {
        let tx = self
            .administration_transaction(registration.organization_id)
            .await?;
        for (namespace, id) in [
            ("iam.work.operation", operation),
            ("iam.work.registration", registration.registration_id),
            (CONNECTION_LOCK, registration.connection_id),
        ] {
            lock_scope(&tx, namespace, id).await?;
        }
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT (organization_id=$2 AND registration_id=$3 AND authority_id=$4
                     AND authority_hash=$5 AND issuer_hash=$6 AND slug_hash=$7) AS matches
                 FROM iam_work_connections WHERE connection_id=$1 FOR UPDATE",
                reservation_values(registration),
            ))
            .await
            .map_err(storage)?;
        let Some(row) = row else {
            return Ok((tx, false));
        };
        if !row.try_get::<bool>("", "matches").map_err(storage)? {
            return Err(Refusal::WrongRegistration.into());
        }
        Ok((tx, true))
    }
}

fn reservation_values(registration: Registration) -> [sea_orm::Value; 7] {
    [
        registration.connection_id.into(),
        registration.organization_id.into(),
        registration.registration_id.into(),
        registration.authority_id.into(),
        registration.authority_fingerprint.to_vec().into(),
        registration.issuer_fingerprint.to_vec().into(),
        registration.slug_fingerprint.to_vec().into(),
    ]
}

async fn reserve(tx: &DatabaseTransaction, registration: Registration) -> Result<(), WriteError> {
    let result = tx
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iam_work_connections
             (connection_id,organization_id,registration_id,authority_id,
              authority_hash,issuer_hash,slug_hash)
             VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
            reservation_values(registration),
        ))
        .await
        .map_err(storage)?;
    if result.rows_affected() != 1 {
        return Err(Refusal::WrongRegistration.into());
    }
    Ok(())
}

async fn writer_time(tx: &DatabaseTransaction) -> Result<i64, WriteError> {
    tx.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS seconds",
    ))
    .await
    .map_err(storage)?
    .ok_or(WriteError::Unavailable)?
    .try_get("", "seconds")
    .map_err(storage)
}

async fn test_result(
    tx: &DatabaseTransaction,
    view: &WriterSnapshot<'_>,
    test_id: Uuid,
) -> Result<TestReport, WriteError> {
    let binding = view.test_binding(test_id)?;
    let version = view.current.ok_or(Refusal::InvalidTest)?.version();
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT r.passed FROM iam_work_connection_test_results r
             JOIN iam_work_connection_history h USING (test_id)
             WHERE test_id=$1 AND h.connection_id=$2 AND h.version=$3",
            [
                test_id.into(),
                view.slot.registration.connection_id.into(),
                number(version)?.into(),
            ],
        ))
        .await
        .map_err(storage)?
        .ok_or(Refusal::InvalidTest)?;
    let outcome = if row.try_get::<bool>("", "passed").map_err(storage)? {
        TestOutcome::Passed
    } else {
        TestOutcome::Failed
    };
    Ok(TestReport { binding, outcome })
}

async fn decide(
    tx: &DatabaseTransaction,
    view: &WriterSnapshot<'_>,
    operation: Operation,
    mutation: Mutation<'_>,
) -> Result<Receipt, WriteError> {
    let report;
    let source;
    // Let the domain resolve replays and stale CAS before requiring evidence
    // which a previous commit may already have consumed or superseded.
    let needs_input =
        view.receipt.is_none() && operation.expected_version == view.current.map(Policy::version);
    let change = match mutation {
        Mutation::Create { label } => Change::Create { label },
        Mutation::Draft {
            label,
            configuration_version,
        } => Change::Draft {
            label,
            configuration_version,
        },
        Mutation::Test { revision } => Change::Test {
            revision,
            test_id: Uuid::new_v4(),
            expires_at: view
                .now
                .checked_add(MAX_TEST_SECONDS)
                .ok_or(WriteError::Unavailable)?,
        },
        Mutation::Finish { test_id } => {
            report = if needs_input {
                Some(test_result(tx, view, test_id).await?)
            } else {
                None
            };
            Change::Finish {
                test_id,
                report: report.as_ref(),
            }
        }
        Mutation::Enable { revision } => Change::Enable { revision },
        Mutation::Suspend => Change::Suspend,
        Mutation::Revoke => Change::Revoke,
        Mutation::Rollback { revision } => {
            source = if needs_input {
                history::load(tx, view.slot.registration, Lookup::Activation(revision)).await?
            } else {
                None
            };
            Change::Rollback {
                revision,
                source: source.as_ref().and_then(|entry| entry.policy.active()),
            }
        }
    };
    let decision = view.decide(operation, change)?;
    if let Some(policy) = decision.write {
        if view.current.is_none() {
            reserve(tx, view.slot.registration).await?;
        }
        history::append(tx, &policy, &decision.receipt).await?;
    }
    Ok(decision.receipt)
}

#[async_trait]
impl WorkConnectionRepository for SeaOrmWorkConnectionRepository {
    async fn issue_entry_reference(
        &self,
        authorization: Administration<'_>,
        organization: Uuid,
        reference: Uuid,
        digest: [u8; 32],
        expires_at: i64,
    ) -> Result<bool, WriteError> {
        let actor = authorization.organization_actor(organization)?;
        self.create_reference(organization, reference, digest, expires_at, actor)
            .await
    }

    async fn revoke_entry_reference(
        &self,
        authorization: Administration<'_>,
        organization: Uuid,
        reference: Uuid,
    ) -> Result<(), WriteError> {
        let actor = authorization.organization_actor(organization)?;
        self.revoke_reference(organization, reference, actor).await
    }

    async fn organization_for_entry_reference(
        &self,
        digest: [u8; 32],
    ) -> Result<Option<Uuid>, WriteError> {
        self.resolve_reference(digest).await
    }

    async fn visible_entry_connections(
        &self,
        organization: Uuid,
        digest: [u8; 32],
        slots: &[ApprovedSlot<'_>],
    ) -> Result<Vec<VisibleWorkConnection>, WriteError> {
        self.entry_choices(organization, digest, slots).await
    }

    async fn list(
        &self,
        authorization: Administration<'_>,
        approved: &BTreeMap<Uuid, Registration>,
    ) -> Result<Vec<ConnectionSummary>, WriteError> {
        let organization = authorization.organization_id()?;
        let tx = self.administration_transaction(organization).await?;
        let result = reads::list(&tx, organization, authorization, approved).await?;
        tx.commit().await.map_err(storage)?;
        Ok(result)
    }

    async fn get(
        &self,
        authorization: Administration<'_>,
        registration: Registration,
    ) -> Result<Option<ConnectionDetail>, WriteError> {
        authorization.actor(registration)?;
        let tx = self
            .administration_transaction(registration.organization_id)
            .await?;
        let result = reads::get(&tx, registration).await?;
        tx.commit().await.map_err(storage)?;
        Ok(result)
    }

    async fn connection_for_operation(
        &self,
        authorization: Administration<'_>,
        operation_id: Uuid,
    ) -> Result<Option<Uuid>, WriteError> {
        let organization_id = authorization.organization_id()?;
        let tx = self.administration_transaction(organization_id).await?;
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT c.connection_id FROM iam_work_connection_history h
                 JOIN iam_work_connections c USING (connection_id)
                 WHERE c.organization_id=$1 AND h.operation_id=$2",
                [organization_id.into(), operation_id.into()],
            ))
            .await
            .map_err(storage)?;
        let result = row
            .map(|r| r.try_get("", "connection_id").map_err(storage))
            .transpose()?;
        tx.commit().await.map_err(storage)?;
        Ok(result)
    }

    async fn apply(
        &self,
        slot: ApprovedSlot<'_>,
        authorization: Administration<'_>,
        operation: Operation,
        mutation: Mutation<'_>,
    ) -> Result<Receipt, WriteError> {
        let registration = slot.registration;
        authorization.actor(registration)?;
        let (tx, reserved) = self.lock(registration, operation.id).await?;
        let current = history::load(&tx, registration, Lookup::Current).await?;
        if current.is_some() != reserved {
            return Err(WriteError::Unavailable);
        }
        let prior = history::load(&tx, registration, Lookup::Operation(operation.id)).await?;
        let view = WriterSnapshot {
            slot,
            authorization,
            now: writer_time(&tx).await?,
            current: current.as_ref().map(|entry| &entry.policy),
            receipt: prior.as_ref().map(|entry| &entry.receipt),
        };
        let receipt = decide(&tx, &view, operation, mutation).await?;
        tx.commit().await.map_err(storage)?;
        Ok(receipt)
    }

    async fn receipt(
        &self,
        registration: Registration,
        authorization: Administration<'_>,
        operation_id: Uuid,
    ) -> Result<Option<Receipt>, WriteError> {
        let actor = authorization.actor(registration)?;
        let (tx, reserved) = self.lock(registration, operation_id).await?;
        let record = history::load(&tx, registration, Lookup::ScopedReceipt(operation_id)).await?;
        let receipt = record.map(|entry| entry.receipt);
        if let Some(found) = receipt {
            if !reserved || found.audit.actor != actor {
                return Err(Refusal::Unauthorized.into());
            }
        }
        tx.commit().await.map_err(storage)?;
        Ok(receipt)
    }
}
