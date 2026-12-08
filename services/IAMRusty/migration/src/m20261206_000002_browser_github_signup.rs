use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "DO $migration$
             DECLARE legacy_name TEXT;
             BEGIN
                 -- The legacy migration let PostgreSQL name this multi-column check.
                 SELECT checks.conname INTO STRICT legacy_name
                 FROM pg_constraint AS checks
                 JOIN pg_attribute AS column_info
                   ON column_info.attrelid = checks.conrelid
                   AND column_info.attnum = ANY(checks.conkey)
                 WHERE checks.conrelid = 'oauth_transactions'::regclass
                   AND checks.contype = 'c'
                   AND column_info.attname = 'browser_flow_hash';
                 EXECUTE format('ALTER TABLE oauth_transactions DROP CONSTRAINT %I', legacy_name);
             END
             $migration$;
             ALTER TABLE oauth_transactions ADD CONSTRAINT oauth_transactions_browser_flow_hash_check
             CHECK (browser_flow_hash IS NULL OR
                 (operation IN ('login','signup') AND octet_length(browser_flow_hash)=32));
             ALTER TABLE iam_browser_states DROP CONSTRAINT iam_browser_states_kind_check;
             ALTER TABLE iam_browser_states ADD CONSTRAINT iam_browser_states_kind_check
             CHECK (kind IN ('pending','factor','provider_pending','provider_ready',
                 'provider_failed','provider_factor','consumed','session','signup_working','signup_pending',
                 'github_signup_pending','github_signup_ready','github_signup_failed'));
             ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
             ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
             CHECK (operation IN ('password','account','mfa','renew','logout','github_start','complete',
                 'signup','signup_complete','github_signup_start','github_signup_complete','github_signup_confirm'));
             CREATE TABLE iam_browser_signup_transactions (
                 reference_hash TEXT PRIMARY KEY REFERENCES iam_browser_states(reference_hash) ON DELETE CASCADE,
                 transaction_id UUID NOT NULL UNIQUE REFERENCES oauth_transactions(id) ON DELETE CASCADE,
                 outcome TEXT NOT NULL CHECK (outcome IN
                     ('ready','linked','occupied','cancelled','rejected','unavailable'))
             );"
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Invalidate only this mode's pending protocol state, never committed accounts/sessions.
        manager.get_connection().execute_unprepared(
            "DELETE FROM oauth_transactions WHERE id IN
                 (SELECT transaction_id FROM iam_browser_signup_transactions)
                 OR (operation='signup' AND browser_flow_hash IS NOT NULL);
             DROP TABLE iam_browser_signup_transactions;
             DELETE FROM iam_browser_challenges WHERE operation IN
                 ('github_signup_start','github_signup_complete','github_signup_confirm');
             DELETE FROM iam_browser_states WHERE kind IN
                 ('github_signup_pending','github_signup_ready','github_signup_failed');
             ALTER TABLE iam_browser_states DROP CONSTRAINT iam_browser_states_kind_check;
             ALTER TABLE iam_browser_states ADD CONSTRAINT iam_browser_states_kind_check
             CHECK (kind IN ('pending','factor','provider_pending','provider_ready',
                 'provider_failed','provider_factor','consumed','session','signup_working','signup_pending'));
             ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
             ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
             CHECK (operation IN ('password','account','mfa','renew','logout','github_start','complete',
                 'signup','signup_complete'));
             ALTER TABLE oauth_transactions DROP CONSTRAINT oauth_transactions_browser_flow_hash_check;
             ALTER TABLE oauth_transactions ADD CONSTRAINT oauth_transactions_browser_flow_hash_check
             CHECK (browser_flow_hash IS NULL OR (operation='login' AND octet_length(browser_flow_hash)=32));"
        ).await?;
        Ok(())
    }
}
