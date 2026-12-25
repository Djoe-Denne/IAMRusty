//! Table `apparatus_enrollment_nonces` (durable single-use operator nonces across Lazaret replicas).

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r"
CREATE TABLE IF NOT EXISTS apparatus_enrollment_nonces (
    nonce_digest BYTEA PRIMARY KEY CHECK (octet_length(nonce_digest) = 32),
    binding_id UUID NOT NULL,
    generation BIGINT NOT NULL,
    pod_uid UUID NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_apparatus_enrollment_nonces_expires_at
    ON apparatus_enrollment_nonces (expires_at);
                ",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE IF EXISTS apparatus_enrollment_nonces;")
            .await?;
        Ok(())
    }
}
