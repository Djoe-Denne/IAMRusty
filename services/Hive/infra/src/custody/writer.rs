//! Short writer transactions. Provider calls are complete before taking these locks.
use super::{envelope::Record, Current, Policy, ProtectedStore};
use crate::repository::work_administration::lock_grant;
use hive_domain::port::{
    custody::{Fault, Phase, Scope},
    repository::directory_enrollment::EnrollmentError,
};
use rustycog::permission::PrincipalRef;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, QueryResult, Statement, TryGetable, Value,
};
use tenant_vault::{ScopedTenantTxn, TenantAuthority, VerifiedTenantCap};
use uuid::Uuid;

pub(super) type CustodyTxn = ScopedTenantTxn<Current>;

pub(super) fn storage<T>(_: T) -> Fault {
    Fault::Storage
}

pub(super) fn sql<const N: usize>(text: &str, values: [Value; N]) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, text, values)
}

pub(super) fn field<T: TryGetable>(row: &QueryResult, column: &str) -> Result<T, Fault> {
    row.try_get("", column).map_err(storage)
}

// Only the Hive organization catalogue is used for bootstrap. Its id is
// checked inside the scoped transaction so FORCE ROW LEVEL SECURITY roles
// (`hive_app` NOBYPASSRLS) can verify existence without bypassing RLS.
// This lookup grants neither a key nor a membership or recovery permission.
struct RegisteredOrganization(Uuid);

impl TenantAuthority for RegisteredOrganization {
    fn current_owner(&self) -> Option<Uuid> {
        (!self.0.is_nil()).then_some(self.0)
    }
}

async fn registered(
    db: &DatabaseConnection,
    org: Uuid,
) -> Result<ScopedTenantTxn<RegisteredOrganization>, Fault> {
    if org.is_nil() {
        return Err(Fault::Denied);
    }
    let tx = VerifiedTenantCap::verify(&RegisteredOrganization(org), org)
        .map_err(|_| Fault::Denied)?
        .begin(db)
        .await
        .map_err(storage)?;
    let row = match tx
        .transaction()
        .query_one_raw(sql(
            "SELECT id FROM organizations WHERE id=$1",
            [org.into()],
        ))
        .await
    {
        Ok(Some(row)) => row,
        Ok(None) => {
            let _ = tx.rollback().await;
            return Err(Fault::Denied);
        }
        Err(err) => {
            let _ = tx.rollback().await;
            return Err(storage(err));
        }
    };
    if row.try_get::<Uuid>("", "id").ok() != Some(org) {
        let _ = tx.rollback().await;
        return Err(Fault::Denied);
    }
    Ok(tx)
}

impl TenantAuthority for Current {
    fn current_owner(&self) -> Option<Uuid> {
        (self.generation > 0).then_some(self.organization)
    }
}

pub(super) enum Admission<'a> {
    Preflight(&'a DatabaseConnection),
    Fenced(&'a CustodyTxn),
}

impl<'a> From<&'a DatabaseConnection> for Admission<'a> {
    fn from(db: &'a DatabaseConnection) -> Self {
        Self::Preflight(db)
    }
}

impl<'a> From<&'a CustodyTxn> for Admission<'a> {
    fn from(tx: &'a CustodyTxn) -> Self {
        Self::Fenced(tx)
    }
}

/// A pending project version already occupies a slot: its owner can commit
/// before settlement reaches Hive. The authoritative check runs while holding
/// the same organization lock as settlement and snapshot capture.
pub(super) async fn admit_records<'a>(
    source: impl Into<Admission<'a>>,
    organization: Uuid,
    additional: usize,
) -> Result<(), Fault> {
    let remaining = super::maintenance::MAX_SNAPSHOT
        .checked_sub(additional)
        .ok_or(Fault::Limit)?;
    let statement = sql(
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
    );
    let row = match source.into() {
        Admission::Preflight(db) => {
            let tx = registered(db, organization).await?;
            let row = tx
                .transaction()
                .query_one_raw(statement)
                .await
                .map_err(storage)?;
            tx.commit().await.map_err(storage)?;
            row
        }
        Admission::Fenced(tx) => {
            if tx.organization() != organization {
                return Err(Fault::Denied);
            }
            tx.transaction()
                .query_one_raw(statement)
                .await
                .map_err(storage)?
        }
    };
    row.ok_or(Fault::Limit)?;
    Ok(())
}

