use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE iam_work_signin_references (
                     id UUID NOT NULL,
                     organization_id UUID NOT NULL,
                     digest BYTEA NOT NULL UNIQUE CHECK (octet_length(digest) = 32),
                     expires_at BIGINT NOT NULL,
                     issued_by BYTEA NOT NULL CHECK (octet_length(issued_by) = 32),
                     revoked_at TIMESTAMPTZ,
                     revoked_by BYTEA CHECK (octet_length(revoked_by) = 32),
                     PRIMARY KEY (organization_id, id),
                     CHECK ((revoked_at IS NULL) = (revoked_by IS NULL))
                 );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "LOCK TABLE iam_work_signin_references IN ACCESS EXCLUSIVE MODE;
                 DO $$ BEGIN
                     IF EXISTS (SELECT 1 FROM iam_work_signin_references) THEN
                         RAISE EXCEPTION 'Cannot remove IAM work sign-in references';
                     END IF;
                 END $$;
                 DROP TABLE iam_work_signin_references;",
            )
            .await?;
        Ok(())
    }
}
