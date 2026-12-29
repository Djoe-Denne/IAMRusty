//! PostgreSQL RLS-scoped repository and standalone Manifesto peer client for Hive account lifecycle (ADR 0425).

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use hive_domain::port::account_lifecycle::{
    CreateOrgSuccessionTransferInput, ManifestoOrgArchiveClient, OrgLifecycleError,
    OrgPendingTransfer, OrgResponsibilityItem, OrgSuccessionCandidate, OrgTransferRole,
    OrganizationLifecycleRepository, SUCCESSION_TRANSFER_EXPIRY_DAYS,
};
use hive_domain::{
    HiveDomainEvent, MemberRemovedEvent, OrganizationArchivedEvent,
    OrganizationSuccessionTransferAcceptedEvent, OrganizationSuccessionTransferCancelledEvent,
    OrganizationSuccessionTransferDeclinedEvent, OrganizationSuccessionTransferInvitedEvent,
    OrganizationUnarchivedEvent, SuccessionTransferAcceptedInput, SuccessionTransferInvitedInput,
};
use rustycog::outbox::OutboxRecorder;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TransactionTrait as _, Value,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use uuid::Uuid;

use crate::authorization::Change;

fn sql<const N: usize>(query: &str, values: [Value; N]) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, query, values)
}

fn unavailable<E: std::fmt::Display>(err: E) -> OrgLifecycleError {
    tracing::warn!(error = %err, "Hive lifecycle storage error");
    OrgLifecycleError::Unavailable
}

fn col<T: sea_orm::TryGetable>(row: &QueryResult, name: &str) -> Result<T, OrgLifecycleError> {
    row.try_get("", name).map_err(unavailable)
}

fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn random_token_digest() -> String {
    let raw = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    sha256_hex(raw.as_bytes())
}

async fn set_user_rls(
    txn: &DatabaseTransaction,
    user_id: Uuid,
    issuer: &str,
) -> Result<(), OrgLifecycleError> {
    tenant_vault::set_rls_setting(txn, "app.current_user_id", &user_id.to_string())
        .await
        .map_err(|_| OrgLifecycleError::Unavailable)?;
    tenant_vault::set_rls_setting(txn, "app.current_issuer", issuer)
        .await
        .map_err(|_| OrgLifecycleError::Unavailable)?;
    Ok(())
}

async fn set_org_rls(txn: &DatabaseTransaction, org_id: Uuid) -> Result<(), OrgLifecycleError> {
    tenant_vault::set_org_scope(txn, org_id)
        .await
        .map_err(|_| OrgLifecycleError::Unavailable)
}

async fn record_outbox_event(
    txn: &DatabaseTransaction,
    event: &HiveDomainEvent,
) -> Result<(), OrgLifecycleError> {
    OutboxRecorder::new()
        .record(txn, event)
        .await
        .map_err(unavailable)?;
    Ok(())
}

struct OrgSummaryRow {
    id: Uuid,
    name: String,
    owner_user_id: Uuid,
    owner_issuer: Option<String>,
    archived_at: Option<DateTime<Utc>>,
    owner_erased: bool,
}

async fn load_org_summary(
    txn: &DatabaseTransaction,
    org_id: Uuid,
    for_update: bool,
) -> Result<Option<OrgSummaryRow>, OrgLifecycleError> {
    let query = if for_update {
        "SELECT id, name, owner_user_id, owner_issuer, archived_at, owner_erased
         FROM organizations WHERE id = $1 FOR UPDATE"
    } else {
        "SELECT id, name, owner_user_id, owner_issuer, archived_at, owner_erased
         FROM organizations WHERE id = $1"
    };
    let Some(row) = txn
        .query_one_raw(sql(query, [org_id.into()]))
        .await
        .map_err(unavailable)?
    else {
        return Ok(None);
    };
    Ok(Some(OrgSummaryRow {
        id: col(&row, "id")?,
        name: col(&row, "name")?,
        owner_user_id: col(&row, "owner_user_id")?,
        owner_issuer: col(&row, "owner_issuer")?,
        archived_at: col(&row, "archived_at")?,
        owner_erased: col(&row, "owner_erased")?,
    }))
}

