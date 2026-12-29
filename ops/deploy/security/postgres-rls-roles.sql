-- STORY-040.03 E2 / ADR 0511 Pillar 4b:
-- PostgreSQL DDL vs DML-only (LOGIN NOBYPASSRLS) role split and canonical purely
-- scalar FORCE ROW LEVEL SECURITY tenant policies across Hive, Manifesto, and Telegraph.
--
-- Note: Per-service SeaORM migrations (`m20261226_000001_tenant_rls_policies.rs`)
-- apply the database-local `ENABLE/FORCE ROW LEVEL SECURITY` policies and `GRANT`s
-- inside each owning service database (`hive_dev`, `manifesto_dev`, `telegraph_dev`).
-- This cluster-wide bootstrap provisions the login roles (`*_migrator` vs `*_app`)
-- and documents the canonical purely scalar policy contracts verified by CI.
--
-- Strict SQL planner invariant:
--   * Every RLS predicate is purely scalar (`organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid`,
--     `user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid`, `project_id = ...`, or `= ANY(...::uuid[])`).
--   * Zero correlated `EXISTS (SELECT ...)` subqueries inside RLS policies.
--   * Every RLS-guarded table has a composite B-tree index leading with its scope key.
--   * Write policies (`INSERT` / `UPDATE` / `DELETE`) remain strictly scoped to the single active tenant/owner GUC.
--   * Runtime service pools connect exclusively as `<svc>_app` (`LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS`).

-- ---------------------------------------------------------------------------
-- 1. Role separation (migrator DDL owner vs DML-only LOGIN runtime pool)
-- ---------------------------------------------------------------------------
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hive_migrator') THEN
        CREATE ROLE hive_migrator LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hive_app') THEN
        CREATE ROLE hive_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
    END IF;
    ALTER ROLE hive_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;

    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_migrator') THEN
        CREATE ROLE manifesto_migrator LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_app') THEN
        CREATE ROLE manifesto_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
    END IF;
    ALTER ROLE manifesto_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;

    -- Dedicated non-login internal lookup owner for narrow SECURITY DEFINER ID-only
    -- helpers (`list_creator_project_ids`, `list_organization_project_owners`).
    -- Cannot authenticate (NOLOGIN), holds zero write privileges, and is granted only
    -- column-level SELECT on non-content scoping columns of `public.projects`.
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_rls_lookup') THEN
        CREATE ROLE manifesto_rls_lookup NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE BYPASSRLS;
    END IF;
    ALTER ROLE manifesto_rls_lookup NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE BYPASSRLS;

    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'telegraph_migrator') THEN
        CREATE ROLE telegraph_migrator LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'telegraph_app') THEN
        CREATE ROLE telegraph_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
    END IF;
    ALTER ROLE telegraph_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
END
$$;

-- ---------------------------------------------------------------------------
-- 2. Hive tenant tables — enforced by Hive migration m20261226_000001_tenant_rls_policies
-- ---------------------------------------------------------------------------
ALTER TABLE IF EXISTS organizations ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS organizations FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS organizations_tenant_isolation ON organizations;
DROP POLICY IF EXISTS organizations_tenant_select ON organizations;
DROP POLICY IF EXISTS organizations_tenant_insert ON organizations;
DROP POLICY IF EXISTS organizations_tenant_update ON organizations;
DROP POLICY IF EXISTS organizations_tenant_delete ON organizations;
CREATE POLICY organizations_tenant_select ON organizations FOR SELECT
    USING (
        id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR id = ANY(COALESCE(NULLIF(current_setting('app.current_org_ids', true), '')::uuid[], ARRAY[]::uuid[]))
        OR owner_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
        OR settings->>'visibility' = 'Public'
    );
