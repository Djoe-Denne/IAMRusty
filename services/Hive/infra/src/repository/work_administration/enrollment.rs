use async_trait::async_trait;
use hive_domain::port::repository::directory_enrollment::{
    DirectoryEnrollmentRepository, EnrollmentError, EnrollmentPhase, EnrollmentReceipt,
    EnrollmentRequest, IamFenceAcknowledgement,
};
use rustycog::permission::PrincipalRef;
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, DbBackend, QueryResult, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::WriterAdministration;

mod policy;

const INTENT_V1: &[u8] = b"hive.directory-enrollment.intent.v1\0";

fn unavailable<T>(_: T) -> EnrollmentError {
    EnrollmentError::Unavailable
}

fn transcript(request: EnrollmentRequest, actor: &PrincipalRef) -> Vec<u8> {
    // Fixed-width fields, then the exact bounded issuer to the end of the hash.
    let mut bytes = Vec::with_capacity(INTENT_V1.len() + 5 * 16 + 8 + actor.issuer.len());
    bytes.extend_from_slice(INTENT_V1);
    for id in [
        request.organization_id,
        request.enrollment_id,
        actor.subject,
        request.profile_id,
        request.binding_id,
    ] {
        bytes.extend_from_slice(id.as_bytes());
    }
    bytes.extend_from_slice(&request.expected_revision.to_be_bytes());
    bytes.extend_from_slice(actor.issuer.as_bytes());
    bytes
}

impl WriterAdministration {
    pub(super) async fn enrollment_transaction(
        &self,
        organization: Uuid,
    ) -> Result<DatabaseTransaction, EnrollmentError> {
        if organization.is_nil() {
            return Err(EnrollmentError::Denied);
        }
        let tx = self.0.begin().await.map_err(unavailable)?;
        tx.execute_unprepared(
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED;
             SET LOCAL lock_timeout = '2000ms'; SET LOCAL statement_timeout = '2500ms'",
        )
        .await
        .map_err(unavailable)?;
        if tenant_vault::set_org_scope(&tx, organization)
            .await
            .is_err()
        {
            let _ = tx.rollback().await;
            return Err(EnrollmentError::Unavailable);
        }
        Ok(tx)
    }

    async fn read_pending_receipt(
        &self,
        organization: Uuid,
    ) -> Result<Option<EnrollmentReceipt>, EnrollmentError> {
        let tx = self.enrollment_transaction(organization).await?;
        // One writer snapshot is enough for a read. A concurrent exact close
        // is safe to replay; acknowledgement still takes the organization lock.
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT o.directory_managed,e.enrollment_id,e.intent_fingerprint,e.phase
                 FROM organizations o LEFT JOIN hive_directory_enrollments e
                   ON e.organization_id=o.id WHERE o.id=$1",
                [organization.into()],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(EnrollmentError::Denied)?;
        let managed: Option<bool> = row.try_get("", "directory_managed").map_err(unavailable)?;
        let enrollment: Option<Uuid> = row.try_get("", "enrollment_id").map_err(unavailable)?;
        let receipt = if managed.is_none() && enrollment.is_some() {
            Some(decode_receipt(&row, organization)?)
        } else {
            None
        };
        tx.commit().await.map_err(unavailable)?;
        Ok(receipt)
    }
}

#[async_trait]
impl DirectoryEnrollmentRepository for WriterAdministration {
    async fn reserve_enrollment(
        &self,
        actor: &PrincipalRef,
        request: EnrollmentRequest,
    ) -> Result<EnrollmentReceipt, EnrollmentError> {
        if actor.validate().is_err()
            || [
                actor.subject,
                request.organization_id,
                request.enrollment_id,
                request.profile_id,
                request.binding_id,
            ]
            .iter()
            .any(Uuid::is_nil)
        {
            return Err(EnrollmentError::Denied);
        }
        let tx = self.enrollment_transaction(request.organization_id).await?;
        let managed = lock_organization(&tx, request.organization_id).await?;
        lock_grant(&tx, request.organization_id, actor).await?;
        if request.expected_revision != 0 {
            return Err(EnrollmentError::Conflict);
        }
        let receipt = reserve(&tx, request, actor, 0, managed).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(receipt)
    }

