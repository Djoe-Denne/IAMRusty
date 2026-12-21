//! Short writer transactions. Provider calls are complete before taking these locks.
use super::{envelope::Record, Current, Policy, ProtectedStore};
use crate::repository::work_administration::lock_grant;
use hive_domain::port::{
    custody::{Fault, Phase, Scope},
    repository::directory_enrollment::EnrollmentError,
};
use rustycog::permission::PrincipalRef;
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, DbBackend, QueryResult, Statement, TransactionTrait,
    TryGetable, Value,
};
use uuid::Uuid;

pub(super) fn storage<T>(_: T) -> Fault {
    Fault::Storage
}

pub(super) fn sql<const N: usize>(text: &str, values: [Value; N]) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, text, values)
}

pub(super) fn field<T: TryGetable>(row: &QueryResult, column: &str) -> Result<T, Fault> {
    row.try_get("", column).map_err(storage)
}

/// A pending project version already occupies a slot: its owner can commit
/// before settlement reaches Hive. The authoritative check runs while holding
/// the same organization lock as settlement and snapshot capture.
pub(super) async fn admit_records(
    db: &impl ConnectionTrait,
    organization: Uuid,
    additional: usize,
) -> Result<(), Fault> {
    let remaining = super::maintenance::MAX_SNAPSHOT
        .checked_sub(additional)
        .ok_or(Fault::Limit)?;
    db.query_one_raw(sql(
        "SELECT 1 WHERE NOT EXISTS (
           SELECT 1 FROM (
             SELECT 1 FROM hive_protected_records WHERE organization_id=$1
             UNION ALL
             SELECT 1 FROM hive_project_preparations WHERE organization_id=$1
           ) inventory OFFSET $2 LIMIT 1
         )",
        [
            organization.into(),
            i64::try_from(remaining).map_err(storage)?.into(),
        ],
    ))
    .await
    .map_err(storage)?
    .ok_or(Fault::Limit)?;
    Ok(())
}

impl Current {
    pub fn from_row(org: Uuid, row: &QueryResult) -> Result<Self, Fault> {
        let policy: Policy = serde_json::from_value(field(row, "policy")?).map_err(storage)?;
        let choice: String = field(row, "choice")?;
        if policy.mode.label() != choice
            || policy.active.is_none() != (policy.phase == Phase::SetupRequired)
        {
            return Err(Fault::Integrity);
        }
        Ok(Self {
            organization: org,
            generation: field(row, "generation")?,
            policy,
        })
    }

    pub async fn persist(
        &self,
        tx: &DatabaseTransaction,
        actor: Option<&PrincipalRef>,
        operation: &str,
        outcome: &str,
        verified: bool,
    ) -> Result<(), Fault> {
        let changed = tx
            .execute_raw(sql(
                "UPDATE hive_custody SET generation=generation+1, policy=$3, last_outcome=$4,
             verified_at=CASE WHEN $5 THEN clock_timestamp() ELSE verified_at END
             WHERE organization_id=$1 AND generation=$2",
                [
                    self.organization.into(),
                    self.generation.into(),
                    serde_json::to_value(&self.policy).map_err(storage)?.into(),
                    outcome.to_owned().into(),
                    verified.into(),
                ],
            ))
            .await
            .map_err(storage)?;
        if changed.rows_affected() != 1 {
            return Err(Fault::Conflict);
        }
        let active = self.policy.active.as_ref();
        tx.execute_raw(sql(
            "INSERT INTO hive_custody_audit
             (organization_id,actor_issuer,actor_id,operation,outcome,reference,key_version)
             VALUES ($1,$2,$3,$4,$5,$6,$7)",
            [
                self.organization.into(),
                actor.map(|p| p.issuer.clone()).into(),
                actor.map(|p| p.subject).into(),
                operation.to_owned().into(),
                outcome.to_owned().into(),
                active.map(|key| key.reference).into(),
                active.map(|key| key.version).into(),
            ],
        ))
        .await
        .map_err(storage)?;
        Ok(())
    }
}

impl ProtectedStore {
    pub(super) async fn current(&self, org: Uuid) -> Result<Current, Fault> {
        let row = self
            .db
            .query_one_raw(sql(
                "SELECT c.generation,c.policy,i.choice FROM hive_custody c
             JOIN hive_creation_intents i USING(organization_id) WHERE c.organization_id=$1",
                [org.into()],
            ))
            .await
            .map_err(storage)?
            .ok_or(Fault::Denied)?;
        Current::from_row(org, &row)
    }

