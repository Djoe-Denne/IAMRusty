use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP_SQL: &str = r"
    ALTER TABLE public.projects
        ADD COLUMN IF NOT EXISTS archive_reason TEXT
            CHECK (archive_reason IS NULL OR archive_reason IN ('independent', 'organization_archive')),
        ADD COLUMN IF NOT EXISTS archived_at TIMESTAMPTZ,
        ADD COLUMN IF NOT EXISTS archived_by_user_id UUID,
        ADD COLUMN IF NOT EXISTS archived_by_issuer TEXT,
        ADD COLUMN IF NOT EXISTS created_by_erased BOOLEAN NOT NULL DEFAULT FALSE,
        ADD COLUMN IF NOT EXISTS owner_erased BOOLEAN NOT NULL DEFAULT FALSE;

    UPDATE public.projects
    SET archive_reason = 'independent'
    WHERE status = 'archived' AND archive_reason IS NULL;

    CREATE TABLE IF NOT EXISTS public.project_succession_transfers (
        id UUID PRIMARY KEY,
        project_id UUID NOT NULL REFERENCES public.projects(id) ON DELETE CASCADE,
        organization_id UUID,
        initiator_user_id UUID,
        initiator_issuer TEXT,
        nominee_user_id UUID NOT NULL,
        nominee_issuer TEXT NOT NULL,
        nominee_email TEXT,
        token_digest TEXT NOT NULL UNIQUE,
        status TEXT NOT NULL DEFAULT 'pending'
            CHECK (status IN ('pending', 'accepted', 'declined', 'cancelled', 'expired')),
        expires_at TIMESTAMPTZ NOT NULL,
        resolved_at TIMESTAMPTZ,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        CHECK ((initiator_user_id IS NULL) = (initiator_issuer IS NULL))
    );

    CREATE INDEX IF NOT EXISTS idx_project_succession_transfers_project_id_id
        ON public.project_succession_transfers (project_id, id);
    CREATE INDEX IF NOT EXISTS idx_project_succession_transfers_nominee
        ON public.project_succession_transfers (nominee_user_id, nominee_issuer, status);
    CREATE INDEX IF NOT EXISTS idx_project_succession_transfers_initiator
        ON public.project_succession_transfers (initiator_user_id, initiator_issuer, status)
        WHERE initiator_user_id IS NOT NULL;
    CREATE UNIQUE INDEX IF NOT EXISTS uq_project_succession_transfers_pending
        ON public.project_succession_transfers (project_id)
        WHERE status = 'pending';

    ALTER TABLE public.project_succession_transfers ENABLE ROW LEVEL SECURITY;
    ALTER TABLE public.project_succession_transfers FORCE ROW LEVEL SECURITY;
    DROP POLICY IF EXISTS project_succession_transfers_select ON public.project_succession_transfers;
    DROP POLICY IF EXISTS project_succession_transfers_insert ON public.project_succession_transfers;
    DROP POLICY IF EXISTS project_succession_transfers_update ON public.project_succession_transfers;
    DROP POLICY IF EXISTS project_succession_transfers_delete ON public.project_succession_transfers;

    CREATE POLICY project_succession_transfers_select ON public.project_succession_transfers FOR SELECT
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

    CREATE POLICY project_succession_transfers_insert ON public.project_succession_transfers FOR INSERT
        WITH CHECK (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        );

    CREATE POLICY project_succession_transfers_update ON public.project_succession_transfers FOR UPDATE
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

    CREATE POLICY project_succession_transfers_delete ON public.project_succession_transfers FOR DELETE
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
            OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        );

    CREATE TABLE IF NOT EXISTS public.project_contributions (
        id UUID PRIMARY KEY,
        project_id UUID NOT NULL REFERENCES public.projects(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('message', 'draft', 'proposal', 'incorporated')),
        parent_id UUID REFERENCES public.project_contributions(id) ON DELETE SET NULL,
        author_user_id UUID,
        author_issuer TEXT,
        author_display_label TEXT,
        co_author_user_ids UUID[] NOT NULL DEFAULT ARRAY[]::uuid[],
        title TEXT,
        body TEXT NOT NULL DEFAULT '',
        deleted_placeholder BOOLEAN NOT NULL DEFAULT FALSE,
        anonymized BOOLEAN NOT NULL DEFAULT FALSE,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        incorporated_at TIMESTAMPTZ,
        CHECK ((author_user_id IS NULL) = (author_issuer IS NULL))
    );

    CREATE INDEX IF NOT EXISTS idx_project_contributions_project_id_created
        ON public.project_contributions (project_id, created_at ASC, id ASC);
    CREATE INDEX IF NOT EXISTS idx_project_contributions_author
        ON public.project_contributions (author_user_id, author_issuer)
        WHERE author_user_id IS NOT NULL;
    CREATE INDEX IF NOT EXISTS idx_project_contributions_parent
        ON public.project_contributions (parent_id)
        WHERE parent_id IS NOT NULL;
    CREATE INDEX IF NOT EXISTS idx_project_contributions_co_authors_gin
        ON public.project_contributions USING GIN (co_author_user_ids);

    ALTER TABLE public.project_contributions ENABLE ROW LEVEL SECURITY;
    ALTER TABLE public.project_contributions FORCE ROW LEVEL SECURITY;
    DROP POLICY IF EXISTS project_contributions_select ON public.project_contributions;
    DROP POLICY IF EXISTS project_contributions_insert ON public.project_contributions;
    DROP POLICY IF EXISTS project_contributions_update ON public.project_contributions;
    DROP POLICY IF EXISTS project_contributions_delete ON public.project_contributions;

    CREATE POLICY project_contributions_select ON public.project_contributions FOR SELECT
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
            OR (
                author_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
                AND author_issuer = NULLIF(current_setting('app.current_issuer', true), '')
            )
            OR NULLIF(current_setting('app.current_user_id', true), '')::uuid = ANY(co_author_user_ids)
        );

    CREATE POLICY project_contributions_insert ON public.project_contributions FOR INSERT
        WITH CHECK (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        );

    CREATE POLICY project_contributions_update ON public.project_contributions FOR UPDATE
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
            OR (
                author_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
                AND author_issuer = NULLIF(current_setting('app.current_issuer', true), '')
            )
            OR NULLIF(current_setting('app.current_user_id', true), '')::uuid = ANY(co_author_user_ids)
        )
        WITH CHECK (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        );

    CREATE POLICY project_contributions_delete ON public.project_contributions FOR DELETE
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        );

    CREATE TABLE IF NOT EXISTS public.project_contribution_attachments (
        id UUID PRIMARY KEY,
        project_id UUID NOT NULL REFERENCES public.projects(id) ON DELETE CASCADE,
        contribution_id UUID NOT NULL REFERENCES public.project_contributions(id) ON DELETE CASCADE,
        author_user_id UUID,
        author_issuer TEXT,
        file_name TEXT NOT NULL,
        content_type TEXT NOT NULL,
        content_bytes BYTEA NOT NULL,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        CHECK ((author_user_id IS NULL) = (author_issuer IS NULL))
    );

    CREATE INDEX IF NOT EXISTS idx_project_contribution_attachments_contrib
        ON public.project_contribution_attachments (project_id, contribution_id);

    ALTER TABLE public.project_contribution_attachments ENABLE ROW LEVEL SECURITY;
    ALTER TABLE public.project_contribution_attachments FORCE ROW LEVEL SECURITY;
    DROP POLICY IF EXISTS project_contribution_attachments_select ON public.project_contribution_attachments;
    DROP POLICY IF EXISTS project_contribution_attachments_insert ON public.project_contribution_attachments;
    DROP POLICY IF EXISTS project_contribution_attachments_update ON public.project_contribution_attachments;
    DROP POLICY IF EXISTS project_contribution_attachments_delete ON public.project_contribution_attachments;

    CREATE POLICY project_contribution_attachments_select ON public.project_contribution_attachments FOR SELECT
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
            OR (
                author_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
                AND author_issuer = NULLIF(current_setting('app.current_issuer', true), '')
            )
        );

    CREATE POLICY project_contribution_attachments_insert ON public.project_contribution_attachments FOR INSERT
        WITH CHECK (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        );

    CREATE POLICY project_contribution_attachments_update ON public.project_contribution_attachments FOR UPDATE
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        )
        WITH CHECK (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        );

    CREATE POLICY project_contribution_attachments_delete ON public.project_contribution_attachments FOR DELETE
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        );

    CREATE TABLE IF NOT EXISTS public.manifesto_private_material_authors (
        record_id UUID PRIMARY KEY,
        organization_id UUID NOT NULL,
        project_id UUID NOT NULL REFERENCES public.projects(id) ON DELETE CASCADE,
        revision BIGINT NOT NULL CHECK (revision >= 0),
        kind TEXT NOT NULL CHECK (kind IN (
            'message', 'draft', 'attachment_chunk', 'attachment_manifest',
            'search_index', 'embedding', 'prompt', 'generated'
        )),
        parent_record_id UUID,
        author_user_id UUID,
        author_issuer TEXT,
        erased_at TIMESTAMPTZ,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        CHECK ((author_user_id IS NULL) = (author_issuer IS NULL))
    );

    CREATE INDEX IF NOT EXISTS idx_manifesto_private_material_authors_author
        ON public.manifesto_private_material_authors (author_user_id, author_issuer)
        WHERE author_user_id IS NOT NULL;
    CREATE INDEX IF NOT EXISTS idx_manifesto_private_material_authors_project
        ON public.manifesto_private_material_authors (project_id, record_id);

    ALTER TABLE public.manifesto_private_material_authors ENABLE ROW LEVEL SECURITY;
    ALTER TABLE public.manifesto_private_material_authors FORCE ROW LEVEL SECURITY;
    DROP POLICY IF EXISTS manifesto_private_material_authors_select ON public.manifesto_private_material_authors;
    DROP POLICY IF EXISTS manifesto_private_material_authors_insert ON public.manifesto_private_material_authors;
    DROP POLICY IF EXISTS manifesto_private_material_authors_update ON public.manifesto_private_material_authors;
    DROP POLICY IF EXISTS manifesto_private_material_authors_delete ON public.manifesto_private_material_authors;

    CREATE POLICY manifesto_private_material_authors_select ON public.manifesto_private_material_authors FOR SELECT
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
            OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
            OR (
                author_user_id = NULLIF(current_setting('app.current_user_id', true), '')::uuid
                AND author_issuer = NULLIF(current_setting('app.current_issuer', true), '')
            )
        );

    CREATE POLICY manifesto_private_material_authors_insert ON public.manifesto_private_material_authors FOR INSERT
        WITH CHECK (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
        );

    CREATE POLICY manifesto_private_material_authors_update ON public.manifesto_private_material_authors FOR UPDATE
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
            OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        )
        WITH CHECK (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
            OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        );

    CREATE POLICY manifesto_private_material_authors_delete ON public.manifesto_private_material_authors FOR DELETE
        USING (
            project_id = NULLIF(current_setting('app.current_project_id', true), '')::uuid
            OR organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        );

    -- Narrow SECURITY DEFINER lookup returning only project IDs whose created_by
    -- matches an erased account so definitive erasure can set created_by_erased
    -- without bypassing RLS for project content.
    CREATE OR REPLACE FUNCTION public.list_creator_project_ids(p_user_id uuid)
    RETURNS TABLE (project_id uuid)
    LANGUAGE sql
    SECURITY DEFINER
    SET search_path = pg_catalog
    AS $$
        SELECT p.id
        FROM public.projects p
        WHERE p.created_by = p_user_id
          AND NOT p.created_by_erased;
    $$;
    REVOKE ALL ON FUNCTION public.list_creator_project_ids(uuid) FROM PUBLIC;

    CREATE OR REPLACE FUNCTION public.list_archived_by_project_ids(p_user_id uuid, p_issuer text)
    RETURNS TABLE (project_id uuid)
    LANGUAGE sql
    SECURITY DEFINER
    SET search_path = pg_catalog
    AS $$
        SELECT p.id
        FROM public.projects p
        WHERE p.archived_by_user_id = p_user_id
          AND p.archived_by_issuer = p_issuer;
    $$;
    REVOKE ALL ON FUNCTION public.list_archived_by_project_ids(uuid, text) FROM PUBLIC;

    DO $$
    BEGIN
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_rls_lookup')
            AND pg_has_role(current_user, 'manifesto_rls_lookup', 'USAGE')
        THEN
            GRANT USAGE ON SCHEMA public TO manifesto_rls_lookup;
            GRANT SELECT (id, created_by, created_by_erased, archived_by_user_id, archived_by_issuer)
                ON TABLE public.projects TO manifesto_rls_lookup;
            ALTER FUNCTION public.list_creator_project_ids(uuid) OWNER TO manifesto_rls_lookup;
            ALTER FUNCTION public.list_archived_by_project_ids(uuid, text) OWNER TO manifesto_rls_lookup;
        END IF;
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_app') THEN
            GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE
                public.project_succession_transfers,
                public.project_contributions,
                public.project_contribution_attachments,
                public.manifesto_private_material_authors
                TO manifesto_app;
            GRANT EXECUTE ON FUNCTION public.list_creator_project_ids(uuid) TO manifesto_app;
            GRANT EXECUTE ON FUNCTION public.list_archived_by_project_ids(uuid, text) TO manifesto_app;
        END IF;
    END
    $$;
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(UP_SQL).await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Lifecycle archival, transfer, and contribution schema requires an explicit retention decision and cannot be downgraded automatically"
                .into(),
        ))
    }
}
