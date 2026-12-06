use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "ALTER TABLE iam_browser_states DROP CONSTRAINT iam_browser_states_kind_check;
             ALTER TABLE iam_browser_states ADD CONSTRAINT iam_browser_states_kind_check
             CHECK (kind IN ('pending','factor','provider_pending','provider_ready',
                 'provider_failed','provider_factor','consumed','session','signup_working','signup_pending'));
             ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
              ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
              CHECK (operation IN ('password','account','mfa','renew','logout','github_start','complete',
                  'signup','signup_complete'));
              ALTER TABLE iam_browser_states DROP CONSTRAINT iam_browser_states_return_to_check;
              ALTER TABLE iam_browser_states ADD CONSTRAINT iam_browser_states_return_to_check
              CHECK (return_to IN ('/', '/status', '/status/', '/account/settings'));
             CREATE TABLE iam_browser_registrations (
                 reference_hash TEXT PRIMARY KEY REFERENCES iam_browser_states(reference_hash) ON DELETE CASCADE,
                  registration_token TEXT NOT NULL CHECK (octet_length(registration_token) BETWEEN 1 AND 8192),
                  completion_claim UUID
             );"
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "DROP TABLE iam_browser_registrations;
             DELETE FROM iam_browser_challenges WHERE operation IN ('signup','signup_complete');
             DELETE FROM iam_browser_states WHERE kind IN ('signup_working','signup_pending');
             UPDATE iam_browser_states SET return_to='/' WHERE return_to='/account/settings';
             ALTER TABLE iam_browser_states DROP CONSTRAINT iam_browser_states_kind_check;
             ALTER TABLE iam_browser_states ADD CONSTRAINT iam_browser_states_kind_check
             CHECK (kind IN ('pending','factor','provider_pending','provider_ready',
                 'provider_failed','provider_factor','consumed','session'));
             ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
             ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
             CHECK (operation IN ('password','account','mfa','renew','logout','github_start','complete'));
             ALTER TABLE iam_browser_states DROP CONSTRAINT iam_browser_states_return_to_check;
             ALTER TABLE iam_browser_states ADD CONSTRAINT iam_browser_states_return_to_check
             CHECK (return_to IN ('/', '/status', '/status/'));"
        ).await?;
        Ok(())
    }
}
