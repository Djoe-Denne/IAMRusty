//! Project responsibility assessment and 14-day succession transfer SQL operations (ADR 0425).

use chrono::{DateTime, Duration, Utc};
use manifesto_domain::port::repository::account_lifecycle::{
    BulkProjectTransferOutcome, CreateProjectSuccessionTransferInput, ProjectLifecycleError,
    ProjectPendingTransfer, ProjectResponsibilityItem, ProjectSuccessionCandidate,
    PROJECT_SUCCESSION_TRANSFER_EXPIRY_DAYS,
};
use manifesto_events::{
    ManifestoDomainEvent, ProjectSuccessionTransferAcceptedEvent,
    ProjectSuccessionTransferAcceptedInput, ProjectSuccessionTransferCancelledEvent,
    ProjectSuccessionTransferDeclinedEvent, ProjectSuccessionTransferInvitedEvent,
    ProjectSuccessionTransferInvitedInput,
};
use rustycog::outbox::OutboxRecorder;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait as _};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

use crate::authorization::{Change, Focus};

use super::{
    col, random_token_digest, record_outbox_event, set_project_owner_rls, set_project_rls,
    set_user_rls, sql, unavailable,
};

struct ProjectRow {
    id: Uuid,
    name: String,
    owner_type: String,
    owner_id: Uuid,
    status: String,
    archive_reason: Option<String>,
    owner_erased: bool,
}

async fn load_project_row(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    for_update: bool,
) -> Result<Option<ProjectRow>, ProjectLifecycleError> {
    let query = if for_update {
        "SELECT id, name, owner_type, owner_id, status, archive_reason, owner_erased
         FROM projects WHERE id = $1 FOR UPDATE"
    } else {
        "SELECT id, name, owner_type, owner_id, status, archive_reason, owner_erased
         FROM projects WHERE id = $1"
    };
    let Some(row) = txn
        .query_one_raw(sql(query, [project_id.into()]))
        .await
        .map_err(unavailable)?
    else {
        return Ok(None);
    };
    Ok(Some(ProjectRow {
        id: col(&row, "id")?,
        name: col(&row, "name")?,
        owner_type: col(&row, "owner_type")?,
        owner_id: col(&row, "owner_id")?,
        status: col(&row, "status")?,
        archive_reason: col(&row, "archive_reason")?,
        owner_erased: col(&row, "owner_erased")?,
    }))
}

