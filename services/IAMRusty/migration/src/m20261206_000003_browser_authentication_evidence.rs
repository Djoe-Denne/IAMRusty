use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Historical enrollment evidence must survive enrollment replacement/deletion.
        // A foreign key to the current TOTP row would erase that distinction.
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE iam_browser_states
                 ADD COLUMN guided_existing BOOLEAN NOT NULL DEFAULT FALSE,
                 ADD COLUMN local_factor_enrollment_id UUID,
                 ADD CONSTRAINT iam_browser_states_verified_totp_session_check
                 CHECK (local_factor_enrollment_id IS NULL OR kind='session');",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE iam_browser_states
                 DROP CONSTRAINT iam_browser_states_verified_totp_session_check,
                 DROP COLUMN local_factor_enrollment_id,
                 DROP COLUMN guided_existing;",
            )
            .await?;
        Ok(())
    }
}
