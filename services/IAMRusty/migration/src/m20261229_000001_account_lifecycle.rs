use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP_SQL: &str = r"
    ALTER TABLE public.users
        ADD COLUMN IF NOT EXISTS lifecycle_status TEXT NOT NULL DEFAULT 'active'
            CHECK (lifecycle_status IN ('active', 'suspended', 'pending_deletion', 'erased')),
        ADD COLUMN IF NOT EXISTS suspended_at TIMESTAMPTZ,
        ADD COLUMN IF NOT EXISTS deletion_requested_at TIMESTAMPTZ,
        ADD COLUMN IF NOT EXISTS erasure_due_at TIMESTAMPTZ,
        ADD COLUMN IF NOT EXISTS erasure_claimed_at TIMESTAMPTZ,
        ADD COLUMN IF NOT EXISTS erasure_next_attempt_at TIMESTAMPTZ,
        ADD COLUMN IF NOT EXISTS erased_at TIMESTAMPTZ;

    CREATE INDEX IF NOT EXISTS idx_users_pending_deletion_due
        ON public.users (erasure_due_at)
        WHERE lifecycle_status = 'pending_deletion';

    CREATE TABLE IF NOT EXISTS public.iam_deletion_followup_tokens (
        token_digest TEXT PRIMARY KEY,
        user_id UUID NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
        expires_at TIMESTAMPTZ NOT NULL,
        revoked_at TIMESTAMPTZ,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
    );

    CREATE INDEX IF NOT EXISTS idx_iam_deletion_followup_tokens_user_exp
        ON public.iam_deletion_followup_tokens (user_id, expires_at);

    CREATE TABLE IF NOT EXISTS public.iam_lifecycle_challenges (
        id UUID PRIMARY KEY,
        user_id UUID NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
        purpose TEXT NOT NULL CHECK (purpose IN ('reactivate', 'follow_up')),
        code_digest TEXT NOT NULL,
        failed_attempts INTEGER NOT NULL DEFAULT 0,
        expires_at TIMESTAMPTZ NOT NULL,
        consumed_at TIMESTAMPTZ,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
    );

    CREATE INDEX IF NOT EXISTS idx_iam_lifecycle_challenges_user_purpose
        ON public.iam_lifecycle_challenges (user_id, purpose, expires_at);

    CREATE INDEX IF NOT EXISTS idx_user_emails_lower_email
        ON public.user_emails (LOWER(email));
    CREATE INDEX IF NOT EXISTS idx_user_emails_user_id
        ON public.user_emails (user_id);
    CREATE INDEX IF NOT EXISTS idx_iam_browser_states_user_id
        ON public.iam_browser_states (user_id);
    CREATE INDEX IF NOT EXISTS idx_refresh_tokens_user_id
        ON public.refresh_tokens (user_id);
    CREATE INDEX IF NOT EXISTS idx_provider_tokens_user_id
        ON public.provider_tokens (user_id);
    CREATE INDEX IF NOT EXISTS idx_oauth_transactions_target_user_id
        ON public.oauth_transactions (target_user_id);
    CREATE INDEX IF NOT EXISTS idx_iam_browser_link_attempts_user_id
        ON public.iam_browser_link_attempts (user_id);
    CREATE INDEX IF NOT EXISTS idx_user_email_verification_lower_email
        ON public.user_email_verification (LOWER(email));
";

const DOWN_SQL: &str = r"
    DROP INDEX IF EXISTS public.idx_user_email_verification_lower_email;
    DROP INDEX IF EXISTS public.idx_iam_browser_link_attempts_user_id;
    DROP INDEX IF EXISTS public.idx_oauth_transactions_target_user_id;
    DROP INDEX IF EXISTS public.idx_provider_tokens_user_id;
    DROP INDEX IF EXISTS public.idx_refresh_tokens_user_id;
    DROP INDEX IF EXISTS public.idx_iam_browser_states_user_id;
    DROP INDEX IF EXISTS public.idx_user_emails_user_id;
    DROP INDEX IF EXISTS public.idx_user_emails_lower_email;
    DROP TABLE IF EXISTS public.iam_lifecycle_challenges;
    DROP TABLE IF EXISTS public.iam_deletion_followup_tokens;
    DROP INDEX IF EXISTS public.idx_users_pending_deletion_due;
    ALTER TABLE public.users
        DROP COLUMN IF EXISTS erased_at,
        DROP COLUMN IF EXISTS erasure_next_attempt_at,
        DROP COLUMN IF EXISTS erasure_claimed_at,
        DROP COLUMN IF EXISTS erasure_due_at,
        DROP COLUMN IF EXISTS deletion_requested_at,
        DROP COLUMN IF EXISTS suspended_at,
        DROP COLUMN IF EXISTS lifecycle_status;
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(UP_SQL).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(DOWN_SQL)
            .await?;
        Ok(())
    }
}
