use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

fn constraints(enabled: bool) -> String {
    let (operations, states) = if enabled {
        (
            ",'enterprise_signup_start','enterprise_signup_complete',
              'enterprise_signup_confirm','enterprise_signup_cancel'",
            ",'enterprise_signup_pending','enterprise_signup_ready',
              'enterprise_signup_preview','enterprise_signup_failed'",
        )
    } else {
        ("", "")
    };
    format!(
        "ALTER TABLE iam_browser_states DROP CONSTRAINT iam_browser_states_kind_check;
         ALTER TABLE iam_browser_states ADD CONSTRAINT iam_browser_states_kind_check
         CHECK (kind IN ('pending','factor','provider_pending','provider_ready',
             'provider_failed','provider_factor','consumed','session','signup_working','signup_pending',
             'github_signup_pending','github_signup_ready','github_signup_failed'{states}));
         ALTER TABLE iam_browser_challenges DROP CONSTRAINT iam_browser_challenges_operation_check;
         ALTER TABLE iam_browser_challenges ADD CONSTRAINT iam_browser_challenges_operation_check
         CHECK (operation IN ('password','account','mfa','renew','logout','github_start','complete',
             'signup','signup_complete','github_signup_start','github_signup_complete',
             'github_signup_confirm','authenticator','enterprise_start'{operations}));"
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(&constraints(true))
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Restoring the closed sets fails rather than deleting live attempts.
        manager
            .get_connection()
            .execute_unprepared(&constraints(false))
            .await?;
        Ok(())
    }
}
