//! STORY-016 project contributions, private-material author ledger, and definitive erasure SQL operations (ADR 0425).

use chrono::{DateTime, Utc};
use manifesto_domain::port::repository::account_lifecycle::{
    ContributionAttachmentView, ContributionKind, CreateContributionInput, CustodyPurgeBatch,
    PrivateMaterialAuthorEntry, ProjectContributionView, ProjectLifecycleError,
    DELETED_ACCOUNT_LABEL, DELETED_MESSAGE_LABEL,
};
use manifesto_events::{ManifestoDomainEvent, MemberRemovedEvent};
use rustycog::events::DomainEvent;
use rustycog::outbox::OutboxRecorder;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait as _};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

use crate::authorization::{Change, Focus};

use super::{col, set_project_owner_rls, sql, unavailable};

async fn scope_project(
    txn: &DatabaseTransaction,
    project_id: Uuid,
) -> Result<(), ProjectLifecycleError> {
    tenant_vault::set_project_scope(txn, project_id)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)
}

async fn scope_org(txn: &DatabaseTransaction, org_id: Uuid) -> Result<(), ProjectLifecycleError> {
    tenant_vault::set_org_scope(txn, org_id)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)
}

async fn scope_user(
    txn: &DatabaseTransaction,
    user_id: Uuid,
    issuer: &str,
) -> Result<(), ProjectLifecycleError> {
    tenant_vault::set_rls_setting(txn, "app.current_user_id", &user_id.to_string())
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    tenant_vault::set_rls_setting(txn, "app.current_issuer", issuer)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)
}

