use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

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
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE iam_browser_challenges; DROP TABLE iam_browser_states;")
            .await?;
        Ok(())
    }
}
