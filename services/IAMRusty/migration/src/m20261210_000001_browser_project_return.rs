use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE iam_browser_states
                     DROP CONSTRAINT iam_browser_states_return_to_check,
                     ADD CONSTRAINT iam_browser_states_return_to_check CHECK (
                         return_to IN ('/', '/status', '/status/', '/account/settings')
                         OR return_to ~ '^/projects/[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$'
                     );",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "UPDATE iam_browser_states SET return_to = '/' WHERE return_to LIKE '/projects/%';
                 ALTER TABLE iam_browser_states
                     DROP CONSTRAINT iam_browser_states_return_to_check,
                     ADD CONSTRAINT iam_browser_states_return_to_check CHECK (
                         return_to IN ('/', '/status', '/status/', '/account/settings')
                     );",
            )
            .await?;
        Ok(())
    }
}
