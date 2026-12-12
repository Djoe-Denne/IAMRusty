use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

// The registration is both the permanent reservation and the row lock.
// The latest committed journal entry is the head; no mutable pointer or
// in-place update can restore an older admission generation.
const SCHEMA: &str = "
CREATE TABLE iam_work_connections (
    connection_id UUID PRIMARY KEY,
    organization_id UUID NOT NULL,
    registration_id UUID NOT NULL UNIQUE,
    authority_id UUID NOT NULL UNIQUE,
    authority_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(authority_hash) = 32),
    issuer_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(issuer_hash) = 32),
    slug_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(slug_hash) = 32)
);
CREATE INDEX iam_work_connections_org ON iam_work_connections(organization_id);
CREATE TABLE iam_work_connection_materials (
    connection_id UUID NOT NULL REFERENCES iam_work_connections,
    configuration_version BIGINT NOT NULL CHECK (configuration_version > 0),
    material BYTEA NOT NULL CHECK (octet_length(material) = 32),
    PRIMARY KEY (connection_id, configuration_version)
);
CREATE TABLE iam_work_connection_history (
    connection_id UUID NOT NULL REFERENCES iam_work_connections,
    version BIGINT NOT NULL CHECK (version > 0),
    revision BIGINT NOT NULL CHECK (revision BETWEEN 1 AND version),
    operation_id UUID NOT NULL UNIQUE,
    test_id UUID UNIQUE,
    activated BOOLEAN NOT NULL,
    policy TEXT NOT NULL CHECK (octet_length(policy) BETWEEN 1 AND 16384),
    receipt TEXT NOT NULL CHECK (octet_length(receipt) BETWEEN 1 AND 8192),
    checksum BYTEA NOT NULL CHECK (octet_length(checksum) = 32),
    PRIMARY KEY (connection_id, version)
);
CREATE INDEX iam_work_connection_activations
    ON iam_work_connection_history(connection_id, revision, version DESC) WHERE activated;
CREATE VIEW iam_work_connection_audit AS
    SELECT connection_id, version, operation_id, receipt::jsonb -> 'audit' AS audit
    FROM iam_work_connection_history;
-- Only IAM's consumed Test exchange may insert a result. The unique start
-- identifies the immutable actor, candidate, registration and expiry.
CREATE TABLE iam_work_connection_test_results (
    test_id UUID PRIMARY KEY REFERENCES iam_work_connection_history(test_id),
    passed BOOLEAN NOT NULL
);
CREATE FUNCTION iam_work_connection_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Immutable IAM work connection history';
END $$;
CREATE TRIGGER immutable_connection BEFORE UPDATE OR DELETE ON iam_work_connections
    FOR EACH ROW EXECUTE FUNCTION iam_work_connection_immutable();
CREATE TRIGGER immutable_material BEFORE UPDATE OR DELETE ON iam_work_connection_materials
    FOR EACH ROW EXECUTE FUNCTION iam_work_connection_immutable();
CREATE TRIGGER immutable_history BEFORE UPDATE OR DELETE ON iam_work_connection_history
    FOR EACH ROW EXECUTE FUNCTION iam_work_connection_immutable();
CREATE TRIGGER immutable_result BEFORE UPDATE OR DELETE ON iam_work_connection_test_results
    FOR EACH ROW EXECUTE FUNCTION iam_work_connection_immutable();";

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
                "LOCK TABLE iam_work_connections IN ACCESS EXCLUSIVE MODE;
                 DO $$ BEGIN
                     IF EXISTS (SELECT 1 FROM iam_work_connections) THEN
                         RAISE EXCEPTION 'Cannot remove IAM authority reservations';
                     END IF;
                 END $$;
                 DROP VIEW iam_work_connection_audit;
                 DROP TABLE iam_work_connection_test_results, iam_work_connection_history,
                            iam_work_connection_materials, iam_work_connections;
                 DROP FUNCTION iam_work_connection_immutable();",
            )
            .await?;
        Ok(())
    }
}
