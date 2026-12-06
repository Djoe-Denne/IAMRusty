use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

// Pending authentication rows contain data that must never reach the subscriber.
// The projection is maintained in the transaction changing the IAM session.
const SESSION_PROJECTION: &str = r"
    CREATE TABLE public.iam_browser_session_admission (
        reference_hash TEXT PRIMARY KEY CHECK (length(reference_hash) = 64),
        issuer TEXT NOT NULL,
        user_id UUID NOT NULL,
        auth_epoch TEXT NOT NULL,
        public_jwk TEXT NOT NULL CHECK (octet_length(public_jwk) <= 2048),
        expires_at TIMESTAMPTZ NOT NULL,
        idle_expires_at TIMESTAMPTZ NOT NULL,
        terminated BOOLEAN NOT NULL
    );

    CREATE FUNCTION public.iam_sync_browser_session_admission()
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

    CREATE TRIGGER iam_browser_session_admission_changed
    AFTER INSERT OR UPDATE OR DELETE ON public.iam_browser_states
    FOR EACH ROW EXECUTE FUNCTION public.iam_sync_browser_session_admission();

    CREATE TRIGGER iam_browser_session_admission_truncated
    AFTER TRUNCATE ON public.iam_browser_states
    FOR EACH STATEMENT EXECUTE FUNCTION public.iam_sync_browser_session_admission();
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "CREATE TABLE iam_browser_states (
                reference_hash TEXT PRIMARY KEY CHECK (length(reference_hash) = 64),
                issuer TEXT NOT NULL,
                kind TEXT NOT NULL CHECK (kind IN (
                    'pending', 'factor', 'provider_pending', 'provider_ready',
                    'provider_failed', 'provider_factor', 'consumed', 'session'
                )),
                public_jwk TEXT NOT NULL CHECK (octet_length(public_jwk) <= 2048),
                user_id UUID REFERENCES users(id) ON DELETE CASCADE,
                auth_epoch TEXT,
                password_hash TEXT,
                verified_email_id UUID REFERENCES user_emails(id) ON DELETE CASCADE,
                provider_subject TEXT,
                provider_error TEXT CHECK (provider_error IN ('cancelled', 'rejected', 'unavailable')),
                return_to TEXT NOT NULL DEFAULT '/' CHECK (return_to IN ('/', '/status', '/status/')),
                created_at TIMESTAMPTZ NOT NULL,
                expires_at TIMESTAMPTZ NOT NULL,
                idle_expires_at TIMESTAMPTZ NOT NULL,
                terminated BOOLEAN NOT NULL DEFAULT FALSE,
                CHECK (expires_at > created_at),
                CHECK (kind <> 'session' OR
                    (user_id IS NOT NULL AND auth_epoch IS NOT NULL AND password_hash IS NULL)),
                CHECK (kind <> 'factor' OR (user_id IS NOT NULL AND auth_epoch IS NOT NULL
                    AND password_hash IS NOT NULL AND verified_email_id IS NOT NULL))
            );
            CREATE INDEX iam_browser_states_expiry ON iam_browser_states(expires_at);
            CREATE TABLE iam_browser_challenges (
                nonce_hash TEXT PRIMARY KEY CHECK (length(nonce_hash) = 64),
                reference_hash TEXT NOT NULL REFERENCES iam_browser_states(reference_hash)
                    ON DELETE CASCADE,
                operation TEXT NOT NULL CHECK (operation IN
                    ('password', 'account', 'mfa', 'renew', 'logout', 'github_start', 'complete')),
                method TEXT NOT NULL CHECK (method IN ('GET', 'POST')),
                uri TEXT NOT NULL,
                issued_at TIMESTAMPTZ NOT NULL,
                expires_at TIMESTAMPTZ NOT NULL,
                consumed BOOLEAN NOT NULL DEFAULT FALSE,
                CHECK (expires_at > issued_at AND expires_at <= issued_at + INTERVAL '60 seconds')
            );
            CREATE INDEX iam_browser_challenges_reference
                ON iam_browser_challenges(reference_hash);
             CREATE INDEX iam_browser_challenges_expiry ON iam_browser_challenges(expires_at);"
        ).await?;
        manager
            .get_connection()
            .execute_unprepared(SESSION_PROJECTION)
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DROP TABLE iam_browser_challenges;
                 DROP TABLE iam_browser_states;
                 DROP FUNCTION public.iam_sync_browser_session_admission();
                 DROP TABLE public.iam_browser_session_admission;",
            )
            .await?;
        Ok(())
    }
}
