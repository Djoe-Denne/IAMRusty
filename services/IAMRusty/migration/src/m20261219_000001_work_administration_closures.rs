use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const SCHEMA: &str = "
CREATE TABLE iam_work_administration_closures (
    organization_id UUID PRIMARY KEY CHECK (organization_id <> '00000000-0000-0000-0000-000000000000'),
    operation_id UUID NOT NULL CHECK (operation_id <> '00000000-0000-0000-0000-000000000000'),
    intent_fingerprint BYTEA NOT NULL CHECK (octet_length(intent_fingerprint) = 32)
);
CREATE FUNCTION iam_work_administration_closure_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Immutable IAM work administration closure';
END $$;
CREATE TRIGGER immutable_work_administration_closure
    BEFORE UPDATE OR DELETE ON iam_work_administration_closures
    FOR EACH ROW EXECUTE FUNCTION iam_work_administration_closure_immutable();";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(SCHEMA).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "LOCK TABLE iam_work_administration_closures IN ACCESS EXCLUSIVE MODE;
                 DO $$ BEGIN
                     IF EXISTS (SELECT 1 FROM iam_work_administration_closures) THEN
                         RAISE EXCEPTION 'Cannot remove IAM work administration closures';
                     END IF;
                 END $$;
                 DROP TABLE iam_work_administration_closures;
                 DROP FUNCTION iam_work_administration_closure_immutable();",
            )
            .await?;
        Ok(())
    }
}
