use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP_SQL: &str = r"
    ALTER TABLE public.organizations
        ADD COLUMN IF NOT EXISTS archived_at TIMESTAMPTZ,
        ADD COLUMN IF NOT EXISTS archived_by_user_id UUID,
        ADD COLUMN IF NOT EXISTS archived_by_issuer TEXT,
        ADD COLUMN IF NOT EXISTS owner_erased BOOLEAN NOT NULL DEFAULT FALSE;

    CREATE TABLE IF NOT EXISTS public.organization_succession_transfers (
        id UUID PRIMARY KEY,
        organization_id UUID NOT NULL REFERENCES public.organizations(id) ON DELETE CASCADE,
        initiator_user_id UUID,
        initiator_issuer TEXT,
        nominee_user_id UUID NOT NULL,
        nominee_issuer TEXT NOT NULL,
        nominee_email TEXT,
        target_role TEXT NOT NULL DEFAULT 'owner' CHECK (target_role IN ('owner', 'admin')),
        token_digest TEXT NOT NULL UNIQUE,
        status TEXT NOT NULL DEFAULT 'pending'
            CHECK (status IN ('pending', 'accepted', 'declined', 'cancelled', 'expired')),
        expires_at TIMESTAMPTZ NOT NULL,
        resolved_at TIMESTAMPTZ,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        CHECK ((initiator_user_id IS NULL) = (initiator_issuer IS NULL))
    );

    CREATE INDEX IF NOT EXISTS idx_org_succession_transfers_org_id_id
        ON public.organization_succession_transfers (organization_id, id);
    CREATE INDEX IF NOT EXISTS idx_org_succession_transfers_nominee
        ON public.organization_succession_transfers (nominee_user_id, nominee_issuer, status);
    CREATE INDEX IF NOT EXISTS idx_org_succession_transfers_initiator
        ON public.organization_succession_transfers (initiator_user_id, initiator_issuer, status)
        WHERE initiator_user_id IS NOT NULL;
    CREATE UNIQUE INDEX IF NOT EXISTS uq_org_succession_transfers_pending_role
        ON public.organization_succession_transfers (organization_id, target_role)
        WHERE status = 'pending';
    CREATE INDEX IF NOT EXISTS idx_hive_protected_copies_org_record
        ON public.hive_protected_copies (organization_id, record_id);

    ALTER TABLE public.organization_succession_transfers ENABLE ROW LEVEL SECURITY;
    ALTER TABLE public.organization_succession_transfers FORCE ROW LEVEL SECURITY;
    DROP POLICY IF EXISTS org_succession_transfers_select ON public.organization_succession_transfers;
    DROP POLICY IF EXISTS org_succession_transfers_insert ON public.organization_succession_transfers;
    DROP POLICY IF EXISTS org_succession_transfers_update ON public.organization_succession_transfers;
    DROP POLICY IF EXISTS org_succession_transfers_delete ON public.organization_succession_transfers;

    CREATE POLICY org_succession_transfers_select ON public.organization_succession_transfers FOR SELECT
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

    CREATE POLICY org_succession_transfers_insert ON public.organization_succession_transfers FOR INSERT
        WITH CHECK (
            organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        );

    CREATE POLICY org_succession_transfers_update ON public.organization_succession_transfers FOR UPDATE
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

    CREATE POLICY org_succession_transfers_delete ON public.organization_succession_transfers FOR DELETE
        USING (
            organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid
        );

    DO $$
    BEGIN
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hive_app') THEN
            GRANT SELECT, INSERT, UPDATE, DELETE
                ON TABLE public.organization_succession_transfers TO hive_app;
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
            "Organization lifecycle and RLS schema cannot be downgraded automatically".into(),
        ))
    }
}
