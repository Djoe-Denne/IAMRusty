use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE oauth_transactions ADD COLUMN IF NOT EXISTS browser_flow_hash BYTEA
                 CHECK (browser_flow_hash IS NULL OR
                        (operation = 'login' AND octet_length(browser_flow_hash) = 32))",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // Keep mode binding until pending transactions expire, even on metadata rollback.
        Ok(())
    }
}
