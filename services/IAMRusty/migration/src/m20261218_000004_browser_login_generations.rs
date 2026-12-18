use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE iam_browser_login_generations (
                     generation_hash TEXT PRIMARY KEY CHECK (generation_hash ~ '^[0-9a-f]{64}$'),
                     issuer TEXT NOT NULL,
                     expires_at TIMESTAMPTZ NOT NULL,
                     guided_existing BOOLEAN NOT NULL,
                     claimed BOOLEAN NOT NULL DEFAULT FALSE
                 );
                 CREATE INDEX iam_browser_login_generation_expiry
                     ON iam_browser_login_generations(expires_at, generation_hash);
                 ALTER TABLE iam_browser_states ADD COLUMN login_generation TEXT
                     REFERENCES iam_browser_login_generations(generation_hash),
                     ADD COLUMN enterprise_login BOOLEAN NOT NULL DEFAULT FALSE,
                     ADD CONSTRAINT iam_browser_enterprise_generation
                         CHECK (NOT enterprise_login OR login_generation IS NOT NULL);
                 CREATE UNIQUE INDEX iam_browser_login_generation_key
                     ON iam_browser_states(login_generation, public_jwk)
                     WHERE login_generation IS NOT NULL;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "LOCK TABLE iam_browser_states, iam_browser_login_generations
                     IN ACCESS EXCLUSIVE MODE;
                 DO $$ BEGIN
                     IF EXISTS (SELECT 1 FROM iam_browser_states WHERE login_generation IS NOT NULL)
                     THEN
                         RAISE EXCEPTION 'Cannot remove existing IAM browser login attempts';
                     END IF;
                 END $$;
                 ALTER TABLE iam_browser_states DROP COLUMN enterprise_login,
                     DROP COLUMN login_generation;
                 DROP TABLE iam_browser_login_generations;",
            )
            .await?;
        Ok(())
    }
}
