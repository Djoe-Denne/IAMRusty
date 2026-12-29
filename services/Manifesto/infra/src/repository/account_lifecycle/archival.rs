//! Organization archive cascade and individual/eligible-bulk project unarchival SQL operations (`STORY-017`, `STORY-018`).

use chrono::{DateTime, Utc};
use manifesto_domain::port::repository::account_lifecycle::{
    ArchivedOrgProjectItem, BulkUnarchiveMode, BulkUnarchiveOutcome, ProjectLifecycleError,
    UnarchiveProjectOutcome,
};
use manifesto_events::{
    ManifestoDomainEvent, ProjectArchivedEvent, ProjectUnarchivedEvent, ProjectUnarchivedInput,
};
use rustycog::events::DomainEvent;
use rustycog::outbox::OutboxRecorder;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait as _};
use std::collections::BTreeSet;
use uuid::Uuid;

use crate::authorization::Change;

use super::{col, set_project_owner_rls, sql, unavailable};

async fn scope_org(txn: &DatabaseTransaction, org_id: Uuid) -> Result<(), ProjectLifecycleError> {
    tenant_vault::set_org_scope(txn, org_id)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)
}

async fn scope_project(
    txn: &DatabaseTransaction,
    project_id: Uuid,
) -> Result<(), ProjectLifecycleError> {
    tenant_vault::set_project_scope(txn, project_id)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)
}

