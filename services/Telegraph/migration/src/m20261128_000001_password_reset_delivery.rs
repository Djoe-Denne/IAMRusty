use sea_orm_migration::prelude::{
    async_trait, ConnectionTrait, DbErr, DeriveMigrationName, MigrationTrait, SchemaManager,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            "CREATE TABLE password_reset_delivery_recipients (
                recipient TEXT PRIMARY KEY,
                active_attempt UUID,
                available_at TIMESTAMPTZ NOT NULL,
                discard_issued_before TIMESTAMPTZ
            )",
        )
        .await?;
        db.execute_unprepared(
            "CREATE TABLE password_reset_delivery_events (
                event_id UUID PRIMARY KEY,
                attempts INTEGER NOT NULL CHECK (attempts > 0),
                retryable BOOLEAN NOT NULL
            )",
        )
        .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared("DROP TABLE password_reset_delivery_events")
            .await?;
        db.execute_unprepared("DROP TABLE password_reset_delivery_recipients")
            .await?;
        Ok(())
    }
}
