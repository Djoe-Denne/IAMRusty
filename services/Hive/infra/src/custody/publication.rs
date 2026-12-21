//! Only the authenticated project writer can settle a preparation. Settlement
//! records an existing write decision and never unwraps or discloses a payload.
use super::writer::{field, sql, storage, CustodyTxn};
use hive_domain::port::custody::{Fault, Purpose, Scope};
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait, DatabaseConnection, Value};
use tenant_vault::{ScopedTenantTxn, TenantAuthority, VerifiedTenantCap};
use uuid::Uuid;

pub(super) fn validate(scope: Scope, actor: &PrincipalRef, record: Uuid) -> Result<(), Fault> {
    if scope.purpose != Purpose::Project
        || !scope.valid()
        || record.is_nil()
        || actor.subject.is_nil()
        || actor.issuer.len() > 256
        || actor.validate().is_err()
    {
        return Err(Fault::Denied);
    }
    Ok(())
}

fn identity(scope: Scope, actor: &PrincipalRef, id: Uuid) -> [Value; 6] {
    [
        id.into(),
        scope.organization.into(),
        scope.object.into(),
        scope.revision.into(),
        actor.issuer.clone().into(),
        actor.subject.into(),
    ]
}

// Manifesto's admitted writer supplies an issuer-qualified transaction receipt.
// Cancellation can predate preparation, so it must not require a ready key.
struct Settlement<'a> {
    scope: Scope,
    actor: &'a PrincipalRef,
    record: Uuid,
}

impl TenantAuthority for Settlement<'_> {
    fn current_owner(&self) -> Option<Uuid> {
        validate(self.scope, self.actor, self.record)
            .ok()
            .map(|()| self.scope.organization)
    }
}

pub(super) async fn reserve(
    tx: &CustodyTxn,
    scope: Scope,
    actor: &PrincipalRef,
    id: Uuid,
) -> Result<(), Fault> {
    if scope.organization != tx.organization() {
        return Err(Fault::Denied);
    }
    let inserted = tx
        .transaction()
        .execute_raw(sql(
            "INSERT INTO hive_project_publications
         (record_id,organization_id,project_id,revision,actor_issuer,actor_subject)
         VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
            identity(scope, actor, id),
        ))
        .await
        .map_err(storage)?;
    if inserted.rows_affected() != 1 {
        return Err(Fault::Conflict);
    }
    Ok(())
}

pub(super) async fn settle(
    db: &DatabaseConnection,
    scope: Scope,
    actor: &PrincipalRef,
    id: Uuid,
    committed: bool,
) -> Result<(), Fault> {
    let receipt = Settlement {
        scope,
        actor,
        record: id,
    };
    let scoped = VerifiedTenantCap::verify(&receipt, scope.organization)
        .map_err(|_| Fault::Denied)?
        .begin(db)
        .await
        .map_err(storage)?;
    let tx = scoped.transaction();
    // Same lock order as prepare and snapshot capture. A cancellation may
    // arrive before a timed-out prepare has acquired the custody lock.
    let owner = tx
        .query_one_raw(sql(
            "SELECT organization_id FROM hive_custody WHERE organization_id=$1 FOR UPDATE",
            [scoped.organization().into()],
        ))
        .await
        .map_err(storage)?;
    if let Some(row) = owner {
        if field::<Uuid>(&row, "organization_id")? != scoped.organization() {
            return Err(Fault::Denied);
        }
    } else if committed {
        return Err(Fault::Conflict);
    }
    if !committed {
        tx.execute_raw(sql(
            "INSERT INTO hive_project_publications
             (record_id,organization_id,project_id,revision,actor_issuer,actor_subject,committed)
             VALUES ($1,$2,$3,$4,$5,$6,false) ON CONFLICT DO NOTHING",
            identity(scope, actor, id),
        ))
        .await
        .map_err(storage)?;
    }
    let row = tx
        .query_one_raw(sql(
            "SELECT committed FROM hive_project_publications WHERE record_id=$1
         AND organization_id=$2 AND project_id=$3 AND revision=$4
         AND actor_issuer=$5 AND actor_subject=$6 FOR UPDATE",
            identity(scope, actor, id),
        ))
        .await
        .map_err(storage)?
        .ok_or(Fault::Conflict)?;
    match field::<Option<bool>>(&row, "committed")? {
        Some(previous) if previous != committed => return Err(Fault::Conflict),
        Some(_) => (),
        None => finish(&scoped, &receipt, committed).await?,
    }
    scoped.commit().await.map_err(storage)
}

async fn finish(
    scoped: &ScopedTenantTxn<Settlement<'_>>,
    receipt: &Settlement<'_>,
    committed: bool,
) -> Result<(), Fault> {
    let scope = receipt.scope;
    let id = receipt.record;
    if scope.organization != scoped.organization() {
        return Err(Fault::Denied);
    }
    let tx = scoped.transaction();
    let statement = if committed {
        "WITH prepared AS (
            DELETE FROM hive_project_preparations WHERE organization_id=$1 AND record_id=$2
              AND object_id=$3 AND revision=$4 AND purpose='project' RETURNING *
         ) INSERT INTO hive_protected_records SELECT * FROM prepared ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM hive_project_preparations WHERE organization_id=$1 AND record_id=$2
           AND object_id=$3 AND revision=$4 AND purpose='project'"
    };
    let moved = tx
        .execute_raw(sql(
            statement,
            [
                scope.organization.into(),
                id.into(),
                scope.object.into(),
                scope.revision.into(),
            ],
        ))
        .await
        .map_err(storage)?;
    if moved.rows_affected() != 1 {
        return Err(Fault::Conflict);
    }
    let result = tx
        .execute_raw(sql(
            "UPDATE hive_project_publications SET committed=$2
             WHERE record_id=$1 AND committed IS NULL AND organization_id=$3
             AND project_id=$4 AND revision=$5 AND actor_issuer=$6 AND actor_subject=$7",
            [
                id.into(),
                committed.into(),
                scope.organization.into(),
                scope.object.into(),
                scope.revision.into(),
                receipt.actor.issuer.clone().into(),
                receipt.actor.subject.into(),
            ],
        ))
        .await
        .map_err(storage)?;
    if result.rows_affected() != 1 {
        return Err(Fault::Conflict);
    }
    Ok(())
}
