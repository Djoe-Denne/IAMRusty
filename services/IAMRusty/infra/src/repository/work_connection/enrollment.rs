use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iam_domain::port::directory_enrollment::{
    CloseS01, CloseS01Error, DirectoryEnrollmentFence, LinkEvidence, LinkLookup,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{storage, Refusal, SeaOrmWorkConnectionRepository, WriteError};

#[async_trait]
impl DirectoryEnrollmentFence for SeaOrmWorkConnectionRepository {
    async fn close_s01(&self, intent: CloseS01) -> Result<CloseS01, CloseS01Error> {
        if intent.organization_id.is_nil() || intent.enrollment_id.is_nil() {
            return Err(CloseS01Error::Invalid);
        }
        self.close_administration_for_enrollment(
            intent.organization_id,
            intent.enrollment_id,
            intent.intent_fingerprint,
        )
        .await
        .map_err(|error| match error {
            WriteError::Refused(Refusal::OperationConflict) => CloseS01Error::Conflict,
            _ => CloseS01Error::Unavailable,
        })?;
        Ok(intent)
    }

    async fn confirmed_link(
        &self,
        query: LinkLookup,
    ) -> Result<Option<LinkEvidence>, CloseS01Error> {
        if [
            query.organization_id,
            query.enrollment_id,
            query.connection_id,
            query.subject,
        ]
        .iter()
        .any(Uuid::is_nil)
            || query.issuer.is_empty()
            || query.issuer.len() > 256
            || query.issuer.trim() != query.issuer
            || query.provider_issuer.is_empty()
            || query.provider_issuer.len() > 1024
        {
            return Err(CloseS01Error::Invalid);
        }
        let row = self.writer.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT p.id, p.provider_user_id FROM iam_work_administration_closures f
             JOIN iam_work_connections c ON c.organization_id=f.organization_id
               AND c.connection_id=$3 AND c.issuer_hash=$4
             LEFT JOIN identities i ON i.issuer=$5 AND i.subject=$6 AND i.user_id=$7 AND i.kind='platform'
             LEFT JOIN provider_tokens p ON p.work_connection_id=c.connection_id AND p.user_id=i.user_id
               AND p.access_token IS NULL AND p.refresh_token IS NULL
             WHERE f.organization_id=$1 AND f.operation_id=$2",
            vec![query.organization_id.into(),query.enrollment_id.into(),query.connection_id.into(),
                Sha256::digest(query.provider_issuer.as_bytes()).to_vec().into(),
                query.issuer.into(),query.subject.to_string().into(),query.subject.into()],
        )).await.map_err(|_| CloseS01Error::Unavailable)?.ok_or(CloseS01Error::Conflict)?;
        let revision: Option<i32> = row
            .try_get("", "id")
            .map_err(|_| CloseS01Error::Unavailable)?;
        let Some(revision) = revision else {
            return Ok(None);
        };
        let subject: String = row
            .try_get("", "provider_user_id")
            .map_err(|_| CloseS01Error::Unavailable)?;
        if revision <= 0 || subject.is_empty() {
            return Err(CloseS01Error::Unavailable);
        }
        Ok(Some(LinkEvidence {
            subject_digest: URL_SAFE_NO_PAD.encode(Sha256::digest(subject.as_bytes())),
            revision,
        }))
    }
}

async fn fence(
    tx: &DatabaseTransaction,
    organization: Uuid,
    exclusive: bool,
) -> Result<(), WriteError> {
    // The lock also orders transactions before a closure row exists. A hash
    // collision may serialize traffic; it cannot select another org's row.
    let sql = if exclusive {
        "SELECT pg_advisory_xact_lock(hashtextextended('iam.work.enrollment:' || $1::uuid::text, 0))"
    } else {
        "SELECT pg_advisory_xact_lock_shared(hashtextextended('iam.work.enrollment:' || $1::uuid::text, 0))"
    };
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        sql,
        [organization.into()],
    ))
    .await
    .map_err(storage)?;
    Ok(())
}

pub(super) async fn require_open(
    tx: &DatabaseTransaction,
    organization: Uuid,
) -> Result<(), WriteError> {
    fence(tx, organization, false).await?;
    // Separate statement: a waiter must see the exact row committed by the
    // closer, even when the previous statement started before that commit.
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT CASE WHEN current_setting('transaction_isolation') = 'read committed'
                         THEN EXISTS (SELECT 1 FROM iam_work_administration_closures
                                      WHERE organization_id = $1)
                    END AS closed",
            [organization.into()],
        ))
        .await
        .map_err(storage)?
        .ok_or(WriteError::Unavailable)?;
    match row.try_get::<Option<bool>>("", "closed").map_err(storage)? {
        Some(false) => Ok(()), // A missing closure does not grant authorization.
        Some(true) => Err(Refusal::Unauthorized.into()),
        None => Err(WriteError::Unavailable),
    }
}

impl SeaOrmWorkConnectionRepository {
    /// Permanently close S01 administration for one organization.
    ///
    /// This writer capability is not exposed to browsers or workloads. A future
    /// caller must establish the exact authorized Hive reservation first and
    /// supply its stable, canonical intent fingerprint.
    ///
    /// # Errors
    /// Refuses an invalid identity or a replacement of the committed operation
    /// or intent. A successful replay confirms the exact durable closure.
    pub async fn close_administration_for_enrollment(
        &self,
        organization: Uuid,
        operation: Uuid,
        intent: [u8; 32],
    ) -> Result<(), WriteError> {
        if organization.is_nil() || operation.is_nil() {
            return Err(Refusal::OperationConflict.into());
        }
        let tx = self.writer_transaction().await?;
        fence(&tx, organization, true).await?;
        let values = [
            organization.into(),
            operation.into(),
            intent.to_vec().into(),
        ];
        let inserted = tx
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO iam_work_administration_closures
                    (organization_id, operation_id, intent_fingerprint)
                 VALUES ($1, $2, $3) ON CONFLICT (organization_id) DO NOTHING",
                values.clone(),
            ))
            .await
            .map_err(storage)?
            .rows_affected();
        if inserted == 0 {
            let existing = tx
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT operation_id = $2 AND intent_fingerprint = $3 AS matches
                       FROM iam_work_administration_closures WHERE organization_id = $1",
                    values,
                ))
                .await
                .map_err(storage)?
                .ok_or(WriteError::Unavailable)?;
            if !existing.try_get::<bool>("", "matches").map_err(storage)? {
                return Err(Refusal::OperationConflict.into());
            }
        }
        tx.commit().await.map_err(storage)
    }
}