    async fn pending_iam_fence(
        &self,
        organization: Uuid,
    ) -> Result<Option<IamFenceAcknowledgement>, EnrollmentError> {
        Ok(self
            .read_pending_receipt(organization)
            .await?
            .filter(|receipt| receipt.phase == EnrollmentPhase::Reserved)
            .map(|receipt| receipt.fence))
    }

    async fn pending_enrollment(
        &self,
        expected: IamFenceAcknowledgement,
    ) -> Result<EnrollmentReceipt, EnrollmentError> {
        let receipt = self
            .read_pending_receipt(expected.organization_id)
            .await?
            .ok_or(EnrollmentError::Denied)?;
        if receipt.fence != expected {
            return Err(EnrollmentError::Conflict);
        }
        Ok(receipt)
    }

    async fn acknowledge_iam_fence(
        &self,
        ack: IamFenceAcknowledgement,
    ) -> Result<EnrollmentReceipt, EnrollmentError> {
        let tx = self.enrollment_transaction(ack.organization_id).await?;
        let receipt = exact_pending(&tx, ack).await?;
        if receipt.phase == EnrollmentPhase::Reserved {
            persist_iam_ack(&tx, ack).await?;
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(EnrollmentReceipt {
            phase: EnrollmentPhase::IamFenced,
            ..receipt
        })
    }
}

async fn exact_pending(
    tx: &DatabaseTransaction,
    expected: IamFenceAcknowledgement,
) -> Result<EnrollmentReceipt, EnrollmentError> {
    if lock_organization(tx, expected.organization_id)
        .await?
        .is_some()
    {
        return Err(EnrollmentError::Denied);
    }
    let original = read_reservation(tx, expected.organization_id)
        .await?
        .ok_or(EnrollmentError::Denied)?;
    let receipt = decode_receipt(&original, expected.organization_id)?;
    if receipt.fence != expected {
        return Err(EnrollmentError::Conflict);
    }
    Ok(receipt)
}

async fn lock_organization(
    tx: &DatabaseTransaction,
    organization: Uuid,
) -> Result<Option<bool>, EnrollmentError> {
    tx.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT directory_managed FROM organizations WHERE id=$1 FOR NO KEY UPDATE",
        [organization.into()],
    ))
    .await
    .map_err(unavailable)?
    .ok_or(EnrollmentError::Denied)?
    .try_get("", "directory_managed")
    .map_err(unavailable)
}

pub async fn lock_grant(
    tx: &DatabaseTransaction,
    organization: Uuid,
    actor: &PrincipalRef,
) -> Result<(), EnrollmentError> {
    // Role replacement locks the membership before replacing assignments.
    // Read the assignments in a fresh statement after any such writer commits.
    let member: Uuid = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM organization_members
             WHERE organization_id=$1 AND issuer=$2 AND user_id=$3 AND status='active'
             FOR SHARE",
            [
                organization.into(),
                actor.issuer.clone().into(),
                actor.subject.into(),
            ],
        ))
        .await
        .map_err(unavailable)?
        .ok_or(EnrollmentError::Denied)?
        .try_get("", "id")
        .map_err(unavailable)?;
    tx.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT 1 FROM organization_member_role_permissions g
         JOIN role_permissions p ON p.id=g.role_permission_id
         WHERE g.member_id=$1 AND p.organization_id=$2
           AND p.resource_id='organization' AND p.permission_id IN ('owner','admin')
         LIMIT 1 FOR SHARE OF g, p",
        [member.into(), organization.into()],
    ))
    .await
    .map_err(unavailable)?
    .ok_or(EnrollmentError::Denied)?;
    Ok(())
}

async fn read_reservation(
    tx: &DatabaseTransaction,
    organization: Uuid,
) -> Result<Option<QueryResult>, EnrollmentError> {
    // All reservation readers and writers already hold the same organization lock.
    tx.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT enrollment_id, actor_issuer, actor_subject, profile_id, binding_id,
                expected_revision, intent_fingerprint, phase
         FROM hive_directory_enrollments WHERE organization_id=$1",
        [organization.into()],
    ))
    .await
    .map_err(unavailable)
}

