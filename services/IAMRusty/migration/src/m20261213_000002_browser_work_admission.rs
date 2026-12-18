use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const EXISTING_OPERATIONS: &str =
    "'password','account','mfa','renew','logout','github_start','complete',
     'signup','signup_complete','github_signup_start','github_signup_complete',
     'github_signup_confirm','authenticator'";

fn challenge_constraint(enterprise: bool) -> String {
    let additional = if enterprise {
        ",'enterprise_start'"
    } else {
        ""
    };
    format!(
        "ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
         ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
         CHECK (operation IN ({EXISTING_OPERATIONS}{additional}));"
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = format!(
            "ALTER TABLE iam_browser_states ADD COLUMN work_bound BOOLEAN NOT NULL DEFAULT FALSE;
             CREATE TABLE iam_browser_work_attempts (
                 reference_hash TEXT PRIMARY KEY REFERENCES iam_browser_states(reference_hash)
                     ON DELETE CASCADE,
                 organization_id UUID NOT NULL,
                 entry_reference_id UUID NOT NULL,
                 connection_id UUID NOT NULL,
                 admission TEXT NOT NULL CHECK (octet_length(admission) BETWEEN 1 AND 8192),
                 FOREIGN KEY (organization_id, entry_reference_id)
                     REFERENCES iam_work_signin_references(organization_id, id)
             ); {}",
            challenge_constraint(true),
        );
        manager.get_connection().execute_unprepared(&sql).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = format!(
            "LOCK TABLE iam_browser_states, iam_browser_work_attempts, iam_browser_challenges
                 IN ACCESS EXCLUSIVE MODE;
             DO $$ BEGIN
                 IF EXISTS (SELECT 1 FROM iam_browser_states WHERE work_bound)
                    OR EXISTS (SELECT 1 FROM iam_browser_work_attempts)
                    OR EXISTS (SELECT 1 FROM iam_browser_challenges WHERE operation='enterprise_start')
                 THEN
                     RAISE EXCEPTION 'Cannot remove existing IAM enterprise browser state';
                 END IF;
             END $$;
             DROP TABLE iam_browser_work_attempts;
             ALTER TABLE iam_browser_states DROP COLUMN work_bound;
             {}",
            challenge_constraint(false),
        );
        manager.get_connection().execute_unprepared(&sql).await?;
        Ok(())
    }
}
