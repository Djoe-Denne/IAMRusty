use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const SCHEMA: &str = "
CREATE TABLE hive_directory_bindings (
    organization_id uuid PRIMARY KEY REFERENCES hive_directory_enrollments ON DELETE RESTRICT,
    receipt jsonb NOT NULL,
    committed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE hive_directory_subjects (
    organization_id uuid NOT NULL REFERENCES hive_directory_bindings,
    issuer text NOT NULL CHECK (octet_length(issuer) BETWEEN 1 AND 256),
    subject uuid NOT NULL,
    reference uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    person uuid,
    link_revision integer NOT NULL CHECK (link_revision > 0),
    PRIMARY KEY (organization_id, issuer, subject),
    UNIQUE (organization_id, person)
);
-- WorkConnect binds the preview to the publication and reviewer. Hive
-- binds that same preview to the exact IAM association it observed.
CREATE TABLE hive_directory_reviews (
    organization_id uuid NOT NULL REFERENCES hive_directory_bindings,
    actor_issuer text NOT NULL,
    actor_subject uuid NOT NULL,
    review_id uuid NOT NULL UNIQUE,
    target_reference uuid REFERENCES hive_directory_subjects(reference),
    target_revision integer CHECK (target_revision > 0),
    target_person uuid,
    CHECK (num_nonnulls(target_reference, target_revision, target_person) IN (0, 3)),
    PRIMARY KEY (organization_id, actor_issuer, actor_subject)
);
CREATE TABLE hive_directory_rules (
    organization_id uuid NOT NULL REFERENCES hive_directory_bindings,
    id uuid NOT NULL,
    actor_issuer text NOT NULL,
    actor_subject uuid NOT NULL,
    group_id uuid NOT NULL,
    project_id uuid,
    permission text NOT NULL CHECK (permission IN ('read','write')),
    revision bigint NOT NULL CHECK (revision > 0),
    previewed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    confirmed_at timestamptz,
    revoked_at timestamptz,
    PRIMARY KEY (organization_id,id)
);
CREATE INDEX hive_directory_rules_active ON hive_directory_rules (organization_id,group_id)
    WHERE confirmed_at IS NOT NULL AND revoked_at IS NULL;

-- A grant cannot disappear or change authority while its last delivery
-- could still be accepted. No connection is held across a remote call.
CREATE UNIQUE INDEX hive_permit_membership ON organization_members
    (id,organization_id,issuer,user_id,status);
CREATE UNIQUE INDEX hive_permit_assignment ON organization_member_role_permissions
    (id,member_id,role_permission_id);
CREATE UNIQUE INDEX hive_permit_role ON role_permissions
    (id,organization_id,resource_id,permission_id);
CREATE TABLE hive_directory_permits (
    organization_id uuid PRIMARY KEY REFERENCES hive_directory_bindings,
    permit uuid NOT NULL UNIQUE,
    review_id uuid NOT NULL,
    member_id uuid NOT NULL,
    actor_issuer varchar NOT NULL,
    actor_subject uuid NOT NULL,
    status varchar NOT NULL CHECK (status='active'),
    assignment_id uuid NOT NULL,
    role_id uuid NOT NULL,
    resource_id varchar NOT NULL CHECK (resource_id='organization'),
    permission_id varchar NOT NULL CHECK (permission_id IN ('owner','admin')),
    issued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (member_id,organization_id,actor_issuer,actor_subject,status)
        REFERENCES organization_members(id,organization_id,issuer,user_id,status)
        ON DELETE RESTRICT ON UPDATE RESTRICT,
    FOREIGN KEY (assignment_id,member_id,role_id)
        REFERENCES organization_member_role_permissions(id,member_id,role_permission_id)
        ON DELETE RESTRICT ON UPDATE RESTRICT,
    FOREIGN KEY (role_id,organization_id,resource_id,permission_id)
        REFERENCES role_permissions(id,organization_id,resource_id,permission_id)
        ON DELETE RESTRICT ON UPDATE RESTRICT
);";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(SCHEMA).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Cannot discard directory access evidence".into(),
        ))
    }
}