fn decode_receipt(
    row: &QueryResult,
    organization: Uuid,
) -> Result<EnrollmentReceipt, EnrollmentError> {
    let fingerprint: Vec<u8> = row.try_get("", "intent_fingerprint").map_err(unavailable)?;
    let phase: String = row.try_get("", "phase").map_err(unavailable)?;
    Ok(EnrollmentReceipt {
        fence: IamFenceAcknowledgement {
            organization_id: organization,
            enrollment_id: row.try_get("", "enrollment_id").map_err(unavailable)?,
            intent_fingerprint: fingerprint.try_into().map_err(unavailable)?,
        },
        phase: match phase.as_str() {
            "reserved" => EnrollmentPhase::Reserved,
            "iam_fenced" => EnrollmentPhase::IamFenced,
            _ => return Err(EnrollmentError::Unavailable),
        },
    })
}

async fn reserve(
    tx: &DatabaseTransaction,
    request: EnrollmentRequest,
    actor: &PrincipalRef,
    revision: i64,
    managed: Option<bool>,
) -> Result<EnrollmentReceipt, EnrollmentError> {
    if let Some(row) = read_reservation(tx, request.organization_id).await? {
        if managed.is_some() {
            return Err(EnrollmentError::Denied);
        }
        let receipt = decode_receipt(&row, request.organization_id)?;
        if receipt.fence.enrollment_id != request.enrollment_id
            || row
                .try_get::<String>("", "actor_issuer")
                .map_err(unavailable)?
                != actor.issuer
            || row
                .try_get::<Uuid>("", "actor_subject")
                .map_err(unavailable)?
                != actor.subject
            || row.try_get::<Uuid>("", "profile_id").map_err(unavailable)? != request.profile_id
            || row.try_get::<Uuid>("", "binding_id").map_err(unavailable)? != request.binding_id
            || row
                .try_get::<i64>("", "expected_revision")
                .map_err(unavailable)?
                != revision
        {
            return Err(EnrollmentError::Conflict);
        }
        return Ok(receipt);
    }
    if managed != Some(false) {
        return Err(EnrollmentError::Denied);
    }
    let receipt = insert_reservation(tx, request, actor, revision).await?;
    let updated = tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE organizations SET directory_managed=NULL WHERE id=$1 AND directory_managed IS FALSE",
        [request.organization_id.into()],
    ))
    .await
    .map_err(unavailable)?;
    if updated.rows_affected() != 1 {
        return Err(EnrollmentError::Unavailable);
    }
    Ok(receipt)
}

async fn insert_reservation(
    tx: &DatabaseTransaction,
    request: EnrollmentRequest,
    actor: &PrincipalRef,
    revision: i64,
) -> Result<EnrollmentReceipt, EnrollmentError> {
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO hive_directory_enrollments
         (organization_id, enrollment_id, actor_issuer, actor_subject, profile_id, binding_id,
          expected_revision, intent_version, intent_fingerprint, phase)
         VALUES ($1,$2,$3,$4,$5,$6,$7,1,sha256($8::bytea),'reserved')
         RETURNING enrollment_id, intent_fingerprint, phase",
            [
                request.organization_id.into(),
                request.enrollment_id.into(),
                actor.issuer.clone().into(),
                actor.subject.into(),
                request.profile_id.into(),
                request.binding_id.into(),
                revision.into(),
                transcript(request, actor).into(),
            ],
        ))
        .await
        .map_err(unavailable)?
        .ok_or(EnrollmentError::Unavailable)?;
    decode_receipt(&row, request.organization_id)
}

async fn persist_iam_ack(
    tx: &DatabaseTransaction,
    ack: IamFenceAcknowledgement,
) -> Result<(), EnrollmentError> {
    let result = tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE hive_directory_enrollments SET phase='iam_fenced'
         WHERE organization_id=$1 AND enrollment_id=$2 AND intent_fingerprint=$3 AND phase='reserved'",
        [ack.organization_id.into(), ack.enrollment_id.into(), ack.intent_fingerprint.to_vec().into()],
    ))
    .await
    .map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(EnrollmentError::Unavailable);
    }
    Ok(())
}
