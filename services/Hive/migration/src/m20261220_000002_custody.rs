use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const SCHEMA: &str = "
CREATE TABLE hive_creation_intents (
    intent uuid PRIMARY KEY,
    organization_id uuid UNIQUE NOT NULL,
    issuer text NOT NULL,
    principal uuid NOT NULL,
    label text NOT NULL,
    slug text NOT NULL,
    choice text NOT NULL CHECK (choice IN ('shared','dedicated','enterprise'))
);
CREATE TABLE hive_custody (
    organization_id uuid PRIMARY KEY CONSTRAINT hive_custody_organization_scope REFERENCES organizations ON DELETE CASCADE
        REFERENCES hive_creation_intents(organization_id),
    generation bigint NOT NULL DEFAULT 1 CHECK (generation > 0),
    policy jsonb NOT NULL,
    verified_at timestamptz,
    last_outcome text NOT NULL DEFAULT 'setup_required'
);
CREATE TABLE hive_custody_audit (
    sequence bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES hive_creation_intents(organization_id),
    observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    actor_issuer text,
    actor_id uuid,
    operation text NOT NULL,
    outcome text NOT NULL,
    reference uuid,
    key_version integer,
    CHECK ((actor_issuer IS NULL) = (actor_id IS NULL))
);
CREATE INDEX hive_custody_activity ON hive_custody_audit (organization_id, sequence DESC);
CREATE TABLE hive_protected_records (
    organization_id uuid NOT NULL REFERENCES hive_custody ON DELETE RESTRICT,
    record_id uuid NOT NULL,
    object_id uuid NOT NULL,
    purpose text NOT NULL,
    revision bigint NOT NULL CHECK (revision >= 0),
    reference uuid NOT NULL,
    key_version integer NOT NULL CHECK (key_version > 0),
    wrapped text NOT NULL CHECK (octet_length(wrapped) BETWEEN 16 AND 1024),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 65552),
    PRIMARY KEY (organization_id,record_id)
);
CREATE INDEX hive_protected_versions ON hive_protected_records (organization_id,key_version,record_id);
CREATE INDEX hive_protected_history ON hive_protected_records (organization_id,object_id,purpose,revision);
CREATE UNIQUE INDEX hive_confirmed_project_revision
    ON hive_protected_records (organization_id,object_id,revision) WHERE purpose='project';
-- Only Manifesto can attest whether its compare-and-set and outbox committed.
-- An early cancellation must also fence a late prepare for that same identity.
CREATE TABLE hive_project_publications (
    record_id uuid PRIMARY KEY,
    organization_id uuid NOT NULL,
    project_id uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision >= 0),
    actor_issuer text NOT NULL CHECK (octet_length(actor_issuer) BETWEEN 1 AND 256),
    actor_subject uuid NOT NULL,
    committed boolean
);
CREATE TABLE hive_project_preparations (
    LIKE hive_protected_records INCLUDING CONSTRAINTS,
    PRIMARY KEY (organization_id,record_id),
    FOREIGN KEY (organization_id) REFERENCES hive_custody ON DELETE RESTRICT,
    FOREIGN KEY (record_id) REFERENCES hive_project_publications ON DELETE RESTRICT,
    CHECK (purpose='project')
);
CREATE TABLE hive_protected_snapshots (
    organization_id uuid NOT NULL REFERENCES hive_custody ON DELETE RESTRICT,
    snapshot_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    record_count bigint NOT NULL CHECK (record_count > 0),
    verified_at timestamptz,
    PRIMARY KEY (organization_id,snapshot_id)
);
CREATE TABLE hive_protected_copies (
    LIKE hive_protected_records INCLUDING CONSTRAINTS,
    snapshot_id uuid NOT NULL,
    PRIMARY KEY (organization_id,snapshot_id,record_id),
    FOREIGN KEY (organization_id,snapshot_id)
        REFERENCES hive_protected_snapshots ON DELETE RESTRICT
);
CREATE INDEX hive_protected_copy_versions ON hive_protected_copies (organization_id,key_version);
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(SCHEMA).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Cannot discard custody history or protected records".into(),
        ))
    }
}
