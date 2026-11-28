//! Coordinate issuance and event-scoped delivery on the IAM writer.

use sea_orm_migration::prelude::{
    async_trait, ConnectionTrait, DbErr, DeriveMigrationName, MigrationTrait, SchemaManager,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "ALTER TABLE password_reset_email_cooldowns \
                 ADD COLUMN delivery_available_at TIMESTAMPTZ NOT NULL DEFAULT '-infinity', \
                 ADD COLUMN discard_issued_before TIMESTAMPTZ NOT NULL DEFAULT '-infinity', \
                 ADD COLUMN active_attempt UUID; \
             CREATE TABLE password_reset_delivery_events ( \
                 event_id UUID PRIMARY KEY, \
                 normalized_email TEXT NOT NULL REFERENCES password_reset_email_cooldowns(normalized_email), \
                 issued_at TIMESTAMPTZ NOT NULL, \
                 attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 3), \
                 retryable BOOLEAN NOT NULL DEFAULT FALSE, \
                 active_attempt UUID, \
                 attempt_started_at TIMESTAMPTZ, \
                 attempted_ids UUID[] NOT NULL DEFAULT '{}', \
                 reservation_expires_at TIMESTAMPTZ \
             ); \
             CREATE INDEX password_reset_delivery_recipient_idx \
                 ON password_reset_delivery_events(normalized_email)"
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DROP TABLE password_reset_delivery_events; \
             ALTER TABLE password_reset_email_cooldowns \
                 DROP COLUMN active_attempt, DROP COLUMN discard_issued_before, \
                 DROP COLUMN delivery_available_at",
            )
            .await?;
        Ok(())
    }
}
