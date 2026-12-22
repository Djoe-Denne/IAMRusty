-- STORY-040.03 E2 / ADR 0511 Pillar 4b:
-- PostgreSQL DDL vs DML-only (NOBYPASSRLS) role split and purely scalar
-- FORCE ROW LEVEL SECURITY tenant policies across Hive, Manifesto, and Telegraph.
--
-- Strict SQL planner invariant:
--   * Every RLS predicate is purely scalar (`organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid`).
--   * Zero correlated `EXISTS (SELECT ...)` subqueries inside RLS policies.
--   * Every RLS-guarded table has a composite B-tree index leading with `organization_id`.
--   * Runtime service pools connect exclusively as `<svc>_app` (`NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS`).

-- ---------------------------------------------------------------------------
-- 1. Role separation (migrator DDL owner vs DML-only runtime pool)
-- ---------------------------------------------------------------------------
DO $$
DECLARE
    svc TEXT;
BEGIN
    FOREACH svc IN ARRAY ARRAY['hive', 'manifesto', 'telegraph'] LOOP
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = svc || '_migrator') THEN
            EXECUTE format('CREATE ROLE %I NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE', svc || '_migrator');
        END IF;
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = svc || '_app') THEN
            EXECUTE format('CREATE ROLE %I NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS', svc || '_app');
        END IF;
        EXECUTE format('ALTER ROLE %I NOBYPASSRLS', svc || '_app');
    END LOOP;
END
$$;

-- ---------------------------------------------------------------------------
-- 2. Hive tenant tables — scalar FORCE ROW LEVEL SECURITY + leading org index
-- ---------------------------------------------------------------------------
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

ALTER TABLE IF EXISTS organization_roles ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS organization_roles FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS organization_roles_tenant_isolation ON organization_roles;
CREATE POLICY organization_roles_tenant_isolation ON organization_roles
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_organization_roles_org_id_id
    ON organization_roles (organization_id, id);

REVOKE CREATE ON SCHEMA public FROM hive_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON organization_members, organization_invitations, organization_roles TO hive_app;

-- ---------------------------------------------------------------------------
-- 3. Manifesto tenant tables — scalar FORCE ROW LEVEL SECURITY + leading org index
-- ---------------------------------------------------------------------------
ALTER TABLE IF EXISTS projects ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS projects FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS projects_tenant_isolation ON projects;
CREATE POLICY projects_tenant_isolation ON projects
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_projects_org_id_id
    ON projects (organization_id, id);

ALTER TABLE IF EXISTS project_components ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS project_components FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS project_components_tenant_isolation ON project_components;
CREATE POLICY project_components_tenant_isolation ON project_components
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_project_components_org_id_id
    ON project_components (organization_id, id);

REVOKE CREATE ON SCHEMA public FROM manifesto_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON projects, project_components TO manifesto_app;

-- ---------------------------------------------------------------------------
-- 4. Telegraph tenant tables — scalar FORCE ROW LEVEL SECURITY + leading org index
-- ---------------------------------------------------------------------------
ALTER TABLE IF EXISTS notifications ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS notifications FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS notifications_tenant_isolation ON notifications;
CREATE POLICY notifications_tenant_isolation ON notifications
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_notifications_org_id_id
    ON notifications (organization_id, id);

REVOKE CREATE ON SCHEMA public FROM telegraph_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON notifications TO telegraph_app;
