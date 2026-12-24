use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP_SQL: &str = r"
    ALTER TABLE public.iam_browser_states
        ADD COLUMN IF NOT EXISTS step_up_verified_at TIMESTAMPTZ;

    ALTER TABLE public.iam_browser_session_admission
        ADD COLUMN IF NOT EXISTS step_up_verified_at TIMESTAMPTZ;

    UPDATE public.iam_browser_states
    SET step_up_verified_at = created_at
    WHERE kind = 'session' AND step_up_verified_at IS NULL;

    UPDATE public.iam_browser_session_admission a
    SET step_up_verified_at = s.step_up_verified_at
    FROM public.iam_browser_states s
    WHERE a.reference_hash = s.reference_hash AND a.step_up_verified_at IS NULL;

    CREATE OR REPLACE FUNCTION public.iam_sync_browser_session_admission()
    RETURNS trigger
    LANGUAGE plpgsql
    SECURITY INVOKER
    SET search_path = pg_catalog, pg_temp
    AS $$
    BEGIN
        IF TG_OP = 'TRUNCATE' THEN
            DELETE FROM public.iam_browser_session_admission;
            RETURN NULL;
        END IF;
        IF TG_OP = 'DELETE' THEN
            IF OLD.kind = 'session' THEN
                DELETE FROM public.iam_browser_session_admission
                WHERE reference_hash = OLD.reference_hash;
            END IF;
            RETURN NULL;
        END IF;
        IF TG_OP = 'UPDATE' THEN
            IF OLD.kind = 'session' AND
               (NEW.kind <> 'session' OR OLD.reference_hash <> NEW.reference_hash) THEN
                DELETE FROM public.iam_browser_session_admission
                WHERE reference_hash = OLD.reference_hash;
            END IF;
        END IF;
        IF NEW.kind <> 'session' THEN
            RETURN NULL;
        END IF;

        INSERT INTO public.iam_browser_session_admission (
            reference_hash, issuer, user_id, auth_epoch, public_jwk,
            expires_at, idle_expires_at, terminated, step_up_verified_at
        ) VALUES (
            NEW.reference_hash, NEW.issuer, NEW.user_id, NEW.auth_epoch, NEW.public_jwk,
            NEW.expires_at, NEW.idle_expires_at, NEW.terminated, NEW.step_up_verified_at
        )
        ON CONFLICT (reference_hash) DO UPDATE SET
            issuer = EXCLUDED.issuer,
            user_id = EXCLUDED.user_id,
            auth_epoch = EXCLUDED.auth_epoch,
            public_jwk = EXCLUDED.public_jwk,
            expires_at = EXCLUDED.expires_at,
            idle_expires_at = EXCLUDED.idle_expires_at,
            terminated = EXCLUDED.terminated,
            step_up_verified_at = EXCLUDED.step_up_verified_at;
        RETURN NULL;
    END;
    $$;

    ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
    ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
    CHECK (operation IN (
        'password','account','mfa','renew','logout','step_up','github_start','complete',
        'signup','signup_complete','github_signup_start','github_signup_complete',
        'github_signup_confirm','authenticator','enterprise_start',
        'enterprise_signup_start','enterprise_signup_complete',
        'enterprise_signup_confirm','enterprise_signup_cancel'
    ));
";

const DOWN_SQL: &str = r"
    DELETE FROM public.iam_browser_challenges WHERE operation = 'step_up';
    ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
    ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
    CHECK (operation IN (
        'password','account','mfa','renew','logout','github_start','complete',
        'signup','signup_complete','github_signup_start','github_signup_complete',
        'github_signup_confirm','authenticator','enterprise_start',
        'enterprise_signup_start','enterprise_signup_complete',
        'enterprise_signup_confirm','enterprise_signup_cancel'
    ));

    CREATE OR REPLACE FUNCTION public.iam_sync_browser_session_admission()
    RETURNS trigger
    LANGUAGE plpgsql
    SECURITY INVOKER
    SET search_path = pg_catalog, pg_temp
    AS $$
    BEGIN
        IF TG_OP = 'TRUNCATE' THEN
            DELETE FROM public.iam_browser_session_admission;
            RETURN NULL;
        END IF;
        IF TG_OP = 'DELETE' THEN
            IF OLD.kind = 'session' THEN
                DELETE FROM public.iam_browser_session_admission
                WHERE reference_hash = OLD.reference_hash;
            END IF;
            RETURN NULL;
        END IF;
        IF TG_OP = 'UPDATE' THEN
            IF OLD.kind = 'session' AND
               (NEW.kind <> 'session' OR OLD.reference_hash <> NEW.reference_hash) THEN
                DELETE FROM public.iam_browser_session_admission
                WHERE reference_hash = OLD.reference_hash;
            END IF;
        END IF;
        IF NEW.kind <> 'session' THEN
            RETURN NULL;
        END IF;

        INSERT INTO public.iam_browser_session_admission (
            reference_hash, issuer, user_id, auth_epoch, public_jwk,
            expires_at, idle_expires_at, terminated
        ) VALUES (
            NEW.reference_hash, NEW.issuer, NEW.user_id, NEW.auth_epoch, NEW.public_jwk,
            NEW.expires_at, NEW.idle_expires_at, NEW.terminated
        )
        ON CONFLICT (reference_hash) DO UPDATE SET
            issuer = EXCLUDED.issuer,
            user_id = EXCLUDED.user_id,
            auth_epoch = EXCLUDED.auth_epoch,
            public_jwk = EXCLUDED.public_jwk,
            expires_at = EXCLUDED.expires_at,
            idle_expires_at = EXCLUDED.idle_expires_at,
            terminated = EXCLUDED.terminated;
        RETURN NULL;
    END;
    $$;

    ALTER TABLE public.iam_browser_session_admission DROP COLUMN IF EXISTS step_up_verified_at;
    ALTER TABLE public.iam_browser_states DROP COLUMN IF EXISTS step_up_verified_at;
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
