use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const RLS_SQL: &str = "
ALTER TABLE IF EXISTS projects ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS projects FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS projects_tenant_isolation ON projects;
DROP POLICY IF EXISTS projects_tenant_select ON projects;
DROP POLICY IF EXISTS projects_tenant_insert ON projects;
DROP POLICY IF EXISTS projects_tenant_update ON projects;
DROP POLICY IF EXISTS projects_tenant_delete ON projects;
CREATE POLICY projects_tenant_select ON projects FOR SELECT
    USING (
        visibility = 'public'
        OR id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR id = ANY(COALESCE(NULLIF(current_setting('app.current_project_ids', true), '')::uuid[], ARRAY[]::uuid[]))
        OR (owner_type = 'organization' AND (
            owner_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
            OR owner_id = ANY(COALESCE(NULLIF(current_setting('app.current_org_ids', true), '')::uuid[], ARRAY[]::uuid[]))
        ))
        OR (owner_type = 'personal' AND owner_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
    );
CREATE POLICY projects_tenant_insert ON projects FOR INSERT
    WITH CHECK (
        (owner_type = 'organization' AND owner_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
        OR (owner_type = 'personal' AND owner_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
    );
CREATE POLICY projects_tenant_update ON projects FOR UPDATE
    USING (
        id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR (owner_type = 'organization' AND owner_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
        OR (owner_type = 'personal' AND owner_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
    )
    WITH CHECK (
        (owner_type = 'organization' AND owner_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
        OR (owner_type = 'personal' AND owner_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
    );
CREATE POLICY projects_tenant_delete ON projects FOR DELETE
    USING (
        id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        AND (
            (owner_type = 'organization' AND owner_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
            OR (owner_type = 'personal' AND owner_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
        )
    );
CREATE INDEX IF NOT EXISTS idx_projects_owner_type_owner_id_id
    ON projects (owner_type, owner_id, id);

ALTER TABLE IF EXISTS manifesto_custody_deliveries ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS manifesto_custody_deliveries FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS manifesto_custody_deliveries_tenant_isolation ON manifesto_custody_deliveries;
DROP POLICY IF EXISTS manifesto_custody_deliveries_tenant_select ON manifesto_custody_deliveries;
DROP POLICY IF EXISTS manifesto_custody_deliveries_tenant_insert ON manifesto_custody_deliveries;
DROP POLICY IF EXISTS manifesto_custody_deliveries_tenant_update ON manifesto_custody_deliveries;
DROP POLICY IF EXISTS manifesto_custody_deliveries_tenant_delete ON manifesto_custody_deliveries;
CREATE POLICY manifesto_custody_deliveries_tenant_select ON manifesto_custody_deliveries FOR SELECT
    USING (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR record_id = NULLIF(current_setting('app.current_record_id', true), '')::uuid
    );
CREATE POLICY manifesto_custody_deliveries_tenant_insert ON manifesto_custody_deliveries FOR INSERT
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE POLICY manifesto_custody_deliveries_tenant_update ON manifesto_custody_deliveries FOR UPDATE
    USING (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR record_id = NULLIF(current_setting('app.current_record_id', true), '')::uuid
    )
    WITH CHECK (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR record_id = NULLIF(current_setting('app.current_record_id', true), '')::uuid
    );
CREATE POLICY manifesto_custody_deliveries_tenant_delete ON manifesto_custody_deliveries FOR DELETE
    USING (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR record_id = NULLIF(current_setting('app.current_record_id', true), '')::uuid
    );
CREATE INDEX IF NOT EXISTS idx_manifesto_custody_deliveries_org_id_record_id
    ON manifesto_custody_deliveries (organization_id, record_id);

ALTER TABLE IF EXISTS project_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS project_members FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS project_members_scope_isolation ON project_members;
DROP POLICY IF EXISTS project_members_scope_select ON project_members;
DROP POLICY IF EXISTS project_members_scope_insert ON project_members;
DROP POLICY IF EXISTS project_members_scope_update ON project_members;
DROP POLICY IF EXISTS project_members_scope_delete ON project_members;
CREATE POLICY project_members_scope_select ON project_members FOR SELECT
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
    );
CREATE POLICY project_members_scope_insert ON project_members FOR INSERT
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_members_scope_update ON project_members FOR UPDATE
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid)
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_members_scope_delete ON project_members FOR DELETE
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_project_members_project_id_id
    ON project_members (project_id, id);

ALTER TABLE IF EXISTS project_components ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS project_components FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS project_components_scope_isolation ON project_components;
DROP POLICY IF EXISTS project_components_scope_select ON project_components;
DROP POLICY IF EXISTS project_components_scope_insert ON project_components;
DROP POLICY IF EXISTS project_components_scope_update ON project_components;
DROP POLICY IF EXISTS project_components_scope_delete ON project_components;
CREATE POLICY project_components_scope_select ON project_components FOR SELECT
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR id = NULLIF(current_setting('app.current_component_id', true), '')::uuid
    );
CREATE POLICY project_components_scope_insert ON project_components FOR INSERT
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_components_scope_update ON project_components FOR UPDATE
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid)
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_components_scope_delete ON project_components FOR DELETE
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_project_components_project_id_id
    ON project_components (project_id, id);

-- Narrow SECURITY DEFINER helpers for cross-organization directory scoping
-- (returns only distinct owner_id UUIDs, never project content) and background
-- custody delivery outbox claiming (returns at most 4 due delivery rows).
CREATE OR REPLACE FUNCTION public.list_organization_project_owners(
    p_after uuid,
    p_limit integer,
    p_owner_id uuid,
    p_status text,
    p_search text
)
RETURNS TABLE (owner_id uuid)
LANGUAGE sql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT DISTINCT p.owner_id
    FROM public.projects p
    WHERE p.owner_type = 'organization'
      AND (p_owner_id IS NULL OR p.owner_id = p_owner_id)
      AND (p_status IS NULL OR p.status = p_status)
      AND (p_search IS NULL OR p.name LIKE ('%' || p_search || '%'))
      AND (p_after IS NULL OR p.owner_id > p_after)
    ORDER BY p.owner_id ASC
    LIMIT GREATEST(1, LEAST(p_limit, 64));
$$;
REVOKE ALL ON FUNCTION public.list_organization_project_owners(uuid, integer, uuid, text, text) FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.claim_due_manifesto_custody_deliveries()
RETURNS SETOF public.manifesto_custody_deliveries
LANGUAGE sql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    WITH due AS (
        SELECT record_id FROM public.manifesto_custody_deliveries
        WHERE due_at <= clock_timestamp()
        ORDER BY due_at, record_id
        LIMIT 4
        FOR UPDATE SKIP LOCKED
    )
    UPDATE public.manifesto_custody_deliveries d
    SET committed = COALESCE(d.committed, false),
        due_at = clock_timestamp() + interval '1 minute'
    FROM due
    WHERE d.record_id = due.record_id
    RETURNING d.*;
$$;
REVOKE ALL ON FUNCTION public.claim_due_manifesto_custody_deliveries() FROM PUBLIC;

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
        GRANT EXECUTE ON FUNCTION public.list_organization_project_owners(uuid, integer, uuid, text, text) TO manifesto_app;
        GRANT EXECUTE ON FUNCTION public.claim_due_manifesto_custody_deliveries() TO manifesto_app;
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