pub(super) async fn archive_organization_projects(
    db: &DatabaseConnection,
    organization_id: Uuid,
    actor_user_id: Uuid,
    actor_issuer: &str,
) -> Result<Vec<Uuid>, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    scope_org(&txn, organization_id).await?;
    let rows = txn
        .query_all_raw(sql(
            "SELECT id, name, owner_type, owner_id, status, revision
             FROM projects
             WHERE owner_type = 'organization' AND owner_id = $1
             ORDER BY id ASC FOR UPDATE",
            [organization_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    let now = Utc::now();
    let mut disabled_ids = Vec::new();
    for row in rows {
        let project_id: Uuid = col(&row, "id")?;
        let status: String = col(&row, "status")?;
        // Preserve already independently archived projects (`STORY-018 E3`).
        if status == "archived" {
            continue;
        }
        let name: String = col(&row, "name")?;
        let owner_type: String = col(&row, "owner_type")?;
        let owner_id: Uuid = col(&row, "owner_id")?;
        let next_revision = col::<i64>(&row, "revision")?.saturating_add(1);
        set_project_owner_rls(&txn, project_id, &owner_type, owner_id).await?;
        let authz = Change::lifecycle(&txn, project_id, false)
            .await
            .map_err(|_| ProjectLifecycleError::Unavailable)?;
        txn.execute_raw(sql(
            "UPDATE projects
             SET status = 'archived', archive_reason = 'organization_archive',
                 archived_at = $2, archived_by_user_id = $3, archived_by_issuer = $4,
                 revision = $5, updated_at = $2
             WHERE id = $1",
            [
                project_id.into(),
                now.into(),
                actor_user_id.into(),
                actor_issuer.to_owned().into(),
                next_revision.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        // STORY-017 E5: clear pending project succession relays without revoking existing grants.
        txn.execute_raw(sql(
            "UPDATE project_succession_transfers
             SET status = 'cancelled', resolved_at = $2
             WHERE project_id = $1 AND status = 'pending'",
            [project_id.into(), now.into()],
        ))
        .await
        .map_err(unavailable)?;
        let event: Box<dyn DomainEvent> = ManifestoDomainEvent::ProjectArchived(
            ProjectArchivedEvent::new(project_id, name, owner_type, owner_id, actor_user_id, now)
                .with_lifecycle_revision(next_revision)
                .with_archive_reason("organization_archive"),
        )
        .into();
        authz
            .record(&txn, &OutboxRecorder::new(), &[event])
            .await
            .map_err(|_| ProjectLifecycleError::Unavailable)?;
        disabled_ids.push(project_id);
    }
    txn.commit().await.map_err(unavailable)?;
    Ok(disabled_ids)
}

pub(super) async fn list_archived_org_projects(
    db: &DatabaseConnection,
    organization_id: Uuid,
) -> Result<Vec<ArchivedOrgProjectItem>, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    scope_org(&txn, organization_id).await?;
    let rows = txn
        .query_all_raw(sql(
            "SELECT id, name, visibility, COALESCE(archive_reason, 'independent') AS archive_reason, archived_at
             FROM projects
             WHERE owner_type = 'organization' AND owner_id = $1 AND status = 'archived'
             ORDER BY archived_at DESC NULLS LAST, id ASC",
            [organization_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    txn.commit().await.map_err(unavailable)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let reason: String = col(&row, "archive_reason")?;
        out.push(ArchivedOrgProjectItem {
            project_id: col(&row, "id")?,
            project_name: col(&row, "name")?,
            visibility: col(&row, "visibility")?,
            eligible_for_bulk_reopen: reason == "organization_archive",
            archive_reason: reason,
            archived_at: col::<Option<DateTime<Utc>>>(&row, "archived_at")?,
        });
    }
    Ok(out)
}

pub(super) async fn project_unarchive_meta(
    db: &DatabaseConnection,
    project_id: Uuid,
) -> Result<Option<(String, Option<Uuid>, String)>, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    scope_project(&txn, project_id).await?;
    let Some(row) = txn
        .query_one_raw(sql(
            "SELECT status, owner_type, owner_id, visibility FROM projects WHERE id = $1",
            [project_id.into()],
        ))
        .await
        .map_err(unavailable)?
    else {
        txn.commit().await.map_err(unavailable)?;
        return Ok(None);
    };
    let status: String = col(&row, "status")?;
    let owner_type: String = col(&row, "owner_type")?;
    let owner_id: Uuid = col(&row, "owner_id")?;
    let visibility: String = col(&row, "visibility")?;
    txn.commit().await.map_err(unavailable)?;
    let org_id = (owner_type == "organization").then_some(owner_id);
    Ok(Some((status, org_id, visibility)))
}

async fn unarchive_single_in_txn(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    actor_user_id: Uuid,
    has_public_step_up: bool,
    now: DateTime<Utc>,
) -> Result<UnarchiveProjectOutcome, ProjectLifecycleError> {
    scope_project(txn, project_id).await?;
    let Some(row) = txn
        .query_one_raw(sql(
            "SELECT name, owner_type, owner_id, status, visibility, revision
             FROM projects WHERE id = $1 FOR UPDATE",
            [project_id.into()],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Err(ProjectLifecycleError::NotFound);
    };
    let status: String = col(&row, "status")?;
    if status != "archived" {
        return Err(ProjectLifecycleError::Conflict(
            "Project is not archived".into(),
        ));
    }
    let name: String = col(&row, "name")?;
    let owner_type: String = col(&row, "owner_type")?;
    let owner_id: Uuid = col(&row, "owner_id")?;
    let visibility: String = col(&row, "visibility")?;
    if visibility == "public" && !has_public_step_up {
        return Err(ProjectLifecycleError::PublicReopenRequiresStepUp);
    }
    let next_revision = col::<i64>(&row, "revision")?.saturating_add(1);
    set_project_owner_rls(txn, project_id, &owner_type, owner_id).await?;
    let authz = Change::lifecycle(txn, project_id, false)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    txn.execute_raw(sql(
        "UPDATE projects
         SET status = 'active', archive_reason = NULL, archived_at = NULL,
             archived_by_user_id = NULL, archived_by_issuer = NULL,
             revision = $2, updated_at = $3
         WHERE id = $1",
        [project_id.into(), next_revision.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    let event: Box<dyn DomainEvent> = ManifestoDomainEvent::ProjectUnarchived(
        ProjectUnarchivedEvent::new(ProjectUnarchivedInput {
            project_id,
            project_name: name,
            owner_type,
            owner_id,
            visibility: visibility.clone(),
            unarchived_by: actor_user_id,
            unarchived_at: now,
            lifecycle_revision: next_revision,
        }),
    )
    .into();
    authz
        .record(txn, &OutboxRecorder::new(), &[event])
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    Ok(UnarchiveProjectOutcome {
        project_id,
        status: "active".to_owned(),
        visibility,
    })
}

pub(super) async fn unarchive_project(
    db: &DatabaseConnection,
    project_id: Uuid,
    actor_user_id: Uuid,
    _actor_issuer: &str,
    has_public_step_up: bool,
) -> Result<UnarchiveProjectOutcome, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    let out = unarchive_single_in_txn(
        &txn,
        project_id,
        actor_user_id,
        has_public_step_up,
        Utc::now(),
    )
    .await?;
    txn.commit().await.map_err(unavailable)?;
    Ok(out)
}

pub(super) async fn unarchive_organization_projects(
    db: &DatabaseConnection,
    organization_id: Uuid,
    mode: BulkUnarchiveMode,
    selected_project_ids: &[Uuid],
    actor_user_id: Uuid,
    _actor_issuer: &str,
    has_public_step_up: bool,
) -> Result<BulkUnarchiveOutcome, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    scope_org(&txn, organization_id).await?;
    let rows = txn
        .query_all_raw(sql(
            "SELECT id, visibility, COALESCE(archive_reason, 'independent') AS archive_reason
             FROM projects
             WHERE owner_type = 'organization' AND owner_id = $1 AND status = 'archived'
             ORDER BY id ASC FOR UPDATE",
            [organization_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    let selected: BTreeSet<Uuid> = selected_project_ids.iter().copied().collect();
    let mut to_reopen = Vec::new();
    let mut skipped_independent = Vec::new();
    for row in rows {
        let pid: Uuid = col(&row, "id")?;
        let visibility: String = col(&row, "visibility")?;
        let reason: String = col(&row, "archive_reason")?;
        let include = match mode {
            BulkUnarchiveMode::Selected => selected.contains(&pid),
            BulkUnarchiveMode::AllEligible => {
                if reason == "organization_archive" {
                    true
                } else {
                    skipped_independent.push(pid);
                    false
                }
            }
        };
        if include {
            if visibility == "public" && !has_public_step_up {
                return Err(ProjectLifecycleError::PublicReopenRequiresStepUp);
            }
            to_reopen.push(pid);
        }
    }
    let now = Utc::now();
    let mut unarchived_ids = Vec::with_capacity(to_reopen.len());
    for pid in to_reopen {
        let outcome =
            unarchive_single_in_txn(&txn, pid, actor_user_id, has_public_step_up, now).await?;
        unarchived_ids.push(outcome.project_id);
    }
    txn.commit().await.map_err(unavailable)?;
    Ok(BulkUnarchiveOutcome {
        organization_id,
        unarchived_project_ids: unarchived_ids,
        skipped_independent_project_ids: skipped_independent,
    })
}