impl Current {
    pub(super) async fn scoped(&self, db: &DatabaseConnection) -> Result<CustodyTxn, Fault> {
        VerifiedTenantCap::verify(self, self.organization)
            .map_err(|_| Fault::Integrity)?
            .begin(db)
            .await
            .map_err(storage)
    }

    fn from_row(
        scope: &ScopedTenantTxn<RegisteredOrganization>,
        row: &QueryResult,
    ) -> Result<Self, Fault> {
        let mut policy: Policy = serde_json::from_value(field(row, "policy")?).map_err(storage)?;
        let choice: String = field(row, "choice")?;
        let organization: Uuid = field(row, "organization_id")?;
        let generation: i64 = field(row, "generation")?;
        if organization != scope.organization()
            || generation <= 0
            || policy.mode.label() != choice
            || policy.active.is_none() != (policy.phase == Phase::SetupRequired)
        {
            return Err(Fault::Integrity);
        }
        if let Some(key) = &mut policy.active {
            key.registered_owner = scope.organization();
        }
        Ok(Self {
            organization,
            generation,
            policy,
        })
    }

    pub async fn persist(
        &self,
        scope: &CustodyTxn,
        actor: Option<&PrincipalRef>,
        operation: &str,
        outcome: &str,
        verified: bool,
    ) -> Result<(), Fault> {
        if scope.organization() != self.organization
            || self
                .policy
                .active
                .as_ref()
                .is_some_and(|key| key.registered_owner != self.organization)
        {
            return Err(Fault::Denied);
        }
        let tx = scope.transaction();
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
        let tx = registered(&self.db, org).await?;
        let row = tx
            .transaction()
            .query_one_raw(sql(
                "SELECT c.organization_id,c.generation,c.policy,i.choice FROM hive_custody c
             JOIN hive_creation_intents i USING(organization_id) WHERE c.organization_id=$1",
                [org.into()],
            ))
            .await
            .map_err(storage)?
            .ok_or(Fault::Denied)?;
        let state = Current::from_row(&tx, &row)?;
        tx.commit().await.map_err(storage)?;
        Ok(state)
    }

    pub(super) async fn fence(
        &self,
        state: &Current,
        actor: Option<&PrincipalRef>,
    ) -> Result<CustodyTxn, Fault> {
        let scope = state.scoped(&self.db).await?;
        let tx = scope.transaction();
        tx.execute_unprepared(
            "SET LOCAL lock_timeout='2000ms'; SET LOCAL statement_timeout='3000ms'",
        )
        .await
        .map_err(storage)?;
        if let Some(principal) = actor {
            lock_grant(tx, scope.organization(), principal)
                .await
                .map_err(|error| match error {
                    EnrollmentError::Denied => Fault::Denied,
                    EnrollmentError::Conflict => Fault::Conflict,
                    EnrollmentError::Unavailable => Fault::Storage,
                })?;
        }
        let locked = tx
            .query_one_raw(sql(
                "SELECT organization_id,generation FROM hive_custody
                 WHERE organization_id=$1 AND generation=$2 FOR UPDATE",
                [scope.organization().into(), state.generation.into()],
            ))
            .await
            .map_err(storage)?
            .ok_or(Fault::Conflict)?;
        if field::<Uuid>(&locked, "organization_id")? != scope.organization()
            || field::<i64>(&locked, "generation")? != state.generation
        {
            return Err(Fault::Conflict);
        }
        Ok(scope)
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
        tx.transaction()
            .query_one_raw(sql(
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
            if !record.scope.purpose.project_material() {
                return Err(Fault::Denied);
            }
            record.require_identity(
                Scope {
                    purpose: record.scope.purpose,
                    ..project
                },
                record.id,
            )?;
            record.insert(&tx).await?;
        }
        tx.commit().await.map_err(storage)
    }

    pub(super) async fn find(&self, scope: Scope, id: Uuid) -> Result<Record, Fault> {
        let tx = registered(&self.db, scope.organization).await?;
        let row = tx
            .transaction()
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
        let record = Record::from_row(&tx, &row)?;
        record.require_identity(scope, id)?;
        tx.commit().await.map_err(storage)?;
        Ok(record)
    }

    pub(super) async fn purge_project_records(
        &self,
        tx: &CustodyTxn,
        project: Uuid,
        records: &[Uuid],
    ) -> Result<usize, Fault> {
        if records.is_empty() {
            return Ok(0);
        }
        let org = tx.organization();
        let record_ids: Vec<Uuid> = records.to_vec();
        let _ = tx
            .transaction()
            .execute_raw(sql(
                "DELETE FROM hive_protected_copies
                 WHERE organization_id=$1 AND object_id=$2 AND record_id = ANY($3)",
                [org.into(), project.into(), record_ids.clone().into()],
            ))
            .await
            .map_err(storage)?;
        let _ = tx
            .transaction()
            .execute_raw(sql(
                "DELETE FROM hive_project_preparations
                 WHERE organization_id=$1 AND object_id=$2 AND record_id = ANY($3)",
                [org.into(), project.into(), record_ids.clone().into()],
            ))
            .await
            .map_err(storage)?;
        let res = tx
            .transaction()
            .execute_raw(sql(
                "DELETE FROM hive_protected_records
                 WHERE organization_id=$1 AND object_id=$2 AND record_id = ANY($3)
                   AND purpose <> 'project' AND purpose <> 'backup_manifest'",
                [org.into(), project.into(), record_ids.into()],
            ))
            .await
            .map_err(storage)?;
        Ok(usize::try_from(res.rows_affected()).unwrap_or(0))
    }
}

fn purpose(scope: Scope) -> Result<Value, Fault> {
    let value = serde_json::to_value(scope.purpose).map_err(storage)?;
    Ok(value.as_str().ok_or(Fault::Integrity)?.to_owned().into())
}

impl Record {
    pub(super) fn require_identity(&self, scope: Scope, id: Uuid) -> Result<(), Fault> {
        if self.registered_owner != scope.organization
            || self.scope != scope
            || self.id != id
            || !scope.valid()
            || id.is_nil()
        {
            return Err(Fault::Denied);
        }
        Ok(())
    }

