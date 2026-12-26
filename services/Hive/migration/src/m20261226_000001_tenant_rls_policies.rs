use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const RLS_SQL: &str = "
ALTER TABLE IF EXISTS organizations ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS organizations FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS organizations_tenant_isolation ON organizations;
CREATE POLICY organizations_tenant_isolation ON organizations
    USING (id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);

ALTER TABLE IF EXISTS organization_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS organization_members FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS organization_members_tenant_isolation ON organization_members;
CREATE POLICY organization_members_tenant_isolation ON organization_members
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_organization_members_org_id_id
    ON organization_members (organization_id, id);

ALTER TABLE IF EXISTS organization_invitations ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS organization_invitations FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS organization_invitations_tenant_isolation ON organization_invitations;
CREATE POLICY organization_invitations_tenant_isolation ON organization_invitations
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_organization_invitations_org_id_id
    ON organization_invitations (organization_id, id);

ALTER TABLE IF EXISTS role_permissions ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS role_permissions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS role_permissions_tenant_isolation ON role_permissions;
CREATE POLICY role_permissions_tenant_isolation ON role_permissions
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_role_permissions_org_id_id
    ON role_permissions (organization_id, id);

ALTER TABLE IF EXISTS external_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS external_links FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS external_links_tenant_isolation ON external_links;
CREATE POLICY external_links_tenant_isolation ON external_links
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_external_links_org_id_id
    ON external_links (organization_id, id);

ALTER TABLE IF EXISTS hive_custody ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS hive_custody FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS hive_custody_tenant_isolation ON hive_custody;
CREATE POLICY hive_custody_tenant_isolation ON hive_custody
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);

ALTER TABLE IF EXISTS hive_protected_records ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS hive_protected_records FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS hive_protected_records_tenant_isolation ON hive_protected_records;
CREATE POLICY hive_protected_records_tenant_isolation ON hive_protected_records
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);

ALTER TABLE IF EXISTS hive_project_preparations ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS hive_project_preparations FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS hive_project_preparations_tenant_isolation ON hive_project_preparations;
CREATE POLICY hive_project_preparations_tenant_isolation ON hive_project_preparations
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);

DO $$
DECLARE
    tbl RECORD;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hive_app') THEN
        GRANT USAGE ON SCHEMA public TO hive_app;
        REVOKE CREATE ON SCHEMA public FROM hive_app;
        FOR tbl IN
            SELECT tablename FROM pg_tables
            WHERE schemaname = 'public' AND tablename <> 'seaql_migrations'
        LOOP
            EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE public.%I TO hive_app', tbl.tablename);
        END LOOP;
        GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO hive_app;
        ALTER DEFAULT PRIVILEGES IN SCHEMA public
            GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO hive_app;
        ALTER DEFAULT PRIVILEGES IN SCHEMA public
            GRANT USAGE, SELECT ON SEQUENCES TO hive_app;
    END IF;
END
$$;
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(RLS_SQL).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Tenant RLS policies cannot be downgraded automatically".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::Migration;
    use sea_orm_migration::prelude::*;

    #[tokio::test]
    async fn tenant_rls_migration_is_registered_and_forbids_downgrade() {
        let all = crate::Migrator::migrations();
        assert!(all.iter().any(|m| m.name() == Migration.name()));
        let db = sea_orm::DatabaseConnection::default();
        let manager = SchemaManager::new(&db);
        assert!(Migration.down(&manager).await.is_err());
    }
}
