use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "CREATE TABLE iam_totp_notices (
                 user_id UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
                 raised_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
             );
             CREATE TABLE iam_totp_recovery (
                 user_id UUID PRIMARY KEY REFERENCES totp_credentials(user_id) ON DELETE CASCADE,
                 enrollment_id UUID NOT NULL,
                 digest BYTEA NOT NULL CHECK(octet_length(digest)=32)
             );
             CREATE TABLE iam_authenticator_changes (
                 user_id UUID PRIMARY KEY REFERENCES totp_credentials(user_id) ON DELETE CASCADE,
                 request_id UUID NOT NULL UNIQUE,
                 previous_id UUID NOT NULL,
                 auth_epoch TEXT NOT NULL,
                 requested_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
                 expires_at TIMESTAMPTZ NOT NULL,
                 recovery BOOLEAN NOT NULL,
                 reference_hash TEXT NOT NULL REFERENCES iam_browser_states(reference_hash) ON DELETE CASCADE,
                 enrollment_id UUID,
                 sealed_seed BYTEA,
                 CHECK ((sealed_seed IS NULL AND enrollment_id IS NULL AND NOT recovery)
                   OR (sealed_seed IS NOT NULL AND octet_length(sealed_seed)=48 AND enrollment_id IS NOT NULL))
             );
             CREATE INDEX iam_authenticator_changes_expiry ON iam_authenticator_changes(expires_at);
             ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
             ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
             CHECK (operation IN ('password','account','mfa','renew','logout','github_start','complete',
                 'signup','signup_complete','github_signup_start','github_signup_complete','github_signup_confirm',
                 'authenticator'));"
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "DO $$ BEGIN
               IF EXISTS (SELECT 1 FROM iam_totp_recovery)
                   OR EXISTS (SELECT 1 FROM iam_authenticator_changes)
                   OR EXISTS (SELECT 1 FROM iam_totp_notices) THEN
                 RAISE EXCEPTION 'Cannot remove active account protection state';
               END IF;
             END $$;
             ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
             ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
             CHECK (operation IN ('password','account','mfa','renew','logout','github_start','complete',
                 'signup','signup_complete','github_signup_start','github_signup_complete','github_signup_confirm'));
             DROP TABLE iam_authenticator_changes;
             DROP TABLE iam_totp_recovery;
             DROP TABLE iam_totp_notices;"
        ).await?;
        Ok(())
    }
}