    pub fn from_row<A>(tx: &ScopedTenantTxn<A>, row: &QueryResult) -> Result<Self, Fault> {
        let organization: Uuid = field(row, "organization_id")?;
        if organization != tx.organization() {
            return Err(Fault::Denied);
        }
        let name: String = field(row, "purpose")?;
        Ok(Self {
            registered_owner: tx.organization(),
            scope: Scope {
                organization,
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

    pub async fn insert(self, tx: &CustodyTxn) -> Result<(), Fault> {
        if self.registered_owner != tx.organization()
            || self.scope.organization != tx.organization()
        {
            return Err(Fault::Denied);
        }
        let statement = if self.scope.purpose == hive_domain::port::custody::Purpose::Project {
            "INSERT INTO hive_project_preparations
             (organization_id,record_id,object_id,purpose,revision,reference,key_version,wrapped,nonce,ciphertext)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"
        } else {
            "INSERT INTO hive_protected_records
             (organization_id,record_id,object_id,purpose,revision,reference,key_version,wrapped,nonce,ciphertext)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"
        };
        tx.transaction()
            .execute_raw(sql(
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

#[cfg(test)]
mod registered_scope_tests {
    use super::registered;
    use sea_orm::{DbBackend, MockDatabase};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[tokio::test]
    async fn registered_sets_rls_scope_before_existence_check_and_rejects_missing_or_mismatch() {
        let org = Uuid::new_v4();
        let other = Uuid::new_v4();
        let nil_db = MockDatabase::new(DbBackend::Postgres).into_connection();
        assert!(registered(&nil_db, Uuid::nil()).await.is_err());

        let missing_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![BTreeMap::from([(
                    "tenant_scope".to_owned(),
                    sea_orm::Value::from(org.to_string()),
                )])],
                Vec::new(),
            ])
            .into_connection();
        assert!(registered(&missing_db, org).await.is_err());

        let mismatch_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![BTreeMap::from([(
                    "tenant_scope".to_owned(),
                    sea_orm::Value::from(org.to_string()),
                )])],
                vec![BTreeMap::from([(
                    "id".to_owned(),
                    sea_orm::Value::from(other),
                )])],
            ])
            .into_connection();
        assert!(registered(&mismatch_db, org).await.is_err());

        let ok_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![BTreeMap::from([(
                    "tenant_scope".to_owned(),
                    sea_orm::Value::from(org.to_string()),
                )])],
                vec![BTreeMap::from([(
                    "id".to_owned(),
                    sea_orm::Value::from(org),
                )])],
            ])
            .into_connection();
        let scoped = registered(&ok_db, org)
            .await
            .expect("scoped registered org");
        assert_eq!(scoped.organization(), org);
        scoped.rollback().await.unwrap();
    }
}