async fn load_attachments_by_contribution(
    txn: &DatabaseTransaction,
    project_id: Uuid,
) -> Result<BTreeMap<Uuid, Vec<ContributionAttachmentView>>, ProjectLifecycleError> {
    let rows = txn
        .query_all_raw(sql(
            "SELECT id, contribution_id, file_name, content_type, octet_length(content_bytes)::bigint AS sz
             FROM project_contribution_attachments
             WHERE project_id = $1 ORDER BY created_at ASC, id ASC",
            [project_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    let mut map: BTreeMap<Uuid, Vec<ContributionAttachmentView>> = BTreeMap::new();
    for row in rows {
        let cid: Uuid = col(&row, "contribution_id")?;
        let sz: i64 = col(&row, "sz")?;
        map.entry(cid)
            .or_default()
            .push(ContributionAttachmentView {
                id: col(&row, "id")?,
                file_name: col(&row, "file_name")?,
                content_type: col(&row, "content_type")?,
                size_bytes: usize::try_from(sz).unwrap_or(0),
            });
    }
    Ok(map)
}

async fn load_attachments_for_single_contribution(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    contribution_id: Uuid,
) -> Result<Vec<ContributionAttachmentView>, ProjectLifecycleError> {
    let rows = txn
        .query_all_raw(sql(
            "SELECT id, file_name, content_type, octet_length(content_bytes)::bigint AS sz
             FROM project_contribution_attachments
             WHERE project_id = $1 AND contribution_id = $2
             ORDER BY created_at ASC, id ASC",
            [project_id.into(), contribution_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let sz: i64 = col(&row, "sz")?;
        out.push(ContributionAttachmentView {
            id: col(&row, "id")?,
            file_name: col(&row, "file_name")?,
            content_type: col(&row, "content_type")?,
            size_bytes: usize::try_from(sz).unwrap_or(0),
        });
    }
    Ok(out)
}

fn map_contribution_row(
    row: &sea_orm::QueryResult,
    attachments: Vec<ContributionAttachmentView>,
) -> Result<ProjectContributionView, ProjectLifecycleError> {
    let raw_kind: String = col(row, "kind")?;
    let deleted_placeholder: bool = col(row, "deleted_placeholder")?;
    let raw_body: String = col(row, "body")?;
    let body = if deleted_placeholder {
        DELETED_MESSAGE_LABEL.to_owned()
    } else {
        raw_body
    };
    Ok(ProjectContributionView {
        id: col(row, "id")?,
        project_id: col(row, "project_id")?,
        kind: ContributionKind::parse(&raw_kind).unwrap_or(ContributionKind::Message),
        parent_id: col(row, "parent_id")?,
        author_user_id: if deleted_placeholder {
            None
        } else {
            col(row, "author_user_id")?
        },
        author_display_label: if deleted_placeholder {
            None
        } else {
            col(row, "author_display_label")?
        },
        co_author_user_ids: if deleted_placeholder {
            Vec::new()
        } else {
            col::<Vec<Uuid>>(row, "co_author_user_ids")?
        },
        title: if deleted_placeholder {
            None
        } else {
            col(row, "title")?
        },
        body,
        deleted_placeholder,
        anonymized: col(row, "anonymized")?,
        attachments: if deleted_placeholder {
            Vec::new()
        } else {
            attachments
        },
        created_at: col(row, "created_at")?,
        updated_at: col(row, "updated_at")?,
        incorporated_at: col(row, "incorporated_at")?,
    })
}

pub(super) async fn list_contributions(
    db: &DatabaseConnection,
    project_id: Uuid,
) -> Result<Vec<ProjectContributionView>, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    scope_project(&txn, project_id).await?;
    let mut attachments = load_attachments_by_contribution(&txn, project_id).await?;
    let rows = txn
        .query_all_raw(sql(
            "SELECT id, project_id, kind, parent_id, author_user_id, author_display_label,
                    co_author_user_ids, title, body, deleted_placeholder, anonymized,
                    created_at, updated_at, incorporated_at
             FROM project_contributions
             WHERE project_id = $1
             ORDER BY created_at ASC, id ASC",
            [project_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    txn.commit().await.map_err(unavailable)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id: Uuid = col(&row, "id")?;
        let att = attachments.remove(&id).unwrap_or_default();
        out.push(map_contribution_row(&row, att)?);
    }
    Ok(out)
}

fn validate_create_contribution(
    input: &CreateContributionInput,
) -> Result<(), ProjectLifecycleError> {
    if input.body.trim().is_empty() || input.body.len() > 32_768 {
        return Err(ProjectLifecycleError::InvalidInput(
            "Contribution body must be between 1 and 32768 bytes".into(),
        ));
    }
    if input.kind == ContributionKind::Incorporated {
        return Err(ProjectLifecycleError::InvalidInput(
            "Use the incorporate action to promote a draft or proposal".into(),
        ));
    }
    if input.author_display_label.as_deref().is_some_and(|label| {
        let normalized = label.trim();
        normalized.eq_ignore_ascii_case(DELETED_ACCOUNT_LABEL)
            || normalized.eq_ignore_ascii_case(DELETED_MESSAGE_LABEL)
    }) {
        return Err(ProjectLifecycleError::InvalidInput(
            "Reserved author display label".into(),
        ));
    }
    Ok(())
}

async fn insert_contribution_attachments(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    contribution_id: Uuid,
    author_user_id: Uuid,
    author_issuer: &str,
    attachments: Vec<
        manifesto_domain::port::repository::account_lifecycle::CreateContributionAttachmentInput,
    >,
    now: DateTime<Utc>,
) -> Result<Vec<ContributionAttachmentView>, ProjectLifecycleError> {
    let mut views = Vec::with_capacity(attachments.len());
    for att in attachments {
        let att_id = Uuid::new_v4();
        let size_bytes = att.content_bytes.len();
        txn.execute_raw(sql(
            "INSERT INTO project_contribution_attachments
                (id, project_id, contribution_id, author_user_id, author_issuer,
                 file_name, content_type, content_bytes, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            [
                att_id.into(),
                project_id.into(),
                contribution_id.into(),
                author_user_id.into(),
                author_issuer.to_owned().into(),
                att.file_name.clone().into(),
                att.content_type.clone().into(),
                att.content_bytes.into(),
                now.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        views.push(ContributionAttachmentView {
            id: att_id,
            file_name: att.file_name,
            content_type: att.content_type,
            size_bytes,
        });
    }
    Ok(views)
}

pub(super) async fn create_contribution(
    db: &DatabaseConnection,
    input: CreateContributionInput,
) -> Result<ProjectContributionView, ProjectLifecycleError> {
    validate_create_contribution(&input)?;
    let txn = db.begin().await.map_err(unavailable)?;
    scope_project(&txn, input.project_id).await?;
    if let Some(parent_id) = input.parent_id {
        let parent_exists = txn
            .query_one_raw(sql(
                "SELECT 1 FROM project_contributions
                 WHERE id = $1 AND project_id = $2 LIMIT 1",
                [parent_id.into(), input.project_id.into()],
            ))
            .await
            .map_err(unavailable)?
            .is_some();
        if !parent_exists {
            return Err(ProjectLifecycleError::InvalidInput(
                "Parent contribution does not belong to this project".into(),
            ));
        }
    }
    let id = Uuid::new_v4();
    let now = Utc::now();
    let co_authors: Vec<Uuid> = input
        .co_author_user_ids
        .into_iter()
        .filter(|uid| !uid.is_nil() && *uid != input.author_user_id)
        .collect();
    txn.execute_raw(sql(
        "INSERT INTO project_contributions
            (id, project_id, kind, parent_id, author_user_id, author_issuer,
             author_display_label, co_author_user_ids, title, body,
             deleted_placeholder, anonymized, created_at, updated_at, incorporated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, FALSE, FALSE, $11, $11, NULL)",
        [
            id.into(),
            input.project_id.into(),
            input.kind.as_str().to_owned().into(),
            input.parent_id.into(),
            input.author_user_id.into(),
            input.author_issuer.clone().into(),
            input.author_display_label.clone().into(),
            co_authors.clone().into(),
            input.title.clone().into(),
            input.body.clone().into(),
            now.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    let attachment_views = insert_contribution_attachments(
        &txn,
        input.project_id,
        id,
        input.author_user_id,
        &input.author_issuer,
        input.attachments,
        now,
    )
    .await?;
    txn.commit().await.map_err(unavailable)?;
    Ok(ProjectContributionView {
        id,
        project_id: input.project_id,
        kind: input.kind,
        parent_id: input.parent_id,
        author_user_id: Some(input.author_user_id),
        author_display_label: input.author_display_label,
        co_author_user_ids: co_authors,
        title: input.title,
        body: input.body,
        deleted_placeholder: false,
        anonymized: false,
        attachments: attachment_views,
        created_at: now,
        updated_at: now,
        incorporated_at: None,
    })
}

pub(super) async fn incorporate_contribution(
    db: &DatabaseConnection,
    project_id: Uuid,
    contribution_id: Uuid,
) -> Result<ProjectContributionView, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    scope_project(&txn, project_id).await?;
    let now = Utc::now();
    let Some(row) = txn
        .query_one_raw(sql(
            "UPDATE project_contributions
             SET kind = 'incorporated', incorporated_at = COALESCE(incorporated_at, $3), updated_at = $3
             WHERE id = $1 AND project_id = $2 AND NOT deleted_placeholder
             RETURNING id, project_id, kind, parent_id, author_user_id, author_display_label,
                       co_author_user_ids, title, body, deleted_placeholder, anonymized,
                       created_at, updated_at, incorporated_at",
            [contribution_id.into(), project_id.into(), now.into()],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Err(ProjectLifecycleError::NotFound);
    };
    let attachments =
        load_attachments_for_single_contribution(&txn, project_id, contribution_id).await?;
    txn.commit().await.map_err(unavailable)?;
    map_contribution_row(&row, attachments)
}

pub(super) async fn record_private_material_authors(
    db: &DatabaseConnection,
    entries: &[PrivateMaterialAuthorEntry],
) -> Result<(), ProjectLifecycleError> {
    if entries.is_empty() {
        return Ok(());
    }
    let txn = db.begin().await.map_err(unavailable)?;
    for entry in entries {
        scope_project(&txn, entry.project_id).await?;
        txn.execute_raw(sql(
            "INSERT INTO manifesto_private_material_authors
                (record_id, organization_id, project_id, revision, kind, parent_record_id, author_user_id, author_issuer)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (record_id) DO NOTHING",
            [
                entry.record_id.into(),
                entry.organization_id.into(),
                entry.project_id.into(),
                entry.revision.into(),
                entry.kind.clone().into(),
                entry.parent_record_id.into(),
                entry.author_user_id.into(),
                entry.author_issuer.clone().into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
    }
    txn.commit().await.map_err(unavailable)?;
    Ok(())
}

pub(super) async fn is_private_material_erased(
    db: &DatabaseConnection,
    project_id: Uuid,
    record_id: Uuid,
) -> Result<bool, ProjectLifecycleError> {
    let txn = db.begin().await.map_err(unavailable)?;
    scope_project(&txn, project_id).await?;
    let erased = txn
        .query_one_raw(sql(
            "SELECT erased_at FROM manifesto_private_material_authors
             WHERE project_id = $1 AND record_id = $2",
            [project_id.into(), record_id.into()],
        ))
        .await
        .map_err(unavailable)?
        .and_then(|row| row.try_get::<Option<DateTime<Utc>>>("", "erased_at").ok())
        .flatten()
        .is_some();
    txn.commit().await.map_err(unavailable)?;
    Ok(erased)
}

async fn erase_project_contributions(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    user_id: Uuid,
    issuer: &str,
    now: DateTime<Utc>,
) -> Result<(), ProjectLifecycleError> {
    scope_project(txn, project_id).await?;
    // 1) Delete solo unincorporated drafts/proposals (zero co-authors and no other-user replies)
    //    BEFORE anonymizing messages so the author's own reply never blocks draft deletion.
    txn.execute_raw(sql(
        "DELETE FROM project_contributions c
         WHERE c.project_id = $1
           AND c.kind IN ('draft', 'proposal')
           AND c.author_user_id = $2 AND c.author_issuer = $3
           AND cardinality(c.co_author_user_ids) = 0
           AND NOT EXISTS (
               SELECT 1 FROM project_contributions r
               WHERE r.project_id = $1 AND r.parent_id = c.id
                 AND (r.author_user_id IS DISTINCT FROM $2 OR r.author_issuer IS DISTINCT FROM $3)
           )",
        [project_id.into(), user_id.into(), issuer.to_owned().into()],
    ))
    .await
    .map_err(unavailable)?;
    // 2) Messages: delete attachments, scrub title/body/co-authors/attribution, set deleted_placeholder.
    txn.execute_raw(sql(
        "DELETE FROM project_contribution_attachments
         WHERE project_id = $1 AND author_user_id = $2 AND author_issuer = $3
           AND contribution_id IN (
               SELECT id FROM project_contributions
               WHERE project_id = $1 AND kind = 'message'
                 AND author_user_id = $2 AND author_issuer = $3
           )",
        [project_id.into(), user_id.into(), issuer.to_owned().into()],
    ))
    .await
    .map_err(unavailable)?;
    txn.execute_raw(sql(
        "UPDATE project_contributions
         SET title = NULL, body = '', co_author_user_ids = ARRAY[]::uuid[],
             author_user_id = NULL, author_issuer = NULL,
             author_display_label = NULL, deleted_placeholder = TRUE, updated_at = $4
         WHERE project_id = $1 AND kind = 'message'
           AND author_user_id = $2 AND author_issuer = $3",
        [
            project_id.into(),
            user_id.into(),
            issuer.to_owned().into(),
            now.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    // 3) Remaining co-authored/replied drafts & incorporated shared work: keep verbatim,
    //    never set anonymized=true, strip identifying author fields, label "Deleted account".
    txn.execute_raw(sql(
        "UPDATE project_contributions
         SET author_user_id = NULL, author_issuer = NULL,
             author_display_label = $4, anonymized = FALSE, updated_at = $5
         WHERE project_id = $1 AND author_user_id = $2 AND author_issuer = $3
           AND kind IN ('draft', 'proposal', 'incorporated')",
        [
            project_id.into(),
            user_id.into(),
            issuer.to_owned().into(),
            DELETED_ACCOUNT_LABEL.to_owned().into(),
            now.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    // 4) Scrub identifying author columns on surviving attachments of retained contributions.
    txn.execute_raw(sql(
        "UPDATE project_contribution_attachments
         SET author_user_id = NULL, author_issuer = NULL
         WHERE project_id = $1 AND author_user_id = $2 AND author_issuer = $3",
        [project_id.into(), user_id.into(), issuer.to_owned().into()],
    ))
    .await
    .map_err(unavailable)?;
    // 5) Remove erased user from co-author arrays (GIN-indexable @> predicate).
    txn.execute_raw(sql(
        "UPDATE project_contributions
         SET co_author_user_ids = array_remove(co_author_user_ids, $2), updated_at = $3
         WHERE project_id = $1 AND co_author_user_ids @> ARRAY[$2]::uuid[]",
        [project_id.into(), user_id.into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    Ok(())
}

async fn mark_project_erasure_flags(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    user_id: Uuid,
    issuer: &str,
    now: DateTime<Utc>,
) -> Result<(), ProjectLifecycleError> {
    // Canonical lock order: lock parent projects row BEFORE child transfers & memberships.
    let Some(proj) = txn
        .query_one_raw(sql(
            "SELECT owner_type, owner_id, created_by, archived_by_user_id, archived_by_issuer
             FROM projects WHERE id = $1 FOR UPDATE",
            [project_id.into()],
        ))
        .await
        .map_err(unavailable)?
    else {
        return Ok(());
    };
    let owner_type: String = col(&proj, "owner_type")?;
    let owner_id: Uuid = col(&proj, "owner_id")?;
    let created_by: Uuid = col(&proj, "created_by")?;
    let archived_by_uid: Option<Uuid> = col(&proj, "archived_by_user_id")?;
    let archived_by_iss: Option<String> = col(&proj, "archived_by_issuer")?;
    let mark_owner_erased = owner_type == "personal" && owner_id == user_id;
    let mark_creator_erased = created_by == user_id;
    let clear_archived_by =
        archived_by_uid == Some(user_id) && archived_by_iss.as_deref() == Some(issuer);
    if mark_owner_erased || mark_creator_erased || clear_archived_by {
        set_project_owner_rls(txn, project_id, &owner_type, owner_id).await?;
        txn.execute_raw(sql(
            "UPDATE projects
             SET owner_erased = owner_erased OR $2,
                 created_by_erased = created_by_erased OR $3,
                 archived_by_user_id = CASE WHEN $4 THEN NULL ELSE archived_by_user_id END,
                 archived_by_issuer = CASE WHEN $4 THEN NULL ELSE archived_by_issuer END,
                 updated_at = $5
             WHERE id = $1",
            [
                project_id.into(),
                mark_owner_erased.into(),
                mark_creator_erased.into(),
                clear_archived_by.into(),
                now.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
    }
    Ok(())
}

async fn erase_project_membership_and_transfers(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    user_id: Uuid,
    issuer: &str,
    now: DateTime<Utc>,
) -> Result<(), ProjectLifecycleError> {
    scope_project(txn, project_id).await?;
    mark_project_erasure_flags(txn, project_id, user_id, issuer, now).await?;
    txn.execute_raw(sql(
        "UPDATE project_succession_transfers
         SET initiator_user_id = NULL, initiator_issuer = NULL
         WHERE project_id = $1 AND initiator_user_id = $2 AND initiator_issuer = $3",
        [project_id.into(), user_id.into(), issuer.to_owned().into()],
    ))
    .await
    .map_err(unavailable)?;
    txn.execute_raw(sql(
        "UPDATE project_succession_transfers
         SET nominee_email = NULL,
             status = CASE WHEN status = 'pending' THEN 'cancelled' ELSE status END,
             resolved_at = CASE WHEN status = 'pending' THEN $4 ELSE resolved_at END
         WHERE project_id = $1 AND nominee_user_id = $2 AND nominee_issuer = $3",
        [
            project_id.into(),
            user_id.into(),
            issuer.to_owned().into(),
            now.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    let member_row = txn
        .query_one_raw(sql(
            "SELECT id FROM project_members
             WHERE project_id = $1 AND user_id = $2 AND removed_at IS NULL FOR UPDATE",
            [project_id.into(), user_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    if let Some(member_row) = member_row {
        let member_id: Uuid = col(&member_row, "id")?;
        let authz = Change::capture(txn, project_id, Focus::Account(user_id))
            .await
            .map_err(|_| ProjectLifecycleError::Unavailable)?;
        txn.execute_raw(sql(
            "UPDATE project_members
             SET is_owner = FALSE, removed_at = $3
             WHERE project_id = $1 AND user_id = $2 AND removed_at IS NULL",
            [project_id.into(), user_id.into(), now.into()],
        ))
        .await
        .map_err(unavailable)?;
        let event: Box<dyn DomainEvent> = ManifestoDomainEvent::MemberRemoved(
            MemberRemovedEvent::new(project_id, member_id, user_id, user_id, now),
        )
        .into();
        authz
            .record(txn, &OutboxRecorder::new(), &[event])
            .await
            .map_err(|_| ProjectLifecycleError::Unavailable)?;
    }
    Ok(())
}

pub(super) async fn list_unerased_private_materials(
    db: &DatabaseConnection,
    user_id: Uuid,
    issuer: &str,
) -> Result<Vec<CustodyPurgeBatch>, ProjectLifecycleError> {
    if user_id.is_nil() || issuer.trim().is_empty() {
        return Ok(Vec::new());
    }
    let txn = db.begin().await.map_err(unavailable)?;
    scope_user(&txn, user_id, issuer).await?;
    let rows = txn
        .query_all_raw(sql(
            "SELECT record_id, organization_id, project_id, revision
             FROM manifesto_private_material_authors
             WHERE author_user_id = $1 AND author_issuer = $2 AND erased_at IS NULL",
            [user_id.into(), issuer.to_owned().into()],
        ))
        .await
        .map_err(unavailable)?;
    txn.commit().await.map_err(unavailable)?;
    let mut grouped: BTreeMap<(Uuid, Uuid, i64), Vec<Uuid>> = BTreeMap::new();
    for row in rows {
        let record_id: Uuid = col(&row, "record_id")?;
        let organization_id: Uuid = col(&row, "organization_id")?;
        let project_id: Uuid = col(&row, "project_id")?;
        let revision: i64 = col(&row, "revision")?;
        grouped
            .entry((organization_id, project_id, revision))
            .or_default()
            .push(record_id);
    }
    Ok(grouped
        .into_iter()
        .map(
            |((organization_id, project_id, revision), record_ids)| CustodyPurgeBatch {
                organization_id,
                project_id,
                revision,
                record_ids,
            },
        )
        .collect())
}

pub(super) async fn mark_private_materials_erased(
    db: &DatabaseConnection,
    organization_id: Uuid,
    project_id: Uuid,
    record_ids: &[Uuid],
) -> Result<(), ProjectLifecycleError> {
    if record_ids.is_empty() {
        return Ok(());
    }
    let txn = db.begin().await.map_err(unavailable)?;
    scope_project(&txn, project_id).await?;
    scope_org(&txn, organization_id).await?;
    let now = Utc::now();
    let ids: Vec<Uuid> = record_ids.to_vec();
    txn.execute_raw(sql(
        "UPDATE manifesto_private_material_authors
         SET author_user_id = NULL, author_issuer = NULL, erased_at = $3
         WHERE project_id = $1 AND record_id = ANY($2)",
        [project_id.into(), ids.clone().into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    txn.execute_raw(sql(
        "DELETE FROM manifesto_custody_deliveries
         WHERE organization_id = $1 AND record_id = ANY($2)",
        [organization_id.into(), ids.into()],
    ))
    .await
    .map_err(unavailable)?;
    txn.commit().await.map_err(unavailable)?;
    Ok(())
}

pub(super) async fn apply_account_erasure(
    db: &DatabaseConnection,
    user_id: Uuid,
    issuer: &str,
) -> Result<(), ProjectLifecycleError> {
    if user_id.is_nil() || issuer.trim().is_empty() {
        return Ok(());
    }
    let txn = db.begin().await.map_err(unavailable)?;
    scope_user(&txn, user_id, issuer).await?;
    let mut project_ids = BTreeSet::new();
    for query in [
        "SELECT project_id AS pid FROM project_members WHERE user_id = $1",
        "SELECT id AS pid FROM projects WHERE owner_type = 'personal' AND owner_id = $1",
        "SELECT project_id AS pid FROM project_succession_transfers WHERE (initiator_user_id = $1 AND initiator_issuer = $2) OR (nominee_user_id = $1 AND nominee_issuer = $2)",
        "SELECT project_id AS pid FROM project_contributions WHERE (author_user_id = $1 AND author_issuer = $2) OR co_author_user_ids @> ARRAY[$1]::uuid[]",
    ] {
        let rows = if query.contains("$2") {
            txn.query_all_raw(sql(query, [user_id.into(), issuer.to_owned().into()]))
                .await
                .map_err(unavailable)?
        } else {
            txn.query_all_raw(sql(query, [user_id.into()]))
                .await
                .map_err(unavailable)?
        };
        for row in rows {
            project_ids.insert(col::<Uuid>(&row, "pid")?);
        }
    }
    for row in txn
        .query_all_raw(sql(
            "SELECT project_id FROM public.list_creator_project_ids($1)",
            [user_id.into()],
        ))
        .await
        .map_err(unavailable)?
    {
        project_ids.insert(col::<Uuid>(&row, "project_id")?);
    }
    for row in txn
        .query_all_raw(sql(
            "SELECT project_id FROM public.list_archived_by_project_ids($1, $2)",
            [user_id.into(), issuer.to_owned().into()],
        ))
        .await
        .map_err(unavailable)?
    {
        project_ids.insert(col::<Uuid>(&row, "project_id")?);
    }
    let now = Utc::now();
    for pid in project_ids {
        erase_project_contributions(&txn, pid, user_id, issuer, now).await?;
        erase_project_membership_and_transfers(&txn, pid, user_id, issuer, now).await?;
    }
    // S-11.5 / S-13 GDPR retention: scrub published succession invitation outbox payloads
    // (tagged `{"event_type":..., "data":{"nominee_user_id":...}}` envelope) immediately
    // for the erased nominee and prune published invite payloads older than 24h.
    txn.execute_raw(sql(
        "DELETE FROM public.rustycog_outbox_events
         WHERE status = 'published'
           AND event_type = 'project_succession_transfer_invited'
           AND (payload_json->'data'->>'nominee_user_id' = $1
                OR payload_json->>'nominee_user_id' = $1
                OR updated_at <= $2 - INTERVAL '24 hours')",
        [user_id.to_string().into(), now.into()],
    ))
    .await
    .map_err(unavailable)?;
    txn.commit().await.map_err(unavailable)?;
    Ok(())
}
