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
-- Note: `projects` uses (owner_type, owner_id) rather than a bare `organization_id` column.
-- Organization-owned projects are isolated by `app.current_org_id`; personal projects require
-- an explicit `app.current_user_id` binding. `manifesto_custody_deliveries` carries `organization_id`.
ALTER TABLE IF EXISTS projects ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS projects FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS projects_tenant_isolation ON projects;
CREATE POLICY projects_tenant_isolation ON projects
    USING (
        (owner_type = 'organization' AND owner_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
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

REVOKE CREATE ON SCHEMA public FROM manifesto_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON projects, manifesto_custody_deliveries TO manifesto_app;

-- ---------------------------------------------------------------------------
-- 4. Telegraph principal tables — scalar FORCE ROW LEVEL SECURITY + leading user index
-- ---------------------------------------------------------------------------
-- Note: `notifications` is principal-scoped (`user_id`), not organization-scoped.
ALTER TABLE IF EXISTS notifications ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS notifications FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS notifications_tenant_isolation ON notifications;
CREATE POLICY notifications_tenant_isolation ON notifications
    USING (user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
    WITH CHECK (user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_notifications_user_id_id
    ON notifications (user_id, id);

REVOKE CREATE ON SCHEMA public FROM telegraph_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON notifications TO telegraph_app;
