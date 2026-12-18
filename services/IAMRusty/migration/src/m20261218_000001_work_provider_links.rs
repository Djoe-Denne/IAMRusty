use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE provider_tokens
                     ALTER COLUMN access_token DROP NOT NULL,
                     ADD COLUMN work_connection_id UUID REFERENCES iam_work_connections(connection_id),
                     ADD CONSTRAINT provider_tokens_credential_kind CHECK (
                         (work_connection_id IS NULL AND access_token IS NOT NULL)
                         OR (work_connection_id IS NOT NULL AND access_token IS NULL
                             AND refresh_token IS NULL AND expires_in IS NULL
                             AND provider NOT IN ('github', 'gitlab'))
                     );
                 CREATE UNIQUE INDEX idx_work_link_account_connection
                     ON provider_tokens (user_id, work_connection_id)
                     WHERE work_connection_id IS NOT NULL;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // SET NOT NULL refuses rollback while an identity-only link exists.
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE provider_tokens ALTER COLUMN access_token SET NOT NULL;
                 ALTER TABLE provider_tokens
                     DROP CONSTRAINT provider_tokens_credential_kind,
                     DROP COLUMN work_connection_id;",
            )
            .await?;
        Ok(())
    }
}
