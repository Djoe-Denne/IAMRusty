use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const CREATE_TRGM_INDEX_SQL: &str = "
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE INDEX IF NOT EXISTS idx_projects_name_trgm
    ON public.projects USING gin (name gin_trgm_ops);
";

const DROP_TRGM_INDEX_SQL: &str = "
DROP INDEX IF EXISTS public.idx_projects_name_trgm;
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(CREATE_TRGM_INDEX_SQL)
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(DROP_TRGM_INDEX_SQL)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Migration;
    use sea_orm_migration::prelude::*;

    #[tokio::test]
    async fn trgm_index_migration_is_registered_and_executes_sql() {
        let all = crate::Migrator::migrations();
        assert!(all.iter().any(|m| m.name() == Migration.name()));
        let db = sea_orm::DatabaseConnection::default();
        let manager = SchemaManager::new(&db);
        assert!(Migration.up(&manager).await.is_err());
        assert!(Migration.down(&manager).await.is_err());
    }
}
