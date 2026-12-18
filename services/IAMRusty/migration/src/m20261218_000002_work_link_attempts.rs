use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "ALTER TABLE iam_browser_link_attempts
                ADD COLUMN provider TEXT NOT NULL DEFAULT 'github',
                ADD COLUMN work_admission TEXT,
                ADD CONSTRAINT work_link_attempt_authority CHECK (
                    (provider='github' AND work_admission IS NULL)
                    OR (provider ~ '^[a-z]{1,50}$' AND provider NOT IN ('github','gitlab')
                        AND work_admission IS NOT NULL AND octet_length(work_admission) BETWEEN 1 AND 8192)
                );",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iam_browser_link_attempts IN ACCESS EXCLUSIVE MODE;
             DO $$ BEGIN
                 IF EXISTS (SELECT 1 FROM iam_browser_link_attempts WHERE work_admission IS NOT NULL)
                 THEN RAISE EXCEPTION 'Cannot remove pending enterprise links'; END IF;
             END $$;
             ALTER TABLE iam_browser_link_attempts DROP CONSTRAINT work_link_attempt_authority,
                DROP COLUMN work_admission, DROP COLUMN provider;",
        ).await?;
        Ok(())
    }
}
