use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const SCHEMA: &str = "
CREATE TABLE hive_directory_enrollments (
    organization_id uuid PRIMARY KEY REFERENCES organizations(id) ON DELETE RESTRICT,
    enrollment_id uuid NOT NULL CHECK (enrollment_id <> '00000000-0000-0000-0000-000000000000'),
    actor_issuer text NOT NULL CHECK (octet_length(actor_issuer) BETWEEN 1 AND 256),
    actor_subject uuid NOT NULL,
    profile_id uuid NOT NULL,
    binding_id uuid NOT NULL,
    expected_revision bigint NOT NULL CHECK (expected_revision >= 0),
    intent_version smallint NOT NULL CHECK (intent_version = 1),
    intent_fingerprint bytea NOT NULL CHECK (octet_length(intent_fingerprint) = 32),
    phase text NOT NULL CHECK (phase IN ('reserved', 'iam_fenced'))
);
 CREATE OR REPLACE FUNCTION hive_guard_directory_enrollment() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF OLD.phase = 'reserved' AND NEW.phase = 'iam_fenced'
           AND (to_jsonb(NEW) - 'phase') = (to_jsonb(OLD) - 'phase') THEN
            RETURN NEW;
        END IF;
    END IF;
    RAISE EXCEPTION 'Immutable Hive directory enrollment';
END $$;
CREATE TRIGGER immutable_hive_directory_enrollment
    BEFORE UPDATE OR DELETE ON hive_directory_enrollments
    FOR EACH ROW EXECUTE FUNCTION hive_guard_directory_enrollment();";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(SCHEMA).await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Cannot discard Hive directory enrollment reservations".into(),
        ))
    }
}
