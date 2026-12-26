use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const RLS_SQL: &str = "
ALTER TABLE IF EXISTS projects ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS projects FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS projects_tenant_isolation ON projects;
CREATE POLICY projects_tenant_isolation ON projects
    USING (
        visibility = 'public'
        OR id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR (owner_type = 'organization' AND owner_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
        OR (owner_type = 'personal' AND owner_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
    )
    WITH CHECK (
        (owner_type = 'organization' AND owner_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
        OR (owner_type = 'personal' AND owner_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
    );
CREATE INDEX IF NOT EXISTS idx_projects_owner_type_owner_id_id
    ON projects (owner_type, owner_id, id);

ALTER TABLE IF EXISTS manifesto_custody_deliveries ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS manifesto_custody_deliveries FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS manifesto_custody_deliveries_tenant_isolation ON manifesto_custody_deliveries;
CREATE POLICY manifesto_custody_deliveries_tenant_isolation ON manifesto_custody_deliveries
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_manifesto_custody_deliveries_org_id_record_id
    ON manifesto_custody_deliveries (organization_id, record_id);

ALTER TABLE IF EXISTS project_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS project_members FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS project_members_scope_isolation ON project_members;
CREATE POLICY project_members_scope_isolation ON project_members
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid)
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_project_members_project_id_id
    ON project_members (project_id, id);

ALTER TABLE IF EXISTS project_components ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS project_components FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS project_components_scope_isolation ON project_components;
CREATE POLICY project_components_scope_isolation ON project_components
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid)
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_project_components_project_id_id
    ON project_components (project_id, id);

DO $$
DECLARE
    tbl RECORD;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_app') THEN
        GRANT USAGE ON SCHEMA public TO manifesto_app;
        REVOKE CREATE ON SCHEMA public FROM manifesto_app;
        FOR tbl IN
            SELECT tablename FROM pg_tables
            WHERE schemaname = 'public' AND tablename <> 'seaql_migrations'
        LOOP
            EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE public.%I TO manifesto_app', tbl.tablename);
        END LOOP;
        GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO manifesto_app;
        ALTER DEFAULT PRIVILEGES IN SCHEMA public
            GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO manifesto_app;
        ALTER DEFAULT PRIVILEGES IN SCHEMA public
            GRANT USAGE, SELECT ON SEQUENCES TO manifesto_app;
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
            "Tenant RLS policies require an explicit retention decision and cannot be downgraded automatically"
                .into(),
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
