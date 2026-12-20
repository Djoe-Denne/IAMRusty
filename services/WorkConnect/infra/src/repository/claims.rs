//! Organization-serialized provisioning claims. No login proof or external call
//! participates in the transaction.

use async_trait::async_trait;
use sqlx::{postgres::PgRow, PgConnection, Row};
use uuid::Uuid;
use work_connect_domain::{
    port::repository::{Committed, ProvisioningRepository},
    provisioning::{
        claim, Admin, Authority, Binding, Claim, ConfigRevision, Coverage, Cut, DirectoryRevision,
        Epoch, Head, Input, Overlap, Position, Reason, Receipt, Scope, Selection, SourceKind,
    },
};

use super::{publication, Store};
use work_connect_domain::provisioning::scim;

#[async_trait]
impl ProvisioningRepository for Store {
    async fn scim(
        &self,
        authority: Authority,
        request: &scim::Request,
    ) -> Result<scim::Reply, scim::Problem> {
        publication::scim::execute(self, authority, request).await
    }

    async fn claim(&self, authority: Authority, request: &Claim) -> Result<Head, Reason> {
        let Authority::Administrator(admin) = authority else {
            return Err(Reason::Denied);
        };
        if admin != request.admin || request.scope.organization != admin.organization {
            return Err(Reason::Denied);
        }

        let mut tx = self.0.begin().await.map_err(unavailable)?;
        lock_organization(&mut tx, admin.organization).await?;
        lock_authority(&mut tx, admin).await?;
        let selection = selection(&mut tx, admin, request.scope.population).await?;
        let next = claim(&selection, *request)?;
        record_binding(&mut tx, &next.binding, admin).await?;
        advance_head(&mut tx, &next).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(next)
    }

    async fn stage(
        &self,
        authority: Authority,
        cut: &Cut,
        coverage: Coverage,
    ) -> Result<(), Reason> {
        publication::stage(self, authority, cut, coverage).await
    }

    async fn apply(&self, authority: Authority, input: &Input) -> Result<Committed, Reason> {
        publication::apply(self, authority, input).await
    }

    async fn drain_next(&self, authority: Authority) -> Result<Option<Receipt>, Reason> {
        publication::drain_next(self, authority).await
    }
}

pub(super) fn unavailable<T>(_: T) -> Reason {
    Reason::Unavailable
}

pub(super) fn counter(value: u64) -> Result<i64, Reason> {
    i64::try_from(value).map_err(|_| Reason::Unavailable)
}

pub(super) fn read_counter(row: &PgRow, column: &str) -> Result<u64, Reason> {
    let value: i64 = row.try_get(column).map_err(unavailable)?;
    u64::try_from(value).map_err(|_| Reason::Unavailable)
}

pub(super) async fn lock_organization(
    db: &mut PgConnection,
    organization: Uuid,
) -> Result<(), Reason> {
    sqlx::query(
        "INSERT INTO work_connect_provisioning_organizations (organization_id)
         VALUES ($1) ON CONFLICT DO NOTHING",
    )
    .bind(organization)
    .execute(&mut *db)
    .await
    .map_err(unavailable)?;
    // Read the winner's head in a subsequent statement, after acquiring this lock.
    sqlx::query(
        "SELECT organization_id FROM work_connect_provisioning_organizations
         WHERE organization_id = $1 FOR UPDATE",
    )
    .bind(organization)
    .fetch_one(db)
    .await
    .map_err(unavailable)?;
    Ok(())
}

async fn lock_authority(db: &mut PgConnection, admin: Admin) -> Result<(), Reason> {
    let current: Option<i64> = sqlx::query_scalar(
        "SELECT fence FROM work_connect_claim_authority
         WHERE organization_id = $1 AND principal = $2 FOR SHARE",
    )
    .bind(admin.organization)
    .bind(admin.principal.as_bytes())
    .fetch_optional(db)
    .await
    .map_err(unavailable)?;
    if current.and_then(|value| u64::try_from(value).ok()) != Some(admin.fence) {
        return Err(Reason::Denied);
    }
    Ok(())
}

const HEAD_QUERY: &str = "SELECT h.population_id, h.epoch, h.source_cursor, h.directory_revision,
            h.needs_cut, h.pending_gap, b.config_revision, b.source_id,
            b.source_kind, b.scope_fingerprint, b.enabled
     FROM work_connect_provisioning_heads h
     JOIN work_connect_provisioning_bindings b USING (organization_id, population_id, epoch)
     WHERE h.organization_id = ";

pub(super) async fn lock_head(
    db: &mut PgConnection,
    organization: Uuid,
) -> Result<Option<(Head, bool)>, Reason> {
    // Deliberately do not filter by the requested population: another name
    // cannot hide the existing owner. The head lock also fences publication.
    fetch_head(db, organization, true).await
}

pub(super) async fn observe_head(
    db: &mut PgConnection,
    organization: Uuid,
) -> Result<Option<Head>, Reason> {
    Ok(fetch_head(db, organization, false)
        .await?
        .map(|(head, _)| head))
}