async fn load_active_member_levels(
    txn: &DatabaseTransaction,
    org_id: Uuid,
) -> Result<BTreeMap<(Uuid, String), bool>, OrgLifecycleError> {
    let rows = txn
        .query_all_raw(sql(
            "SELECT m.user_id, m.issuer,
                    BOOL_OR(lower(COALESCE(p.level, '')) IN ('admin', 'owner')) AS is_admin
             FROM organization_members m
             LEFT JOIN organization_member_role_permissions g ON g.member_id = m.id
             LEFT JOIN role_permissions r ON r.id = g.role_permission_id AND r.organization_id = $1
             LEFT JOIN permissions p ON p.id = r.permission_id
             WHERE m.organization_id = $1 AND lower(m.status) = 'active'
             GROUP BY m.user_id, m.issuer",
            [org_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    let mut members = BTreeMap::new();
    for row in rows {
        let uid: Uuid = col(&row, "user_id")?;
        let iss: String = col(&row, "issuer")?;
        let is_admin: bool = col(&row, "is_admin")?;
        members.insert((uid, iss), is_admin);
    }
    Ok(members)
}

async fn load_pending_transfer_for_org(
    txn: &DatabaseTransaction,
    org_id: Uuid,
    org_name: &str,
) -> Result<Option<OrgPendingTransfer>, OrgLifecycleError> {
    let Some(row) = txn
        .query_one_raw(sql(
            "SELECT id, nominee_user_id, nominee_issuer, target_role, status, expires_at
             FROM organization_succession_transfers
             WHERE organization_id = $1 AND status = 'pending' AND expires_at > NOW()
             ORDER BY created_at DESC LIMIT 1",
            [org_id.into()],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Ok(None);
    };
    let raw_role: String = col(&row, "target_role")?;
    let target_role = OrgTransferRole::parse(&raw_role).ok_or(OrgLifecycleError::Unavailable)?;
    Ok(Some(OrgPendingTransfer {
        transfer_id: col(&row, "id")?,
        organization_id: org_id,
        organization_name: org_name.to_owned(),
        nominee_user_id: col(&row, "nominee_user_id")?,
        nominee_issuer: col(&row, "nominee_issuer")?,
        target_role,
        status: col(&row, "status")?,
        expires_at: col(&row, "expires_at")?,
    }))
}

fn build_eligible_successors(
    org: &OrgSummaryRow,
    members: &BTreeMap<(Uuid, String), bool>,
    excluded_user_id: Uuid,
    excluded_issuer: &str,
) -> Vec<OrgSuccessionCandidate> {
    let mut candidates: Vec<OrgSuccessionCandidate> = members
        .iter()
        .filter(|((uid, iss), _)| *uid != excluded_user_id || iss != excluded_issuer)
        .map(|((uid, iss), is_admin)| {
            let is_owner = !org.owner_erased
                && org.owner_user_id == *uid
                && org.owner_issuer.as_deref() == Some(iss.as_str());
            OrgSuccessionCandidate {
                user_id: *uid,
                issuer: iss.clone(),
                display_label: None,
                is_organization_admin: *is_admin || is_owner,
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.is_organization_admin
            .cmp(&a.is_organization_admin)
            .then_with(|| a.user_id.cmp(&b.user_id))
    });
    candidates
}

async fn assess_single_organization(
    txn: &DatabaseTransaction,
    org_id: Uuid,
    user_id: Uuid,
    issuer: &str,
) -> Result<Option<OrgResponsibilityItem>, OrgLifecycleError> {
    set_org_rls(txn, org_id).await?;
    let Some(org) = load_org_summary(txn, org_id, false).await? else {
        return Ok(None);
    };
    let members = load_active_member_levels(txn, org_id).await?;
    let is_owner = !org.owner_erased
        && org.owner_user_id == user_id
        && org.owner_issuer.as_deref() == Some(issuer);
    let is_admin = members
        .get(&(user_id, issuer.to_owned()))
        .copied()
        .unwrap_or(false);
    if !is_owner && !is_admin {
        return Ok(None);
    }
    let eligible_successors = build_eligible_successors(&org, &members, user_id, issuer);
    let has_other_active_admin = eligible_successors.iter().any(|c| c.is_organization_admin);
    let has_other_active_owner = !org.owner_erased
        && (org.owner_user_id != user_id || org.owner_issuer.as_deref() != Some(issuer));
    let archived = org.archived_at.is_some();
    let (required_responsibility, covered_by_other_admin, blocking, allowed_actions) = if is_owner {
        (
            "owner".to_owned(),
            has_other_active_admin,
            !archived,
            vec![
                "transfer_owner".to_owned(),
                "archive_organization".to_owned(),
            ],
        )
    } else {
        let covered = has_other_active_owner || has_other_active_admin;
        (
            "admin".to_owned(),
            covered,
            !archived && !covered,
            vec![
                "transfer_admin".to_owned(),
                "archive_organization".to_owned(),
            ],
        )
    };
    let pending_transfer = load_pending_transfer_for_org(txn, org_id, &org.name).await?;
    Ok(Some(OrgResponsibilityItem {
        organization_id: org.id,
        organization_name: org.name,
        archived,
        blocking,
        required_responsibility,
        covered_by_other_admin,
        allowed_actions,
        eligible_successors,
        pending_transfer,
    }))
}

async fn ensure_active_member_row(
    txn: &DatabaseTransaction,
    org_id: Uuid,
    user_id: Uuid,
    issuer: &str,
    now: DateTime<Utc>,
) -> Result<Uuid, OrgLifecycleError> {
    if let Some(existing) = txn
        .query_one_raw(sql(
            "SELECT id FROM organization_members
             WHERE organization_id = $1 AND user_id = $2 AND issuer = $3 FOR UPDATE",
            [org_id.into(), user_id.into(), issuer.to_owned().into()],
        ))
        .await
        .map_err(unavailable)?
    {
        let member_id: Uuid = col(&existing, "id")?;
        txn.execute_raw(sql(
            "UPDATE organization_members SET status = 'Active', updated_at = $2 WHERE id = $1",
            [member_id.into(), now.into()],
        ))
        .await
        .map_err(unavailable)?;
        return Ok(member_id);
    }
    let member_id = Uuid::new_v4();
    txn.execute_raw(sql(
        "INSERT INTO organization_members
            (id, organization_id, user_id, issuer, status, joined_at, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'Active', $5, $5, $5)",
        [
            member_id.into(),
            org_id.into(),
            user_id.into(),
            issuer.to_owned().into(),
            now.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    Ok(member_id)
}

async fn grant_admin_role(
    txn: &DatabaseTransaction,
    org_id: Uuid,
    member_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), OrgLifecycleError> {
    let rows = txn
        .query_all_raw(sql(
            "SELECT rp.id FROM role_permissions rp
             JOIN permissions p ON p.id = rp.permission_id
             WHERE rp.organization_id = $1 AND lower(p.level) = 'admin'",
            [org_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    if rows.is_empty() {
        return Err(OrgLifecycleError::Conflict(
            "Organization has no admin role permission configured".into(),
        ));
    }
    let mut rp_ids = Vec::with_capacity(rows.len());
    for row in rows {
        rp_ids.push(col::<Uuid>(&row, "id")?);
    }
    txn.execute_raw(sql(
        "INSERT INTO organization_member_role_permissions (member_id, role_permission_id, created_at)
         SELECT $1, rp_id, $3 FROM UNNEST($2::uuid[]) AS rp_id
         ON CONFLICT DO NOTHING",
        [member_id.into(), rp_ids.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    Ok(())
}

async fn load_org_names(
    txn: &DatabaseTransaction,
    org_ids: &[Uuid],
) -> Result<BTreeMap<Uuid, String>, OrgLifecycleError> {
    if org_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let formatted = tenant_vault::format_uuid_array(org_ids);
    tenant_vault::set_rls_setting(txn, "app.current_org_ids", &formatted)
        .await
        .map_err(|_| OrgLifecycleError::Unavailable)?;
    let rows = txn
        .query_all_raw(sql(
            "SELECT id, name FROM organizations WHERE id = ANY($1)",
            [org_ids.to_vec().into()],
        ))
        .await
        .map_err(unavailable)?;
    let mut names = BTreeMap::new();
    for row in rows {
        names.insert(col(&row, "id")?, col(&row, "name")?);
    }
    Ok(names)
}

async fn collect_user_transfer_rows(
    txn: &DatabaseTransaction,
    user_id: Uuid,
    issuer: &str,
    by_nominee: bool,
) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
    set_user_rls(txn, user_id, issuer).await?;
    let query = if by_nominee {
        "SELECT id, organization_id, nominee_user_id, nominee_issuer, target_role, status, expires_at
         FROM organization_succession_transfers
         WHERE nominee_user_id = $1 AND nominee_issuer = $2 AND status = 'pending' AND expires_at > NOW()
         ORDER BY created_at DESC"
    } else {
        "SELECT id, organization_id, nominee_user_id, nominee_issuer, target_role, status, expires_at
         FROM organization_succession_transfers
         WHERE initiator_user_id = $1 AND initiator_issuer = $2 AND status = 'pending' AND expires_at > NOW()
         ORDER BY created_at DESC"
    };
    let rows = txn
        .query_all_raw(sql(query, [user_id.into(), issuer.to_owned().into()]))
        .await
        .map_err(unavailable)?;
    let org_ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|r| r.try_get::<Uuid>("", "organization_id").ok())
        .collect();
    let names = load_org_names(txn, &org_ids).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let org_id: Uuid = col(&row, "organization_id")?;
        let raw_role: String = col(&row, "target_role")?;
        out.push(OrgPendingTransfer {
            transfer_id: col(&row, "id")?,
            organization_id: org_id,
            organization_name: names.get(&org_id).cloned().unwrap_or_default(),
            nominee_user_id: col(&row, "nominee_user_id")?,
            nominee_issuer: col(&row, "nominee_issuer")?,
            target_role: OrgTransferRole::parse(&raw_role).ok_or(OrgLifecycleError::Unavailable)?,
            status: col(&row, "status")?,
            expires_at: col(&row, "expires_at")?,
        });
    }
    Ok(out)
}

async fn ensure_no_active_pending_transfer(
    txn: &DatabaseTransaction,
    org_id: Uuid,
    role: OrgTransferRole,
    now: DateTime<Utc>,
) -> Result<(), OrgLifecycleError> {
    txn.execute_raw(sql(
        "UPDATE organization_succession_transfers
         SET status = 'expired', resolved_at = $3
         WHERE organization_id = $1 AND target_role = $2 AND status = 'pending' AND expires_at <= $3",
        [org_id.into(), role.as_str().to_owned().into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    if txn
        .query_one_raw(sql(
            "SELECT id FROM organization_succession_transfers
             WHERE organization_id = $1 AND target_role = $2 AND status = 'pending'",
            [org_id.into(), role.as_str().to_owned().into()],
        ))
        .await
        .map_err(unavailable)?
        .is_some()
    {
        return Err(OrgLifecycleError::Conflict(
            "A pending succession transfer already exists for this role".into(),
        ));
    }
    Ok(())
}

async fn apply_accepted_role_transition(
    txn: &DatabaseTransaction,
    org: &OrgSummaryRow,
    target_role: OrgTransferRole,
    nominee_user_id: Uuid,
    nominee_issuer: &str,
    now: DateTime<Utc>,
) -> Result<(Option<Uuid>, Option<String>), OrgLifecycleError> {
    let member_id =
        ensure_active_member_row(txn, org.id, nominee_user_id, nominee_issuer, now).await?;
    match target_role {
        OrgTransferRole::Owner => {
            txn.execute_raw(sql(
                "UPDATE organizations
                 SET owner_user_id = $2, owner_issuer = $3, owner_erased = FALSE, updated_at = $4
                 WHERE id = $1",
                [
                    org.id.into(),
                    nominee_user_id.into(),
                    nominee_issuer.to_owned().into(),
                    now.into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
            if org.owner_erased {
                Ok((None, None))
            } else {
                Ok((Some(org.owner_user_id), org.owner_issuer.clone()))
            }
        }
        OrgTransferRole::Admin => {
            grant_admin_role(txn, org.id, member_id, now).await?;
            Ok((None, None))
        }
    }
}

async fn erase_single_organization_user(
    txn: &DatabaseTransaction,
    org_id: Uuid,
    user_id: Uuid,
    issuer: &str,
    now: DateTime<Utc>,
) -> Result<(), OrgLifecycleError> {
    set_org_rls(txn, org_id).await?;
    // Acquire parent organization row lock BEFORE child succession/member rows (canonical lock order).
    let _ = load_org_summary(txn, org_id, true).await?;
    let authz = Change::organization_all(txn, org_id)
        .await
        .map_err(|_| OrgLifecycleError::Unavailable)?;
    txn.execute_raw(sql(
        "UPDATE organization_succession_transfers
         SET initiator_user_id = NULL, initiator_issuer = NULL
         WHERE organization_id = $1 AND initiator_user_id = $2 AND initiator_issuer = $3",
        [org_id.into(), user_id.into(), issuer.to_owned().into()],
    ))
    .await
    .map_err(unavailable)?;
    txn.execute_raw(sql(
        "UPDATE organization_succession_transfers
         SET nominee_email = NULL,
             status = CASE WHEN status = 'pending' THEN 'cancelled' ELSE status END,
             resolved_at = CASE WHEN status = 'pending' THEN $4 ELSE resolved_at END
         WHERE organization_id = $1 AND nominee_user_id = $2 AND nominee_issuer = $3",
        [
            org_id.into(),
            user_id.into(),
            issuer.to_owned().into(),
            now.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    txn.execute_raw(sql(
        "UPDATE organizations
         SET owner_erased = CASE
                WHEN owner_user_id = $2 AND (owner_issuer = $3 OR owner_issuer IS NULL) THEN TRUE
                ELSE owner_erased
             END,
             archived_by_user_id = CASE
                WHEN archived_by_user_id = $2 AND archived_by_issuer = $3 THEN NULL
                ELSE archived_by_user_id
             END,
             archived_by_issuer = CASE
                WHEN archived_by_user_id = $2 AND archived_by_issuer = $3 THEN NULL
                ELSE archived_by_issuer
             END,
             updated_at = $4
         WHERE id = $1",
        [
            org_id.into(),
            user_id.into(),
            issuer.to_owned().into(),
            now.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    txn.execute_raw(sql(
        "DELETE FROM organization_members
         WHERE organization_id = $1 AND user_id = $2 AND issuer = $3",
        [org_id.into(), user_id.into(), issuer.to_owned().into()],
    ))
    .await
    .map_err(unavailable)?;
    if authz
        .has_changed(txn)
        .await
        .map_err(|_| OrgLifecycleError::Unavailable)?
    {
        let mut removed =
            MemberRemovedEvent::new(org_id, String::new(), user_id, String::new(), user_id, now);
        removed.issuer = Some(issuer.to_owned());
        removed.removed_by_issuer = Some(issuer.to_owned());
        let event = HiveDomainEvent::MemberRemoved(removed);
        authz
            .record(txn, &OutboxRecorder, &event)
            .await
            .map_err(|_| OrgLifecycleError::Unavailable)?;
    }
    Ok(())
}

/// PostgreSQL implementation of [`OrganizationLifecycleRepository`].
#[derive(Clone)]
pub struct PostgresOrganizationLifecycleRepository {
    db: Arc<DatabaseConnection>,
    wake: Option<authorization_journal::wake::WakePublisher>,
}

impl PostgresOrganizationLifecycleRepository {
    #[must_use]
    pub const fn new(
        db: Arc<DatabaseConnection>,
        wake: Option<authorization_journal::wake::WakePublisher>,
    ) -> Self {
        Self { db, wake }
    }

    async fn notify_wake(&self) {
        if let Some(ref wake) = self.wake {
            wake.signal_and_await_local(std::time::Duration::from_millis(50))
                .await;
        }
    }
}

#[async_trait]
impl OrganizationLifecycleRepository for PostgresOrganizationLifecycleRepository {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<OrgResponsibilityItem>, OrgLifecycleError> {
        if user_id.is_nil() || issuer.trim().is_empty() {
            return Ok(Vec::new());
        }
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_user_rls(&txn, user_id, issuer).await?;
        let mut org_ids = BTreeSet::new();
        for row in txn
            .query_all_raw(sql(
                "SELECT organization_id FROM organization_members
                 WHERE user_id = $1 AND issuer = $2 AND lower(status) = 'active'",
                [user_id.into(), issuer.to_owned().into()],
            ))
            .await
            .map_err(unavailable)?
        {
            org_ids.insert(col::<Uuid>(&row, "organization_id")?);
        }
        for row in txn
            .query_all_raw(sql(
                "SELECT id FROM organizations
                 WHERE owner_user_id = $1 AND owner_issuer = $2 AND NOT owner_erased",
                [user_id.into(), issuer.to_owned().into()],
            ))
            .await
            .map_err(unavailable)?
        {
            org_ids.insert(col::<Uuid>(&row, "id")?);
        }
        let mut items = Vec::new();
        for org_id in org_ids {
            if let Some(item) = assess_single_organization(&txn, org_id, user_id, issuer).await? {
                items.push(item);
            }
        }
        txn.commit().await.map_err(unavailable)?;
        Ok(items)
    }

    async fn list_pending_transfers_by_initiator(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
        let txn = self.db.begin().await.map_err(unavailable)?;
        let out = collect_user_transfer_rows(&txn, user_id, issuer, false).await?;
        txn.commit().await.map_err(unavailable)?;
        Ok(out)
    }

    async fn list_incoming_transfers_for_nominee(
        &self,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
        let txn = self.db.begin().await.map_err(unavailable)?;
        let out = collect_user_transfer_rows(&txn, nominee_user_id, nominee_issuer, true).await?;
        txn.commit().await.map_err(unavailable)?;
        Ok(out)
    }

    async fn organization_exists(&self, organization_id: Uuid) -> Result<bool, OrgLifecycleError> {
        if organization_id.is_nil() {
            return Ok(false);
        }
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_org_rls(&txn, organization_id).await?;
        let exists = load_org_summary(&txn, organization_id, false)
            .await?
            .is_some();
        txn.commit().await.map_err(unavailable)?;
        Ok(exists)
    }

    async fn archive_organization(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<DateTime<Utc>, OrgLifecycleError> {
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_org_rls(&txn, organization_id).await?;
        let org = load_org_summary(&txn, organization_id, true)
            .await?
            .ok_or(OrgLifecycleError::NotFound)?;
        let archived_at = org.archived_at.unwrap_or_else(Utc::now);
        if org.archived_at.is_none() {
            txn.execute_raw(sql(
                "UPDATE organizations
                 SET archived_at = $2, archived_by_user_id = $3, archived_by_issuer = $4, updated_at = $2
                 WHERE id = $1",
                [
                    organization_id.into(),
                    archived_at.into(),
                    actor_user_id.into(),
                    actor_issuer.to_owned().into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
            let event = HiveDomainEvent::OrganizationArchived(OrganizationArchivedEvent::new(
                organization_id,
                org.name,
                actor_user_id,
                actor_issuer.to_owned(),
                archived_at,
            ));
            record_outbox_event(&txn, &event).await?;
        }
        txn.commit().await.map_err(unavailable)?;
        Ok(archived_at)
    }

    async fn unarchive_organization(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<(), OrgLifecycleError> {
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_org_rls(&txn, organization_id).await?;
        let org = load_org_summary(&txn, organization_id, true)
            .await?
            .ok_or(OrgLifecycleError::NotFound)?;
        if org.archived_at.is_some() {
            let now = Utc::now();
            txn.execute_raw(sql(
                "UPDATE organizations
                 SET archived_at = NULL, archived_by_user_id = NULL, archived_by_issuer = NULL, updated_at = $2
                 WHERE id = $1",
                [organization_id.into(), now.into()],
            ))
            .await
            .map_err(unavailable)?;
            let event = HiveDomainEvent::OrganizationUnarchived(OrganizationUnarchivedEvent::new(
                organization_id,
                org.name,
                actor_user_id,
                actor_issuer.to_owned(),
                now,
            ));
            record_outbox_event(&txn, &event).await?;
        }
        txn.commit().await.map_err(unavailable)?;
        Ok(())
    }

    async fn create_succession_transfer(
        &self,
        input: CreateOrgSuccessionTransferInput,
    ) -> Result<OrgPendingTransfer, OrgLifecycleError> {
        validate_org_transfer_input(&input)?;
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_org_rls(&txn, input.organization_id).await?;
        let org = load_org_summary(&txn, input.organization_id, true)
            .await?
            .ok_or(OrgLifecycleError::NotFound)?;
        if input.target_role == OrgTransferRole::Owner
            && (org.owner_erased
                || org.owner_user_id != input.initiator_user_id
                || org.owner_issuer.as_deref() != Some(input.initiator_issuer.as_str()))
        {
            return Err(OrgLifecycleError::PermissionDenied);
        }
        ensure_active_org_member(
            &txn,
            input.organization_id,
            input.nominee_user_id,
            &input.nominee_issuer,
        )
        .await?;
        let now = Utc::now();
        ensure_no_active_pending_transfer(&txn, input.organization_id, input.target_role, now)
            .await?;
        let transfer_id = Uuid::new_v4();
        let expires_at = now + Duration::days(SUCCESSION_TRANSFER_EXPIRY_DAYS);
        let token_digest = random_token_digest();
        txn.execute_raw(sql(
            "INSERT INTO organization_succession_transfers
                (id, organization_id, initiator_user_id, initiator_issuer,
                 nominee_user_id, nominee_issuer, nominee_email, target_role,
                 token_digest, status, expires_at, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'pending', $10, $11)",
            [
                transfer_id.into(),
                input.organization_id.into(),
                input.initiator_user_id.into(),
                input.initiator_issuer.into(),
                input.nominee_user_id.into(),
                input.nominee_issuer.clone().into(),
                input.nominee_email.clone().into(),
                input.target_role.as_str().to_owned().into(),
                token_digest.into(),
                expires_at.into(),
                now.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        let event = HiveDomainEvent::OrganizationSuccessionTransferInvited(
            OrganizationSuccessionTransferInvitedEvent::new(SuccessionTransferInvitedInput {
                transfer_id,
                organization_id: input.organization_id,
                organization_name: org.name.clone(),
                nominee_user_id: input.nominee_user_id,
                nominee_issuer: input.nominee_issuer.clone(),
                nominee_email: input.nominee_email,
                target_role: input.target_role.as_str().to_owned(),
                expires_at,
            }),
        );
        record_outbox_event(&txn, &event).await?;
        txn.commit().await.map_err(unavailable)?;
        Ok(OrgPendingTransfer {
            transfer_id,
            organization_id: input.organization_id,
            organization_name: org.name,
            nominee_user_id: input.nominee_user_id,
            nominee_issuer: input.nominee_issuer,
            target_role: input.target_role,
            status: "pending".to_owned(),
            expires_at,
        })
    }

    async fn cancel_succession_transfer(
        &self,
        organization_id: Uuid,
        transfer_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        allow_hidden_initiator: bool,
    ) -> Result<(), OrgLifecycleError> {
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_org_rls(&txn, organization_id).await?;
        if allow_hidden_initiator {
            set_user_rls(&txn, actor_user_id, actor_issuer).await?;
        }
        // Canonical lock order: parent organization BEFORE child transfer row.
        let _ = load_org_summary(&txn, organization_id, true)
            .await?
            .ok_or(OrgLifecycleError::NotFound)?;
        let Some(row) = txn
            .query_one_raw(sql(
                "SELECT status, expires_at, initiator_user_id, initiator_issuer
                 FROM organization_succession_transfers
                 WHERE id = $1 AND organization_id = $2 FOR UPDATE",
                [transfer_id.into(), organization_id.into()],
            ))
            .await
            .map_err(unavailable)?
        else {
            return Err(OrgLifecycleError::NotFound);
        };
        if allow_hidden_initiator {
            let init_uid: Option<Uuid> = col(&row, "initiator_user_id")?;
            let init_iss: Option<String> = col(&row, "initiator_issuer")?;
            if init_uid != Some(actor_user_id) || init_iss.as_deref() != Some(actor_issuer) {
                return Err(OrgLifecycleError::PermissionDenied);
            }
        }
        let status: String = col(&row, "status")?;
        let expires_at: DateTime<Utc> = col(&row, "expires_at")?;
        let now = Utc::now();
        match status.as_str() {
            "accepted" => return Err(OrgLifecycleError::TransferAlreadyEffective),
            "pending" if expires_at <= now => {
                mark_org_transfer_expired(txn, transfer_id, now).await?;
                return Err(OrgLifecycleError::Conflict(
                    "Transfer invitation has expired".into(),
                ));
            }
            "pending" => {}
            _ => {
                return Err(OrgLifecycleError::Conflict(
                    "Transfer is no longer pending".into(),
                ));
            }
        }
        txn.execute_raw(sql(
            "UPDATE organization_succession_transfers
             SET status = 'cancelled', resolved_at = $2 WHERE id = $1",
            [transfer_id.into(), now.into()],
        ))
        .await
        .map_err(unavailable)?;
        let event = HiveDomainEvent::OrganizationSuccessionTransferCancelled(
            OrganizationSuccessionTransferCancelledEvent::new(transfer_id, organization_id, now),
        );
        record_outbox_event(&txn, &event).await?;
        txn.commit().await.map_err(unavailable)?;
        Ok(())
    }

    async fn accept_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<OrgPendingTransfer, OrgLifecycleError> {
        let txn = self.db.begin().await.map_err(unavailable)?;
        let (org, target_role, status, expires_at) =
            lock_org_and_nominee_transfer(&txn, transfer_id, nominee_user_id, nominee_issuer)
                .await?;
        if status != "pending" {
            return Err(OrgLifecycleError::Conflict(
                "Transfer is no longer pending".into(),
            ));
        }
        let now = Utc::now();
        if expires_at <= now {
            mark_org_transfer_expired(txn, transfer_id, now).await?;
            return Err(OrgLifecycleError::Conflict(
                "Transfer invitation has expired".into(),
            ));
        }
        let org_id = org.id;
        let authz = Change::organization_all(&txn, org_id)
            .await
            .map_err(|_| OrgLifecycleError::Unavailable)?;
        let (prev_uid, prev_iss) = apply_accepted_role_transition(
            &txn,
            &org,
            target_role,
            nominee_user_id,
            nominee_issuer,
            now,
        )
        .await?;
        txn.execute_raw(sql(
            "UPDATE organization_succession_transfers
             SET status = 'accepted', resolved_at = $2 WHERE id = $1",
            [transfer_id.into(), now.into()],
        ))
        .await
        .map_err(unavailable)?;
        let event = HiveDomainEvent::OrganizationSuccessionTransferAccepted(
            OrganizationSuccessionTransferAcceptedEvent::new(SuccessionTransferAcceptedInput {
                transfer_id,
                organization_id: org_id,
                new_owner_user_id: nominee_user_id,
                new_owner_issuer: nominee_issuer.to_owned(),
                previous_owner_user_id: prev_uid,
                previous_owner_issuer: prev_iss,
                target_role: target_role.as_str().to_owned(),
                accepted_at: now,
            }),
        );
        authz
            .record(&txn, &OutboxRecorder, &event)
            .await
            .map_err(|_| OrgLifecycleError::Unavailable)?;
        txn.commit().await.map_err(unavailable)?;
        self.notify_wake().await;
        Ok(OrgPendingTransfer {
            transfer_id,
            organization_id: org_id,
            organization_name: org.name,
            nominee_user_id,
            nominee_issuer: nominee_issuer.to_owned(),
            target_role,
            status: "accepted".to_owned(),
            expires_at,
        })
    }

    async fn decline_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<(), OrgLifecycleError> {
        let txn = self.db.begin().await.map_err(unavailable)?;
        let (org, _, status, expires_at) =
            lock_org_and_nominee_transfer(&txn, transfer_id, nominee_user_id, nominee_issuer)
                .await?;
        if status != "pending" {
            return Err(OrgLifecycleError::Conflict(
                "Transfer is no longer pending".into(),
            ));
        }
        let now = Utc::now();
        if expires_at <= now {
            mark_org_transfer_expired(txn, transfer_id, now).await?;
            return Err(OrgLifecycleError::Conflict(
                "Transfer invitation has expired".into(),
            ));
        }
        txn.execute_raw(sql(
            "UPDATE organization_succession_transfers
             SET status = 'declined', resolved_at = $2 WHERE id = $1",
            [transfer_id.into(), now.into()],
        ))
        .await
        .map_err(unavailable)?;
        let event = HiveDomainEvent::OrganizationSuccessionTransferDeclined(
            OrganizationSuccessionTransferDeclinedEvent::new(transfer_id, org.id, now),
        );
        record_outbox_event(&txn, &event).await?;
        txn.commit().await.map_err(unavailable)?;
        Ok(())
    }

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), OrgLifecycleError> {
        if user_id.is_nil() || issuer.trim().is_empty() {
            return Ok(());
        }
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_user_rls(&txn, user_id, issuer).await?;
        let mut org_ids = BTreeSet::new();
        for query in [
            "SELECT organization_id AS oid FROM organization_members WHERE user_id = $1 AND issuer = $2",
            "SELECT id AS oid FROM organizations WHERE owner_user_id = $1 AND (owner_issuer = $2 OR owner_issuer IS NULL)",
            "SELECT organization_id AS oid FROM organization_succession_transfers WHERE (initiator_user_id = $1 AND initiator_issuer = $2) OR (nominee_user_id = $1 AND nominee_issuer = $2)",
        ] {
            for row in txn
                .query_all_raw(sql(query, [user_id.into(), issuer.to_owned().into()]))
                .await
                .map_err(unavailable)?
            {
                org_ids.insert(col::<Uuid>(&row, "oid")?);
            }
        }
        let now = Utc::now();
        for org_id in org_ids {
            erase_single_organization_user(&txn, org_id, user_id, issuer, now).await?;
        }
        // S-11.5 / S-13 GDPR retention: scrub published succession invitation outbox payloads
        // (tagged `{"event_type":..., "data":{"nominee_user_id":...}}` envelope) immediately
        // for the erased nominee and prune published invite payloads older than 24h.
        txn.execute_raw(sql(
            "DELETE FROM public.rustycog_outbox_events
             WHERE status = 'published'
               AND event_type = 'organization_succession_transfer_invited'
               AND (payload_json->'data'->>'nominee_user_id' = $1
                    OR payload_json->>'nominee_user_id' = $1
                    OR updated_at <= $2 - INTERVAL '24 hours')",
            [user_id.to_string().into(), now.into()],
        ))
        .await
        .map_err(unavailable)?;
        txn.commit().await.map_err(unavailable)?;
        self.notify_wake().await;
        Ok(())
    }

    async fn is_organization_archived(
        &self,
        organization_id: Uuid,
    ) -> Result<bool, OrgLifecycleError> {
        if organization_id.is_nil() {
            return Err(OrgLifecycleError::NotFound);
        }
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_org_rls(&txn, organization_id).await?;
        let org = load_org_summary(&txn, organization_id, false)
            .await?
            .ok_or(OrgLifecycleError::NotFound)?;
        txn.commit().await.map_err(unavailable)?;
        Ok(org.archived_at.is_some())
    }

    async fn list_active_admins(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<OrgSuccessionCandidate>, OrgLifecycleError> {
        if organization_id.is_nil() {
            return Ok(Vec::new());
        }
        let txn = self.db.begin().await.map_err(unavailable)?;
        set_org_rls(&txn, organization_id).await?;
        let Some(org) = load_org_summary(&txn, organization_id, false).await? else {
            txn.commit().await.map_err(unavailable)?;
            return Ok(Vec::new());
        };
        let members = load_active_member_levels(&txn, organization_id).await?;
        txn.commit().await.map_err(unavailable)?;
        let mut admins = Vec::new();
        let mut seen = BTreeSet::new();
        if !org.owner_erased {
            if let Some(ref owner_iss) = org.owner_issuer {
                seen.insert((org.owner_user_id, owner_iss.clone()));
                admins.push(OrgSuccessionCandidate {
                    user_id: org.owner_user_id,
                    issuer: owner_iss.clone(),
                    display_label: None,
                    is_organization_admin: true,
                });
            }
        }
        for ((uid, iss), is_admin) in members {
            if is_admin && seen.insert((uid, iss.clone())) {
                admins.push(OrgSuccessionCandidate {
                    user_id: uid,
                    issuer: iss,
                    display_label: None,
                    is_organization_admin: true,
                });
            }
        }
        admins.sort_by_key(|c| c.user_id);
        Ok(admins)
    }
}

fn validate_org_transfer_input(
    input: &CreateOrgSuccessionTransferInput,
) -> Result<(), OrgLifecycleError> {
    if input.nominee_user_id.is_nil()
        || input.nominee_issuer.trim().is_empty()
        || input.nominee_issuer.trim() != input.initiator_issuer
    {
        return Err(OrgLifecycleError::InvalidInput(
            "Invalid nominee principal".into(),
        ));
    }
    if input.nominee_user_id == input.initiator_user_id
        && input.nominee_issuer == input.initiator_issuer
    {
        return Err(OrgLifecycleError::InvalidInput(
            "Cannot nominate yourself as successor".into(),
        ));
    }
    if let Some(email) = input.nominee_email.as_deref() {
        let trimmed = email.trim();
        let valid = !trimmed.is_empty()
            && trimmed.len() <= 254
            && trimmed.contains('@')
            && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace());
        if !valid {
            return Err(OrgLifecycleError::InvalidInput(
                "Invalid nominee email address".into(),
            ));
        }
    }
    Ok(())
}

async fn ensure_active_org_member(
    txn: &DatabaseTransaction,
    org_id: Uuid,
    nominee_user_id: Uuid,
    nominee_issuer: &str,
) -> Result<(), OrgLifecycleError> {
    let found = txn
        .query_one_raw(sql(
            "SELECT 1 FROM organization_members
             WHERE organization_id = $1 AND user_id = $2
               AND issuer = $3 AND lower(status) = 'active' LIMIT 1",
            [
                org_id.into(),
                nominee_user_id.into(),
                nominee_issuer.to_owned().into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
    if found.is_none() {
        return Err(OrgLifecycleError::InvalidInput(
            "Nominee must be an active member of this organization".into(),
        ));
    }
    Ok(())
}

async fn lock_org_and_nominee_transfer(
    txn: &DatabaseTransaction,
    transfer_id: Uuid,
    nominee_user_id: Uuid,
    nominee_issuer: &str,
) -> Result<(OrgSummaryRow, OrgTransferRole, String, DateTime<Utc>), OrgLifecycleError> {
    set_user_rls(txn, nominee_user_id, nominee_issuer).await?;
    let Some(probe) = txn
        .query_one_raw(sql(
            "SELECT organization_id FROM organization_succession_transfers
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
        return Err(OrgLifecycleError::NotFound);
    };
    let org_id: Uuid = col(&probe, "organization_id")?;
    set_org_rls(txn, org_id).await?;
    let org = load_org_summary(txn, org_id, true)
        .await?
        .ok_or(OrgLifecycleError::NotFound)?;
    let Some(row) = txn
        .query_one_raw(sql(
            "SELECT target_role, status, expires_at
             FROM organization_succession_transfers
             WHERE id = $1 AND organization_id = $2
               AND nominee_user_id = $3 AND nominee_issuer = $4 FOR UPDATE",
            [
                transfer_id.into(),
                org_id.into(),
                nominee_user_id.into(),
                nominee_issuer.to_owned().into(),
            ],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Err(OrgLifecycleError::NotFound);
    };
    let raw_role: String = col(&row, "target_role")?;
    let target_role = OrgTransferRole::parse(&raw_role).ok_or(OrgLifecycleError::Unavailable)?;
    let status: String = col(&row, "status")?;
    let expires_at: DateTime<Utc> = col(&row, "expires_at")?;
    Ok((org, target_role, status, expires_at))
}

async fn mark_org_transfer_expired(
    txn: DatabaseTransaction,
    transfer_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), OrgLifecycleError> {
    txn.execute_raw(sql(
        "UPDATE organization_succession_transfers
         SET status = 'expired', resolved_at = $2 WHERE id = $1",
        [transfer_id.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    txn.commit().await.map_err(unavailable)
}

const MAX_MANIFESTO_CASCADE_RESPONSE_BYTES: usize = 1024 * 1024;

/// Fail-closed default Manifesto archive cascade client used when no peer is configured.
#[derive(Debug, Default)]
pub struct UnavailableManifestoOrgArchiveClient;

#[async_trait]
impl ManifestoOrgArchiveClient for UnavailableManifestoOrgArchiveClient {
    async fn archive_organization_projects(
        &self,
        _organization_id: Uuid,
        _actor_user_id: Uuid,
        _actor_issuer: &str,
    ) -> Result<Vec<Uuid>, OrgLifecycleError> {
        Err(OrgLifecycleError::CascadeUnavailable)
    }
}

/// Standalone HTTP client invoking Manifesto's internal organization-project archive cascade.
pub struct HttpManifestoOrgArchiveClient {
    base_url: String,
    http: reqwest::Client,
}

#[derive(serde::Serialize)]
struct ArchiveProjectsRequest<'a> {
    actor_user_id: Uuid,
    actor_issuer: &'a str,
}

#[derive(serde::Deserialize)]
struct ArchiveProjectsResponse {
    disabled_project_ids: Vec<Uuid>,
}

impl HttpManifestoOrgArchiveClient {
    /// Build a standalone Manifesto peer client with bounded timeout and optional mTLS.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError::CascadeUnavailable`] if client configuration fails.
    pub fn new(
        base_url: &str,
        timeout_secs: u64,
        ca_file: Option<&str>,
        client_cert_file: Option<&str>,
        client_key_file: Option<&str>,
    ) -> Result<Self, OrgLifecycleError> {
        let trimmed = base_url.trim().trim_end_matches('/');
        let parsed =
            reqwest::Url::parse(trimmed).map_err(|_| OrgLifecycleError::CascadeUnavailable)?;
        let loopback = matches!(
            parsed.host_str(),
            Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
        );
        let require_https = match parsed.scheme() {
            "https" => true,
            "http" if loopback => false,
            _ => return Err(OrgLifecycleError::CascadeUnavailable),
        };
        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(timeout_secs.clamp(1, 5)))
            .redirect(reqwest::redirect::Policy::none());
        if require_https {
            builder = builder.https_only(true);
        }
        if let Some(ca_path) = ca_file.filter(|s| !s.trim().is_empty()) {
            let bytes =
                std::fs::read(ca_path).map_err(|_| OrgLifecycleError::CascadeUnavailable)?;
            let certs = reqwest::Certificate::from_pem_bundle(&bytes)
                .map_err(|_| OrgLifecycleError::CascadeUnavailable)?;
            if certs.is_empty() {
                return Err(OrgLifecycleError::CascadeUnavailable);
            }
            builder = builder.tls_built_in_root_certs(false);
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        if let (Some(cert_path), Some(key_path)) = (
            client_cert_file.filter(|s| !s.trim().is_empty()),
            client_key_file.filter(|s| !s.trim().is_empty()),
        ) {
            let mut combined =
                std::fs::read(cert_path).map_err(|_| OrgLifecycleError::CascadeUnavailable)?;
            combined.push(b'\n');
            combined.extend(
                std::fs::read(key_path).map_err(|_| OrgLifecycleError::CascadeUnavailable)?,
            );
            let identity = reqwest::Identity::from_pem(&combined)
                .map_err(|_| OrgLifecycleError::CascadeUnavailable)?;
            builder = builder.identity(identity);
        }
        let http = builder
            .build()
            .map_err(|_| OrgLifecycleError::CascadeUnavailable)?;
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            http,
        })
    }
}

#[async_trait]
impl ManifestoOrgArchiveClient for HttpManifestoOrgArchiveClient {
    async fn archive_organization_projects(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<Vec<Uuid>, OrgLifecycleError> {
        let url = format!(
            "{}/manifesto/internal/account-lifecycle/v1/organizations/{organization_id}/archive-projects",
            self.base_url
        );
        let mut resp = self
            .http
            .post(url)
            .json(&ArchiveProjectsRequest {
                actor_user_id,
                actor_issuer,
            })
            .send()
            .await
            .map_err(|_| OrgLifecycleError::CascadeUnavailable)?;
        if !resp.status().is_success()
            || resp
                .content_length()
                .is_some_and(|len| len > MAX_MANIFESTO_CASCADE_RESPONSE_BYTES as u64)
        {
            return Err(OrgLifecycleError::CascadeUnavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|_| OrgLifecycleError::CascadeUnavailable)?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_MANIFESTO_CASCADE_RESPONSE_BYTES {
                return Err(OrgLifecycleError::CascadeUnavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        let body: ArchiveProjectsResponse =
            serde_json::from_slice(&bytes).map_err(|_| OrgLifecycleError::CascadeUnavailable)?;
        Ok(body.disabled_project_ids)
    }
}

#[cfg(test)]
mod tests {
    use super::{HttpManifestoOrgArchiveClient, UnavailableManifestoOrgArchiveClient};
    use hive_domain::port::account_lifecycle::{ManifestoOrgArchiveClient, OrgLifecycleError};
    use serde_json::json;
    use uuid::Uuid;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn unavailable_client_and_invalid_http_client_configs_fail_closed() {
        let org_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        assert_eq!(
            UnavailableManifestoOrgArchiveClient
                .archive_organization_projects(org_id, actor_id, "https://iam.test")
                .await
                .unwrap_err(),
            OrgLifecycleError::CascadeUnavailable
        );
        assert!(HttpManifestoOrgArchiveClient::new("not a url", 2, None, None, None).is_err());
        assert!(HttpManifestoOrgArchiveClient::new(
            "http://remote.example:8443",
            2,
            None,
            None,
            None
        )
        .is_err());
        assert!(HttpManifestoOrgArchiveClient::new(
            "http://127.0.0.1:8443",
            2,
            Some("/nonexistent/ca.pem"),
            None,
            None,
        )
        .is_err());
        assert!(HttpManifestoOrgArchiveClient::new(
            "http://127.0.0.1:8443",
            2,
            None,
            Some("/nonexistent/cert.pem"),
            Some("/nonexistent/key.pem"),
        )
        .is_err());
    }

    #[tokio::test]
    async fn http_manifesto_cascade_client_parses_success_and_rejects_errors() {
        let server = MockServer::start().await;
        let org_id = Uuid::new_v4();
        let proj_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let endpoint = format!(
            "/manifesto/internal/account-lifecycle/v1/organizations/{org_id}/archive-projects"
        );

        Mock::given(method("POST"))
            .and(path(endpoint.as_str()))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "disabled_project_ids": [proj_id] })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let client =
            HttpManifestoOrgArchiveClient::new(&server.uri(), 3, None, None, None).expect("client");
        let ids = client
            .archive_organization_projects(org_id, actor_id, "https://iam.test")
            .await
            .expect("cascade ok");
        assert_eq!(ids, vec![proj_id]);

        server.reset().await;
        Mock::given(method("POST"))
            .and(path(endpoint.as_str()))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        assert_eq!(
            client
                .archive_organization_projects(org_id, actor_id, "https://iam.test")
                .await
                .unwrap_err(),
            OrgLifecycleError::CascadeUnavailable
        );

        server.reset().await;
        Mock::given(method("POST"))
            .and(path(endpoint.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_string("{bad-json"))
            .mount(&server)
            .await;
        assert_eq!(
            client
                .archive_organization_projects(org_id, actor_id, "https://iam.test")
                .await
                .unwrap_err(),
            OrgLifecycleError::CascadeUnavailable
        );
    }

    #[test]
    fn http_manifesto_cascade_client_accepts_valid_rustls_mtls_pem_and_rejects_empty_ca() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).expect("cert");
        let ca_path = dir.path().join("ca.crt");
        let cert_path = dir.path().join("client.crt");
        let key_path = dir.path().join("client.key");
        let empty_ca = dir.path().join("empty.crt");
        std::fs::write(&ca_path, cert.cert.pem()).expect("ca");
        std::fs::write(&cert_path, cert.cert.pem()).expect("cert");
        std::fs::write(&key_path, cert.key_pair.serialize_pem()).expect("key");
        std::fs::write(&empty_ca, b"").expect("empty");

        assert!(HttpManifestoOrgArchiveClient::new(
            "https://manifesto.internal:8443",
            3,
            Some(ca_path.to_str().expect("ca")),
            Some(cert_path.to_str().expect("cert")),
            Some(key_path.to_str().expect("key")),
        )
        .is_ok());
        assert!(HttpManifestoOrgArchiveClient::new(
            "https://manifesto.internal:8443",
            3,
            Some(empty_ca.to_str().expect("empty")),
            None,
            None,
        )
        .is_err());
    }
}