async fn load_pending_transfer(
    txn: &DatabaseTransaction,
    project: &ProjectRow,
) -> Result<Option<ProjectPendingTransfer>, ProjectLifecycleError> {
    let Some(row) = txn
        .query_one_raw(sql(
            "SELECT id, organization_id, nominee_user_id, nominee_issuer, status, expires_at
             FROM project_succession_transfers
             WHERE project_id = $1 AND status = 'pending' AND expires_at > NOW()
             ORDER BY created_at DESC LIMIT 1",
            [project.id.into()],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Ok(None);
    };
    Ok(Some(ProjectPendingTransfer {
        transfer_id: col(&row, "id")?,
        project_id: project.id,
        project_name: project.name.clone(),
        organization_id: col(&row, "organization_id")?,
        nominee_user_id: col(&row, "nominee_user_id")?,
        nominee_issuer: col(&row, "nominee_issuer")?,
        status: col(&row, "status")?,
        expires_at: col(&row, "expires_at")?,
    }))
}

pub(super) async fn list_user_organization_ids(
    db: &DatabaseConnection,
    user_id: Uuid,
) -> Result<Vec<Uuid>, ProjectLifecycleError> {
    if user_id.is_nil() {
        return Ok(Vec::new());
    }
    let txn = db.begin().await.map_err(unavailable)?;
    tenant_vault::set_rls_setting(&txn, "app.current_user_id", &user_id.to_string())
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    let proj_rows = txn
        .query_all_raw(sql(
            "SELECT DISTINCT project_id FROM project_members
             WHERE user_id = $1 AND removed_at IS NULL",
            [user_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    let proj_ids: Vec<Uuid> = proj_rows
        .iter()
        .filter_map(|r| r.try_get::<Uuid>("", "project_id").ok())
        .collect();
    if proj_ids.is_empty() {
        txn.commit().await.map_err(unavailable)?;
        return Ok(Vec::new());
    }
    let formatted = tenant_vault::format_uuid_array(&proj_ids);
    tenant_vault::set_rls_setting(&txn, "app.current_project_ids", &formatted)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    let mut orgs = BTreeSet::new();
    for pid in proj_ids {
        if let Some(row) = txn
            .query_one_raw(sql(
                "SELECT owner_type, owner_id FROM projects WHERE id = $1",
                [pid.into()],
            ))
            .await
            .map_err(unavailable)?
        {
            let kind: String = col(&row, "owner_type")?;
            if kind == "organization" {
                orgs.insert(col::<Uuid>(&row, "owner_id")?);
            }
        }
    }
    txn.commit().await.map_err(unavailable)?;
    Ok(orgs.into_iter().collect())
}

async fn load_project_member_roles(
    txn: &DatabaseTransaction,
    project_id: Uuid,
) -> Result<Vec<(Uuid, bool, bool)>, ProjectLifecycleError> {
    let rows = txn
        .query_all_raw(sql(
            "SELECT m.user_id, m.is_owner,
                    BOOL_OR(lower(COALESCE(p.level, '')) IN ('admin', 'owner')) AS is_admin
             FROM project_members m
             LEFT JOIN project_member_role_permissions g ON g.member_id = m.id
             LEFT JOIN role_permissions r ON r.id = g.role_permission_id AND r.project_id = $1
             LEFT JOIN permissions p ON p.id = r.permission_id
             WHERE m.project_id = $1 AND m.removed_at IS NULL
             GROUP BY m.user_id, m.is_owner",
            [project_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push((
            col(&row, "user_id")?,
            col(&row, "is_owner")?,
            col(&row, "is_admin")?,
        ));
    }
    Ok(out)
}

fn build_project_candidates(
    org_admins: &[ProjectSuccessionCandidate],
    members: &[(Uuid, bool, bool)],
    issuer: &str,
    excluded_user_id: Uuid,
) -> Vec<ProjectSuccessionCandidate> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for admin in org_admins {
        if admin.user_id != excluded_user_id && seen.insert(admin.user_id) {
            out.push(admin.clone());
        }
    }
    for (uid, _, _) in members {
        if *uid != excluded_user_id && seen.insert(*uid) {
            out.push(ProjectSuccessionCandidate {
                user_id: *uid,
                issuer: issuer.to_owned(),
                display_label: None,
                is_organization_admin: false,
            });
        }
    }
    out
}

async fn assess_single_project(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    user_id: Uuid,
    issuer: &str,
    org_admins_by_org: &BTreeMap<Uuid, Vec<ProjectSuccessionCandidate>>,
) -> Result<Option<ProjectResponsibilityItem>, ProjectLifecycleError> {
    set_project_rls(txn, project_id).await?;
    let Some(project) = load_project_row(txn, project_id, false).await? else {
        return Ok(None);
    };
    let members = load_project_member_roles(txn, project_id).await?;
    let caller_is_member_owner = members
        .iter()
        .any(|(uid, is_owner, _)| *uid == user_id && *is_owner);
    let caller_is_personal_owner =
        project.owner_type == "personal" && project.owner_id == user_id && !project.owner_erased;
    let is_owner = caller_is_member_owner || caller_is_personal_owner;
    let is_admin = members
        .iter()
        .any(|(uid, _, is_admin)| *uid == user_id && *is_admin);
    if !is_owner && !is_admin {
        return Ok(None);
    }
    let org_id = (project.owner_type == "organization").then_some(project.owner_id);
    let org_admins = org_id
        .and_then(|oid| org_admins_by_org.get(&oid))
        .map_or(&[][..], Vec::as_slice);
    let other_org_admin_exists = org_admins.iter().any(|c| c.user_id != user_id);
    let other_project_owner_exists = members
        .iter()
        .any(|(uid, is_owner, _)| *uid != user_id && *is_owner);
    let other_project_admin_exists = members
        .iter()
        .any(|(uid, is_owner, is_admin)| *uid != user_id && (*is_owner || *is_admin));
    let archived = project.status == "archived";
    // OpenFGA `admin from organization` covers project `admin`, whereas project `owner`
    // requires explicit ownership coverage (`STORY-017`).
    let (required, covered_by_org_inheritance, requires_direct, blocking) = if is_owner {
        let req_direct = !archived && !other_project_owner_exists;
        ("owner".to_owned(), false, req_direct, req_direct)
    } else {
        let inherited = org_id.is_some() && other_org_admin_exists;
        let covered = inherited || other_project_admin_exists;
        ("admin".to_owned(), inherited, false, !archived && !covered)
    };
    let mut allowed_actions = Vec::new();
    if is_owner {
        allowed_actions.push("transfer_owner".to_owned());
    }
    if !archived {
        allowed_actions.push("archive_project".to_owned());
    }
    let pending_transfer = load_pending_transfer(txn, &project).await?;
    Ok(Some(ProjectResponsibilityItem {
        project_id: project.id,
        project_name: project.name,
        owner_type: project.owner_type,
        organization_id: org_id,
        status: project.status,
        archive_reason: project.archive_reason,
        blocking,
        required_responsibility: required,
        covered_by_org_inheritance,
        requires_direct_project_transfer: requires_direct,
        allowed_actions,
        eligible_successors: build_project_candidates(org_admins, &members, issuer, user_id),
        pending_transfer,
    }))
}

pub(super) async fn assess_responsibilities(
    db: &DatabaseConnection,
    user_id: Uuid,
    issuer: &str,
    org_admins_by_org: &BTreeMap<Uuid, Vec<ProjectSuccessionCandidate>>,
) -> Result<Vec<ProjectResponsibilityItem>, ProjectLifecycleError> {
    if user_id.is_nil() || issuer.trim().is_empty() {
        return Ok(Vec::new());
    }
    let txn = db.begin().await.map_err(unavailable)?;
    set_user_rls(&txn, user_id, issuer).await?;
    let mut project_ids = BTreeSet::new();
    for row in txn
        .query_all_raw(sql(
            "SELECT project_id FROM project_members WHERE user_id = $1 AND removed_at IS NULL",
            [user_id.into()],
        ))
        .await
        .map_err(unavailable)?
    {
        project_ids.insert(col::<Uuid>(&row, "project_id")?);
    }
    for row in txn
        .query_all_raw(sql(
            "SELECT id FROM projects WHERE owner_type = 'personal' AND owner_id = $1 AND NOT owner_erased",
            [user_id.into()],
        ))
        .await
        .map_err(unavailable)?
    {
        project_ids.insert(col::<Uuid>(&row, "id")?);
    }
    let mut items = Vec::new();
    for pid in project_ids {
        if let Some(item) =
            assess_single_project(&txn, pid, user_id, issuer, org_admins_by_org).await?
        {
            items.push(item);
        }
    }
    txn.commit().await.map_err(unavailable)?;
    Ok(items)
}

pub(super) async fn list_transfers_by_user(
    db: &DatabaseConnection,
    user_id: Uuid,
    issuer: &str,
    by_nominee: bool,
) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    set_user_rls(&txn, user_id, issuer).await?;
    let query = if by_nominee {
        "SELECT id, project_id, organization_id, nominee_user_id, nominee_issuer, status, expires_at
         FROM project_succession_transfers
         WHERE nominee_user_id = $1 AND nominee_issuer = $2 AND status = 'pending' AND expires_at > NOW()
         ORDER BY created_at DESC"
    } else {
        "SELECT id, project_id, organization_id, nominee_user_id, nominee_issuer, status, expires_at
         FROM project_succession_transfers
         WHERE initiator_user_id = $1 AND initiator_issuer = $2 AND status = 'pending' AND expires_at > NOW()
         ORDER BY created_at DESC"
    };
    let rows = txn
        .query_all_raw(sql(query, [user_id.into(), issuer.to_owned().into()]))
        .await
        .map_err(unavailable)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let project_id: Uuid = col(&row, "project_id")?;
        set_project_rls(&txn, project_id).await?;
        let project_name = load_project_row(&txn, project_id, false)
            .await?
            .map(|p| p.name)
            .unwrap_or_default();
        out.push(ProjectPendingTransfer {
            transfer_id: col(&row, "id")?,
            project_id,
            project_name,
            organization_id: col(&row, "organization_id")?,
            nominee_user_id: col(&row, "nominee_user_id")?,
            nominee_issuer: col(&row, "nominee_issuer")?,
            status: col(&row, "status")?,
            expires_at: col(&row, "expires_at")?,
        });
    }
    txn.commit().await.map_err(unavailable)?;
    Ok(out)
}

async fn insert_single_transfer_in_txn(
    txn: &DatabaseTransaction,
    input: &CreateProjectSuccessionTransferInput,
    now: DateTime<Utc>,
) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
    set_project_rls(txn, input.project_id).await?;
    let project = load_project_row(txn, input.project_id, true)
        .await?
        .ok_or(ProjectLifecycleError::NotFound)?;
    let is_owner = txn
        .query_one_raw(sql(
            "SELECT 1 FROM project_members
             WHERE project_id = $1 AND user_id = $2 AND is_owner = TRUE AND removed_at IS NULL",
            [input.project_id.into(), input.initiator_user_id.into()],
        ))
        .await
        .map_err(unavailable)?
        .is_some()
        || (project.owner_type == "personal"
            && project.owner_id == input.initiator_user_id
            && !project.owner_erased);
    if !is_owner {
        return Err(ProjectLifecycleError::PermissionDenied);
    }
    txn.execute_raw(sql(
        "UPDATE project_succession_transfers SET status = 'expired', resolved_at = $2
         WHERE project_id = $1 AND status = 'pending' AND expires_at <= $2",
        [input.project_id.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    if txn
        .query_one_raw(sql(
            "SELECT id FROM project_succession_transfers
             WHERE project_id = $1 AND status = 'pending'",
            [input.project_id.into()],
        ))
        .await
        .map_err(unavailable)?
        .is_some()
    {
        return Err(ProjectLifecycleError::Conflict(
            "A pending succession transfer already exists for this project".into(),
        ));
    }
    let transfer_id = Uuid::new_v4();
    let expires_at = now + Duration::days(PROJECT_SUCCESSION_TRANSFER_EXPIRY_DAYS);
    let org_id = (project.owner_type == "organization").then_some(project.owner_id);
    txn.execute_raw(sql(
        "INSERT INTO project_succession_transfers
            (id, project_id, organization_id, initiator_user_id, initiator_issuer,
             nominee_user_id, nominee_issuer, nominee_email, token_digest, status, expires_at, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'pending', $10, $11)",
        [
            transfer_id.into(),
            input.project_id.into(),
            org_id.into(),
            input.initiator_user_id.into(),
            input.initiator_issuer.clone().into(),
            input.nominee_user_id.into(),
            input.nominee_issuer.clone().into(),
            input.nominee_email.clone().into(),
            random_token_digest().into(),
            expires_at.into(),
            now.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    let event = ManifestoDomainEvent::ProjectSuccessionTransferInvited(
        ProjectSuccessionTransferInvitedEvent::new(ProjectSuccessionTransferInvitedInput {
            transfer_id,
            project_id: input.project_id,
            project_name: project.name.clone(),
            organization_id: org_id,
            nominee_user_id: input.nominee_user_id,
            nominee_issuer: input.nominee_issuer.clone(),
            nominee_email: input.nominee_email.clone(),
            expires_at,
        }),
    );
    record_outbox_event(txn, &event).await?;
    Ok(ProjectPendingTransfer {
        transfer_id,
        project_id: input.project_id,
        project_name: project.name,
        organization_id: org_id,
        nominee_user_id: input.nominee_user_id,
        nominee_issuer: input.nominee_issuer.clone(),
        status: "pending".to_owned(),
        expires_at,
    })
}

fn validate_project_transfer_input(
    initiator_user_id: Uuid,
    initiator_issuer: &str,
    nominee_user_id: Uuid,
    nominee_issuer: &str,
    nominee_email: Option<&str>,
) -> Result<(), ProjectLifecycleError> {
    if nominee_user_id.is_nil()
        || nominee_issuer.trim().is_empty()
        || nominee_issuer.trim() != initiator_issuer
    {
        return Err(ProjectLifecycleError::InvalidInput(
            "Invalid nominee principal".into(),
        ));
    }
    if nominee_user_id == initiator_user_id {
        return Err(ProjectLifecycleError::InvalidInput(
            "Cannot nominate yourself as successor".into(),
        ));
    }
    if let Some(email) = nominee_email {
        let trimmed = email.trim();
        let valid = !trimmed.is_empty()
            && trimmed.len() <= 254
            && trimmed.contains('@')
            && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace());
        if !valid {
            return Err(ProjectLifecycleError::InvalidInput(
                "Invalid nominee email address".into(),
            ));
        }
    }
    Ok(())
}

pub(super) async fn create_succession_transfer(
    db: &DatabaseConnection,
    input: CreateProjectSuccessionTransferInput,
) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
    validate_project_transfer_input(
        input.initiator_user_id,
        &input.initiator_issuer,
        input.nominee_user_id,
        &input.nominee_issuer,
        input.nominee_email.as_deref(),
    )?;
    let txn = db.begin().await.map_err(unavailable)?;
    let created = insert_single_transfer_in_txn(&txn, &input, Utc::now()).await?;
    txn.commit().await.map_err(unavailable)?;
    Ok(created)
}

pub(super) async fn create_bulk_succession_transfers(
    db: &DatabaseConnection,
    project_ids: &[Uuid],
    initiator_user_id: Uuid,
    initiator_issuer: &str,
    nominee_user_id: Uuid,
    nominee_issuer: &str,
    nominee_email: Option<&str>,
) -> Result<BulkProjectTransferOutcome, ProjectLifecycleError> {
    validate_project_transfer_input(
        initiator_user_id,
        initiator_issuer,
        nominee_user_id,
        nominee_issuer,
        nominee_email,
    )?;
    // Canonical ascending UUID order eliminates AB/BA deadlocks across concurrent bulk/archive calls.
    let sorted_ids: BTreeSet<Uuid> = project_ids.iter().copied().collect();
    let txn = db.begin().await.map_err(unavailable)?;
    let now = Utc::now();
    let mut created_transfers = Vec::new();
    let mut skipped_already_pending_project_ids = Vec::new();
    for project_id in sorted_ids {
        let input = CreateProjectSuccessionTransferInput {
            project_id,
            initiator_user_id,
            initiator_issuer: initiator_issuer.to_owned(),
            nominee_user_id,
            nominee_issuer: nominee_issuer.to_owned(),
            nominee_email: nominee_email.map(str::to_owned),
        };
        match insert_single_transfer_in_txn(&txn, &input, now).await {
            Ok(transfer) => created_transfers.push(transfer),
            // STORY-017 E4: bulk nomination never overwrites an existing pending relay.
            Err(ProjectLifecycleError::Conflict(_)) => {
                skipped_already_pending_project_ids.push(project_id);
            }
            Err(err) => return Err(err),
        }
    }
    txn.commit().await.map_err(unavailable)?;
    Ok(BulkProjectTransferOutcome {
        created_transfers,
        skipped_already_pending_project_ids,
    })
}

async fn mark_project_transfer_expired(
    txn: DatabaseTransaction,
    transfer_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), ProjectLifecycleError> {
    txn.execute_raw(sql(
        "UPDATE project_succession_transfers SET status = 'expired', resolved_at = $2 WHERE id = $1",
        [transfer_id.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    txn.commit().await.map_err(unavailable)
}

async fn lock_project_and_nominee_transfer(
    txn: &DatabaseTransaction,
    transfer_id: Uuid,
    nominee_user_id: Uuid,
    nominee_issuer: &str,
) -> Result<(ProjectRow, Option<Uuid>, String, DateTime<Utc>), ProjectLifecycleError> {
    set_user_rls(txn, nominee_user_id, nominee_issuer).await?;
    // Unlocked lookup of parent project_id so canonical lock order (projects -> transfers) is preserved.
    let Some(probe) = txn
        .query_one_raw(sql(
            "SELECT project_id FROM project_succession_transfers
             WHERE id = $1 AND nominee_user_id = $2 AND nominee_issuer = $3",
            [
                transfer_id.into(),
                nominee_user_id.into(),
                nominee_issuer.to_owned().into(),
            ],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Err(ProjectLifecycleError::NotFound);
    };
    let project_id: Uuid = col(&probe, "project_id")?;
    set_project_rls(txn, project_id).await?;
    let project = load_project_row(txn, project_id, true)
        .await?
        .ok_or(ProjectLifecycleError::NotFound)?;
    let Some(row) = txn
        .query_one_raw(sql(
            "SELECT organization_id, status, expires_at
             FROM project_succession_transfers
             WHERE id = $1 AND project_id = $2
               AND nominee_user_id = $3 AND nominee_issuer = $4 FOR UPDATE",
            [
                transfer_id.into(),
                project_id.into(),
                nominee_user_id.into(),
                nominee_issuer.to_owned().into(),
            ],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Err(ProjectLifecycleError::NotFound);
    };
    let org_id: Option<Uuid> = col(&row, "organization_id")?;
    let status: String = col(&row, "status")?;
    let expires_at: DateTime<Utc> = col(&row, "expires_at")?;
    Ok((project, org_id, status, expires_at))
}

pub(super) async fn cancel_succession_transfer(
    db: &DatabaseConnection,
    project_id: Uuid,
    transfer_id: Uuid,
    actor_user_id: Uuid,
    actor_issuer: &str,
    allow_hidden_initiator: bool,
) -> Result<(), ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    set_project_rls(&txn, project_id).await?;
    if allow_hidden_initiator {
        set_user_rls(&txn, actor_user_id, actor_issuer).await?;
    }
    // Canonical lock order: parent project row BEFORE child transfer row.
    let _ = load_project_row(&txn, project_id, true)
        .await?
        .ok_or(ProjectLifecycleError::NotFound)?;
    let Some(row) = txn
        .query_one_raw(sql(
            "SELECT status, expires_at, initiator_user_id, initiator_issuer
             FROM project_succession_transfers
             WHERE id = $1 AND project_id = $2 FOR UPDATE",
            [transfer_id.into(), project_id.into()],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Err(ProjectLifecycleError::NotFound);
    };
    if allow_hidden_initiator {
        let init_uid: Option<Uuid> = col(&row, "initiator_user_id")?;
        let init_iss: Option<String> = col(&row, "initiator_issuer")?;
        if init_uid != Some(actor_user_id) || init_iss.as_deref() != Some(actor_issuer) {
            return Err(ProjectLifecycleError::PermissionDenied);
        }
    }
    let status: String = col(&row, "status")?;
    let expires_at: DateTime<Utc> = col(&row, "expires_at")?;
    let now = Utc::now();
    match status.as_str() {
        "accepted" => return Err(ProjectLifecycleError::TransferAlreadyEffective),
        "pending" if expires_at <= now => {
            mark_project_transfer_expired(txn, transfer_id, now).await?;
            return Err(ProjectLifecycleError::Conflict(
                "Transfer invitation has expired".into(),
            ));
        }
        "pending" => {}
        _ => {
            return Err(ProjectLifecycleError::Conflict(
                "Transfer is no longer pending".into(),
            ));
        }
    }
    txn.execute_raw(sql(
        "UPDATE project_succession_transfers SET status = 'cancelled', resolved_at = $2 WHERE id = $1",
        [transfer_id.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    let event = ManifestoDomainEvent::ProjectSuccessionTransferCancelled(
        ProjectSuccessionTransferCancelledEvent::new(transfer_id, project_id, now),
    );
    record_outbox_event(&txn, &event).await?;
    txn.commit().await.map_err(unavailable)?;
    Ok(())
}

async fn apply_project_owner_handoff(
    txn: &DatabaseTransaction,
    project: &ProjectRow,
    nominee_user_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Option<Uuid>, ProjectLifecycleError> {
    let prev_owner = txn
        .query_one_raw(sql(
            "SELECT user_id FROM project_members
             WHERE project_id = $1 AND is_owner = TRUE AND removed_at IS NULL LIMIT 1",
            [project.id.into()],
        ))
        .await
        .map_err(unavailable)?
        .and_then(|r| r.try_get::<Uuid>("", "user_id").ok());
    txn.execute_raw(sql(
        "UPDATE project_members SET is_owner = FALSE
         WHERE project_id = $1 AND is_owner = TRUE AND user_id <> $2",
        [project.id.into(), nominee_user_id.into()],
    ))
    .await
    .map_err(unavailable)?;
    if let Some(existing) = txn
        .query_one_raw(sql(
            "SELECT id FROM project_members WHERE project_id = $1 AND user_id = $2 FOR UPDATE",
            [project.id.into(), nominee_user_id.into()],
        ))
        .await
        .map_err(unavailable)?
    {
        let member_id: Uuid = col(&existing, "id")?;
        txn.execute_raw(sql(
            "UPDATE project_members
             SET is_owner = TRUE, removed_at = NULL, grace_period_ends_at = NULL
             WHERE id = $1",
            [member_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    } else {
        let member_id = Uuid::new_v4();
        txn.execute_raw(sql(
            "INSERT INTO project_members
                (id, project_id, user_id, source, is_owner, added_by, added_at)
             VALUES ($1, $2, $3, 'direct', TRUE, $3, $4)",
            [
                member_id.into(),
                project.id.into(),
                nominee_user_id.into(),
                now.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
    }
    let next_owner_id = if project.owner_type == "personal" {
        nominee_user_id
    } else {
        project.owner_id
    };
    set_project_owner_rls(txn, project.id, &project.owner_type, next_owner_id).await?;
    txn.execute_raw(sql(
        "UPDATE projects
         SET owner_id = $2, owner_erased = FALSE, revision = revision + 1, updated_at = $3
         WHERE id = $1",
        [project.id.into(), next_owner_id.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    Ok(if project.owner_erased {
        None
    } else {
        prev_owner
    })
}

pub(super) async fn accept_succession_transfer(
    db: &DatabaseConnection,
    transfer_id: Uuid,
    nominee_user_id: Uuid,
    nominee_issuer: &str,
) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    let (project, org_id, status, expires_at) =
        lock_project_and_nominee_transfer(&txn, transfer_id, nominee_user_id, nominee_issuer)
            .await?;
    if status != "pending" {
        return Err(ProjectLifecycleError::Conflict(
            "Transfer is no longer pending".into(),
        ));
    }
    let now = Utc::now();
    if expires_at <= now {
        mark_project_transfer_expired(txn, transfer_id, now).await?;
        return Err(ProjectLifecycleError::Conflict(
            "Transfer invitation has expired".into(),
        ));
    }
    let project_id = project.id;
    let authz = Change::capture(&txn, project_id, Focus::All)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    let prev_owner = apply_project_owner_handoff(&txn, &project, nominee_user_id, now).await?;
    txn.execute_raw(sql(
        "UPDATE project_succession_transfers SET status = 'accepted', resolved_at = $2 WHERE id = $1",
        [transfer_id.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    let event: Box<dyn rustycog::events::DomainEvent> =
        ManifestoDomainEvent::ProjectSuccessionTransferAccepted(
            ProjectSuccessionTransferAcceptedEvent::new(ProjectSuccessionTransferAcceptedInput {
                transfer_id,
                project_id,
                new_owner_user_id: nominee_user_id,
                new_owner_issuer: nominee_issuer.to_owned(),
                previous_owner_user_id: prev_owner,
                previous_owner_issuer: prev_owner.map(|_| nominee_issuer.to_owned()),
                accepted_at: now,
            }),
        )
        .into();
    authz
        .record(&txn, &OutboxRecorder::new(), &[event])
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    txn.commit().await.map_err(unavailable)?;
    Ok(ProjectPendingTransfer {
        transfer_id,
        project_id,
        project_name: project.name,
        organization_id: org_id,
        nominee_user_id,
        nominee_issuer: nominee_issuer.to_owned(),
        status: "accepted".to_owned(),
        expires_at,
    })
}

pub(super) async fn decline_succession_transfer(
    db: &DatabaseConnection,
    transfer_id: Uuid,
    nominee_user_id: Uuid,
    nominee_issuer: &str,
) -> Result<(), ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    let (project, _, status, expires_at) =
        lock_project_and_nominee_transfer(&txn, transfer_id, nominee_user_id, nominee_issuer)
            .await?;
    if status != "pending" {
        return Err(ProjectLifecycleError::Conflict(
            "Transfer is no longer pending".into(),
        ));
    }
    let now = Utc::now();
    if expires_at <= now {
        mark_project_transfer_expired(txn, transfer_id, now).await?;
        return Err(ProjectLifecycleError::Conflict(
            "Transfer invitation has expired".into(),
        ));
    }
    txn.execute_raw(sql(
        "UPDATE project_succession_transfers SET status = 'declined', resolved_at = $2 WHERE id = $1",
        [transfer_id.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    let event = ManifestoDomainEvent::ProjectSuccessionTransferDeclined(
        ProjectSuccessionTransferDeclinedEvent::new(transfer_id, project.id, now),
    );
    record_outbox_event(&txn, &event).await?;
    txn.commit().await.map_err(unavailable)?;
    Ok(())
}