async fn fetch_head(
    db: &mut PgConnection,
    organization: Uuid,
    locked: bool,
) -> Result<Option<(Head, bool)>, Reason> {
    let mut query = sqlx::QueryBuilder::new(HEAD_QUERY);
    query.push_bind(organization);
    if locked {
        query.push(" FOR UPDATE OF h");
    }
    let row = query
        .build()
        .fetch_optional(db)
        .await
        .map_err(unavailable)?;
    row.map(|row| {
        Ok((
            read_head(&row, organization)?,
            row.try_get("pending_gap").map_err(unavailable)?,
        ))
    })
    .transpose()
}

pub(super) async fn selection(
    db: &mut PgConnection,
    admin: Admin,
    population: Uuid,
) -> Result<Selection, Reason> {
    let mut facts = Selection {
        organization: admin.organization,
        config: ConfigRevision(0),
        current: None,
        administrator: Some(admin),
        overlap: Overlap::None,
        pending_gap: false,
    };
    if let Some((head, pending_gap)) = lock_head(db, admin.organization).await? {
        facts.config = head.binding.config;
        facts.pending_gap = pending_gap;
        if head.binding.scope.population == population {
            facts.current = Some(head);
        } else {
            facts.overlap = Overlap::Unproven;
        }
    }
    Ok(facts)
}

fn read_head(row: &PgRow, organization: Uuid) -> Result<Head, Reason> {
    let kind = match row.try_get::<&str, _>("source_kind").map_err(unavailable)? {
        "ldap" => SourceKind::Ldap,
        "ad" => SourceKind::Ad,
        "scim" => SourceKind::Scim,
        _ => return Err(Reason::Unavailable),
    };
    let fingerprint: &[u8] = row.try_get("scope_fingerprint").map_err(unavailable)?;
    Ok(Head {
        binding: Binding {
            scope: Scope {
                organization,
                population: row.try_get("population_id").map_err(unavailable)?,
                source: row.try_get("source_id").map_err(unavailable)?,
            },
            kind,
            fingerprint: fingerprint.try_into().map_err(|_| Reason::Unavailable)?,
            epoch: Epoch(read_counter(row, "epoch")?),
            config: ConfigRevision(read_counter(row, "config_revision")?),
            enabled: row.try_get("enabled").map_err(unavailable)?,
        },
        cursor: Position(read_counter(row, "source_cursor")?),
        revision: DirectoryRevision(read_counter(row, "directory_revision")?),
        needs_cut: row.try_get("needs_cut").map_err(unavailable)?,
    })
}

pub(super) async fn record_binding(
    db: &mut PgConnection,
    binding: &Binding,
    admin: Admin,
) -> Result<(), Reason> {
    let kind = match binding.kind {
        SourceKind::Ldap => "ldap",
        SourceKind::Ad => "ad",
        SourceKind::Scim => "scim",
    };
    // An intervening cutover must not let a retired source ID change key schemes
    // or treat a different scope as authoritative for its earlier population.
    let result = sqlx::query(
        "INSERT INTO work_connect_provisioning_bindings
            (organization_id, population_id, epoch, config_revision, source_id,
             source_kind, scope_fingerprint, enabled, reviewed_by, authority_fence)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10
         WHERE NOT EXISTS (
             SELECT 1 FROM work_connect_provisioning_bindings
             WHERE organization_id = $1 AND population_id = $2
                AND source_id = $5 AND (source_kind <> $6 OR scope_fingerprint <> $7)
         )",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(counter(binding.config.0)?)
    .bind(binding.scope.source)
    .bind(kind)
    .bind(binding.fingerprint.as_slice())
    .bind(binding.enabled)
    .bind(admin.principal.as_bytes())
    .bind(counter(admin.fence)?)
    .execute(db)
    .await
    .map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(Reason::Conflict);
    }
    Ok(())
}

pub(super) async fn advance_head(db: &mut PgConnection, head: &Head) -> Result<(), Reason> {
    let result = sqlx::query(
        "INSERT INTO work_connect_provisioning_heads AS old
             (organization_id, population_id, epoch, source_cursor, directory_revision, needs_cut)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (organization_id) DO UPDATE
         SET epoch = EXCLUDED.epoch, source_cursor = EXCLUDED.source_cursor,
             needs_cut = EXCLUDED.needs_cut
         WHERE old.population_id = EXCLUDED.population_id AND old.epoch = EXCLUDED.epoch - 1
           AND old.directory_revision = EXCLUDED.directory_revision AND NOT old.pending_gap",
    )
    .bind(head.binding.scope.organization)
    .bind(head.binding.scope.population)
    .bind(counter(head.binding.epoch.0)?)
    .bind(counter(head.cursor.0)?)
    .bind(counter(head.revision.0)?)
    .bind(head.needs_cut)
    .execute(db)
    .await
    .map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(Reason::Conflict);
    }
    Ok(())
}
