use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE users
                 ADD COLUMN password_failure_count INTEGER NOT NULL DEFAULT 0
                     CHECK (password_failure_count >= 0),
                 ADD COLUMN password_sign_in_disabled BOOLEAN NOT NULL DEFAULT FALSE",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DO $$ BEGIN
                    LOCK TABLE users IN ACCESS EXCLUSIVE MODE;
                    IF EXISTS (SELECT 1 FROM users WHERE password_sign_in_disabled
                               OR password_failure_count <> 0)
                    THEN
                        RAISE EXCEPTION 'cannot discard password sign-in protection state';
                    END IF;
                    ALTER TABLE users DROP COLUMN password_sign_in_disabled,
                                      DROP COLUMN password_failure_count;
                 END; $$",
            )
            .await?;
        Ok(())
    }
}