    pub(super) async fn fence(
        &self,
        state: &Current,
        actor: Option<&PrincipalRef>,
    ) -> Result<DatabaseTransaction, Fault> {
        let tx = self.db.begin().await.map_err(storage)?;
        tx.execute_unprepared(
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED;
             SET LOCAL lock_timeout='2000ms'; SET LOCAL statement_timeout='3000ms'",
        )
        .await
        .map_err(storage)?;
        if let Some(principal) = actor {
            lock_grant(&tx, state.organization, principal)
                .await
                .map_err(|error| match error {
                    EnrollmentError::Denied => Fault::Denied,
                    EnrollmentError::Conflict => Fault::Conflict,
                    EnrollmentError::Unavailable => Fault::Storage,
                })?;
        }
        tx.query_one_raw(sql(
            "SELECT 1 FROM hive_custody WHERE organization_id=$1 AND generation=$2 FOR UPDATE",
            [state.organization.into(), state.generation.into()],
        ))
        .await
        .map_err(storage)?
        .ok_or(Fault::Conflict)?;
        Ok(tx)
    }

    pub(super) async fn publish_materials(
        &self,
        state: &Current,
        project: Scope,
        records: Vec<Record>,
    ) -> Result<(), Fault> {
        // All provider calls finished outside the transaction. Recheck the
        // generation, latest published parent and available snapshot capacity.
        let tx = self.fence(state, None).await?;
        admit_records(&tx, project.organization, records.len()).await?;
        tx.query_one_raw(sql(
            "SELECT 1 WHERE (SELECT max(revision) FROM hive_protected_records
                WHERE organization_id=$1 AND object_id=$2 AND purpose='project')=$3",
            [
                project.organization.into(),
                project.object.into(),
                project.revision.into(),
            ],
        ))
        .await
        .map_err(storage)?
        .ok_or(Fault::Conflict)?;
        for record in records {
            record.insert(&tx).await?;
        }
        tx.commit().await.map_err(storage)
    }

    pub(super) async fn find(&self, scope: Scope, id: Uuid) -> Result<Record, Fault> {
        let row = self
            .db
            .query_one_raw(sql(
                "SELECT * FROM hive_protected_records WHERE organization_id=$1 AND record_id=$2
             AND object_id=$3 AND revision=$4 AND purpose=$5",
                [
                    scope.organization.into(),
                    id.into(),
                    scope.object.into(),
                    scope.revision.into(),
                    purpose(scope)?,
                ],
            ))
            .await
            .map_err(storage)?
            .ok_or(Fault::Denied)?;
        Record::from_row(&row)
    }
}

fn purpose(scope: Scope) -> Result<Value, Fault> {
    let value = serde_json::to_value(scope.purpose).map_err(storage)?;
    Ok(value.as_str().ok_or(Fault::Integrity)?.to_owned().into())
}

impl Record {
    pub fn from_row(row: &QueryResult) -> Result<Self, Fault> {
        let name: String = field(row, "purpose")?;
        Ok(Self {
            scope: Scope {
                organization: field(row, "organization_id")?,
                object: field(row, "object_id")?,
                purpose: serde_json::from_value(serde_json::Value::String(name))
                    .map_err(storage)?,
                revision: field(row, "revision")?,
            },
            id: field(row, "record_id")?,
            reference: field(row, "reference")?,
            version: field(row, "key_version")?,
            wrapped: field(row, "wrapped")?,
            nonce: field(row, "nonce")?,
            ciphertext: field(row, "ciphertext")?,
        })
    }

    pub async fn insert(self, tx: &DatabaseTransaction) -> Result<(), Fault> {
        let statement = if self.scope.purpose == hive_domain::port::custody::Purpose::Project {
            "INSERT INTO hive_project_preparations
             (organization_id,record_id,object_id,purpose,revision,reference,key_version,wrapped,nonce,ciphertext)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"
        } else {
            "INSERT INTO hive_protected_records
             (organization_id,record_id,object_id,purpose,revision,reference,key_version,wrapped,nonce,ciphertext)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"
        };
        tx.execute_raw(sql(
            statement,
            [
                self.scope.organization.into(),
                self.id.into(),
                self.scope.object.into(),
                purpose(self.scope)?,
                self.scope.revision.into(),
                self.reference.into(),
                self.version.into(),
                self.wrapped.into(),
                self.nonce.into(),
                self.ciphertext.into(),
            ],
        ))
        .await
        .map_err(storage)?;
        Ok(())
    }
}
