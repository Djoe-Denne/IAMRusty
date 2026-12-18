use iam_domain::{entity::work_connection::Refusal, port::repository::work_connection::WriteError};
use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use uuid::Uuid;

use super::{storage, SeaOrmWorkConnectionRepository};

impl SeaOrmWorkConnectionRepository {
    pub(super) async fn create_reference(
        &self,
        organization: Uuid,
        reference: Uuid,
        digest: [u8; 32],
        expires_at: i64,
        actor: [u8; 32],
    ) -> Result<bool, WriteError> {
        if reference.is_nil() {
            return Err(Refusal::OperationConflict.into());
        }
        let tx = self.writer.begin().await.map_err(storage)?;
        tx.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(storage)?;
        let inserted = tx
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO iam_work_signin_references \
                    (id, organization_id, digest, expires_at, issued_by)
                 SELECT $1, $2, $3, $4, $5
                   WHERE $4 > floor(extract(epoch FROM clock_timestamp()))::bigint
                 ON CONFLICT (organization_id, id) DO NOTHING",
                [
                    reference.into(),
                    organization.into(),
                    digest.to_vec().into(),
                    expires_at.into(),
                    actor.to_vec().into(),
                ],
            ))
            .await
            .map_err(storage)?
            .rows_affected()
            == 1;

        if !inserted {
            // The original operation may have expired or been revoked. An
            // exact replay recognizes its receipt without reviving it.
            let receipt = tx
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT (expires_at = $3 AND issued_by = $4) AS matches
                     FROM iam_work_signin_references WHERE id = $1 AND organization_id = $2",
                    [
                        reference.into(),
                        organization.into(),
                        expires_at.into(),
                        actor.to_vec().into(),
                    ],
                ))
                .await
                .map_err(storage)?
                .ok_or(Refusal::InvalidConfiguration)?;
            if !receipt.try_get::<bool>("", "matches").map_err(storage)? {
                return Err(Refusal::OperationConflict.into());
            }
        }
        tx.commit().await.map_err(storage)?;
        Ok(inserted)
    }

    pub(super) async fn revoke_reference(
        &self,
        organization: Uuid,
        reference: Uuid,
        actor: [u8; 32],
    ) -> Result<(), WriteError> {
        if reference.is_nil() {
            return Err(Refusal::OperationConflict.into());
        }
        let tx = self.writer.begin().await.map_err(storage)?;
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT revoked_at IS NOT NULL AS revoked
                 FROM iam_work_signin_references WHERE id = $1 AND organization_id = $2 FOR UPDATE",
                [reference.into(), organization.into()],
            ))
            .await
            .map_err(storage)?
            .ok_or(Refusal::EntryReferenceNotFound)?;
        if !row.try_get::<bool>("", "revoked").map_err(storage)? {
            tx.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE iam_work_signin_references
                    SET revoked_at = clock_timestamp(), revoked_by = $3
                  WHERE id = $1 AND organization_id = $2",
                [reference.into(), organization.into(), actor.to_vec().into()],
            ))
            .await
            .map_err(storage)?;
        }
        tx.commit().await.map_err(storage)
    }

    pub(super) async fn resolve_reference(
        &self,
        digest: [u8; 32],
    ) -> Result<Option<Uuid>, WriteError> {
        self.writer
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT organization_id FROM iam_work_signin_references
                  WHERE digest = $1 AND revoked_at IS NULL
                    AND expires_at > floor(extract(epoch FROM clock_timestamp()))::bigint",
                [digest.to_vec().into()],
            ))
            .await
            .map_err(storage)?
            .map(|row| row.try_get("", "organization_id").map_err(storage))
            .transpose()
    }
}