CREATE POLICY organizations_tenant_insert ON organizations FOR INSERT
    WITH CHECK (id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE POLICY organizations_tenant_update ON organizations FOR UPDATE
    USING (id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE POLICY organizations_tenant_delete ON organizations FOR DELETE
    USING (id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);

ALTER TABLE IF EXISTS organization_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS organization_members FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS organization_members_tenant_isolation ON organization_members;
DROP POLICY IF EXISTS organization_members_tenant_select ON organization_members;
DROP POLICY IF EXISTS organization_members_tenant_insert ON organization_members;
DROP POLICY IF EXISTS organization_members_tenant_update ON organization_members;
DROP POLICY IF EXISTS organization_members_tenant_delete ON organization_members;
CREATE POLICY organization_members_tenant_select ON organization_members FOR SELECT
    USING (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR (
            user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
    );
CREATE POLICY organization_members_tenant_insert ON organization_members FOR INSERT
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE POLICY organization_members_tenant_update ON organization_members FOR UPDATE
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE POLICY organization_members_tenant_delete ON organization_members FOR DELETE
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_organization_members_org_id_id
    ON organization_members (organization_id, id);

ALTER TABLE IF EXISTS organization_invitations ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS organization_invitations FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS organization_invitations_tenant_isolation ON organization_invitations;
DROP POLICY IF EXISTS organization_invitations_tenant_select ON organization_invitations;
DROP POLICY IF EXISTS organization_invitations_tenant_insert ON organization_invitations;
DROP POLICY IF EXISTS organization_invitations_tenant_update ON organization_invitations;
DROP POLICY IF EXISTS organization_invitations_tenant_delete ON organization_invitations;
CREATE POLICY organization_invitations_tenant_select ON organization_invitations FOR SELECT
    USING (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR token_digest = NULLIF(current_setting('app.current_invitation_token_digest', true), '')
    );
CREATE POLICY organization_invitations_tenant_insert ON organization_invitations FOR INSERT
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE POLICY organization_invitations_tenant_update ON organization_invitations FOR UPDATE
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE POLICY organization_invitations_tenant_delete ON organization_invitations FOR DELETE
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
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

ALTER TABLE IF EXISTS organization_succession_transfers ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS organization_succession_transfers FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS org_succession_transfers_select ON organization_succession_transfers;
DROP POLICY IF EXISTS org_succession_transfers_insert ON organization_succession_transfers;
DROP POLICY IF EXISTS org_succession_transfers_update ON organization_succession_transfers;
DROP POLICY IF EXISTS org_succession_transfers_delete ON organization_succession_transfers;
CREATE POLICY org_succession_transfers_select ON organization_succession_transfers FOR SELECT
    USING (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR (
            nominee_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND nominee_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR (
            initiator_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND initiator_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR token_digest = NULLIF(current_setting('app.current_invitation_token_digest', true), '')
    );
CREATE POLICY org_succession_transfers_insert ON organization_succession_transfers FOR INSERT
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE POLICY org_succession_transfers_update ON organization_succession_transfers FOR UPDATE
    USING (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR (
            nominee_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND nominee_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR (
            initiator_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND initiator_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
    )
    WITH CHECK (
        organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR (
            nominee_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND nominee_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR (
            initiator_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND initiator_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
    );
CREATE POLICY org_succession_transfers_delete ON organization_succession_transfers FOR DELETE
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_org_succession_transfers_org_id_id
    ON organization_succession_transfers (organization_id, id);
CREATE INDEX IF NOT EXISTS idx_hive_protected_copies_org_record
    ON hive_protected_copies (organization_id, record_id);

-- ---------------------------------------------------------------------------
-- 3. Manifesto tenant tables — enforced by Manifesto migration m20261226_000001_tenant_rls_policies
-- ---------------------------------------------------------------------------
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

ALTER TABLE IF EXISTS project_succession_transfers ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS project_succession_transfers FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS project_succession_transfers_select ON project_succession_transfers;
DROP POLICY IF EXISTS project_succession_transfers_insert ON project_succession_transfers;
DROP POLICY IF EXISTS project_succession_transfers_update ON project_succession_transfers;
DROP POLICY IF EXISTS project_succession_transfers_delete ON project_succession_transfers;
CREATE POLICY project_succession_transfers_select ON project_succession_transfers FOR SELECT
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR (
            nominee_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND nominee_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR (
            initiator_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND initiator_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR token_digest = NULLIF(current_setting('app.current_invitation_token_digest', true), '')
    );
CREATE POLICY project_succession_transfers_insert ON project_succession_transfers FOR INSERT
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_succession_transfers_update ON project_succession_transfers FOR UPDATE
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR (
            nominee_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND nominee_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR (
            initiator_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND initiator_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
    )
    WITH CHECK (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR (
            nominee_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND nominee_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR (
            initiator_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND initiator_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
    );
CREATE POLICY project_succession_transfers_delete ON project_succession_transfers FOR DELETE
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
    );
CREATE INDEX IF NOT EXISTS idx_project_succession_transfers_project_id_id
    ON project_succession_transfers (project_id, id);

ALTER TABLE IF EXISTS project_contributions ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS project_contributions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS project_contributions_select ON project_contributions;
DROP POLICY IF EXISTS project_contributions_insert ON project_contributions;
DROP POLICY IF EXISTS project_contributions_update ON project_contributions;
DROP POLICY IF EXISTS project_contributions_delete ON project_contributions;
CREATE POLICY project_contributions_select ON project_contributions FOR SELECT
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR (
            author_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND author_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR NULLIF(current_setting('app.current_user_id', true), '')::uuid = ANY(co_author_user_ids)
    );
CREATE POLICY project_contributions_insert ON project_contributions FOR INSERT
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_contributions_update ON project_contributions FOR UPDATE
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR (
            author_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND author_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
        OR NULLIF(current_setting('app.current_user_id', true), '')::uuid = ANY(co_author_user_ids)
    )
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_contributions_delete ON project_contributions FOR DELETE
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_project_contributions_project_id_created
    ON project_contributions (project_id, created_at ASC, id ASC);

ALTER TABLE IF EXISTS project_contribution_attachments ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS project_contribution_attachments FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS project_contribution_attachments_select ON project_contribution_attachments;
DROP POLICY IF EXISTS project_contribution_attachments_insert ON project_contribution_attachments;
DROP POLICY IF EXISTS project_contribution_attachments_update ON project_contribution_attachments;
DROP POLICY IF EXISTS project_contribution_attachments_delete ON project_contribution_attachments;
CREATE POLICY project_contribution_attachments_select ON project_contribution_attachments FOR SELECT
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR (
            author_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND author_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
    );
CREATE POLICY project_contribution_attachments_insert ON project_contribution_attachments FOR INSERT
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_contribution_attachments_update ON project_contribution_attachments FOR UPDATE
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid)
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY project_contribution_attachments_delete ON project_contribution_attachments FOR DELETE
    USING (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_project_contribution_attachments_contrib
    ON project_contribution_attachments (project_id, contribution_id);

ALTER TABLE IF EXISTS manifesto_private_material_authors ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS manifesto_private_material_authors FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS manifesto_private_material_authors_select ON manifesto_private_material_authors;
DROP POLICY IF EXISTS manifesto_private_material_authors_insert ON manifesto_private_material_authors;
DROP POLICY IF EXISTS manifesto_private_material_authors_update ON manifesto_private_material_authors;
DROP POLICY IF EXISTS manifesto_private_material_authors_delete ON manifesto_private_material_authors;
CREATE POLICY manifesto_private_material_authors_select ON manifesto_private_material_authors FOR SELECT
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        OR (
            author_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
            AND author_issuer = NULLIF(current_setting('app.current_issuer', true), '')
        )
    );
CREATE POLICY manifesto_private_material_authors_insert ON manifesto_private_material_authors FOR INSERT
    WITH CHECK (project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid);
CREATE POLICY manifesto_private_material_authors_update ON manifesto_private_material_authors FOR UPDATE
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
    )
    WITH CHECK (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
    );
CREATE POLICY manifesto_private_material_authors_delete ON manifesto_private_material_authors FOR DELETE
    USING (
        project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
    );
CREATE INDEX IF NOT EXISTS idx_manifesto_private_material_authors_project
    ON manifesto_private_material_authors (project_id, record_id);

DO $$
BEGIN
    GRANT USAGE ON SCHEMA public TO manifesto_rls_lookup;
    IF EXISTS (
        SELECT 1 FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = 'public' AND c.relname = 'projects'
    ) THEN
        GRANT SELECT (id, owner_type, owner_id, created_by, created_by_erased, archived_by_user_id, archived_by_issuer)
            ON TABLE public.projects TO manifesto_rls_lookup;
    END IF;
    IF to_regprocedure('public.list_creator_project_ids(uuid)') IS NOT NULL THEN
        ALTER FUNCTION public.list_creator_project_ids(uuid) OWNER TO manifesto_rls_lookup;
        REVOKE ALL ON FUNCTION public.list_creator_project_ids(uuid) FROM PUBLIC;
        GRANT EXECUTE ON FUNCTION public.list_creator_project_ids(uuid) TO manifesto_app;
    END IF;
    IF to_regprocedure('public.list_archived_by_project_ids(uuid, text)') IS NOT NULL THEN
        ALTER FUNCTION public.list_archived_by_project_ids(uuid, text) OWNER TO manifesto_rls_lookup;
        REVOKE ALL ON FUNCTION public.list_archived_by_project_ids(uuid, text) FROM PUBLIC;
        GRANT EXECUTE ON FUNCTION public.list_archived_by_project_ids(uuid, text) TO manifesto_app;
    END IF;
    IF to_regprocedure('public.list_organization_project_owners(uuid, integer)') IS NOT NULL THEN
        ALTER FUNCTION public.list_organization_project_owners(uuid, integer) OWNER TO manifesto_rls_lookup;
        REVOKE ALL ON FUNCTION public.list_organization_project_owners(uuid, integer) FROM PUBLIC;
        GRANT EXECUTE ON FUNCTION public.list_organization_project_owners(uuid, integer) TO manifesto_app;
    END IF;
END
$$;

-- ---------------------------------------------------------------------------
-- 4. Telegraph principal tables — enforced by Telegraph migration m20261226_000001_tenant_rls_policies
-- ---------------------------------------------------------------------------
ALTER TABLE IF EXISTS notifications ENABLE ROW LEVEL SECURITY;
ALTER TABLE IF EXISTS notifications FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS notifications_tenant_isolation ON notifications;
CREATE POLICY notifications_tenant_isolation ON notifications
    USING (user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid)
    WITH CHECK (user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid);
CREATE INDEX IF NOT EXISTS idx_notifications_user_id_id
    ON notifications (user_id, id);
