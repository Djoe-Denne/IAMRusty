use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const HARDEN_OWNER_SCOPE_SQL: &str = "
-- Remove pre-RLS name/status filtering from the SECURITY DEFINER owner listing
-- helper so private project names and statuses cannot be probed via timing or
-- unescaped LIKE patterns. Filtering by search/status happens strictly after
-- RLS inside the scoped transaction.
DROP FUNCTION IF EXISTS public.list_organization_project_owners(uuid, integer, uuid, text, text);

CREATE OR REPLACE FUNCTION public.list_organization_project_owners(
    p_after uuid,
    p_limit integer
)
RETURNS TABLE (owner_id uuid)
LANGUAGE sql
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
    SELECT DISTINCT p.owner_id
    FROM public.projects p
    WHERE p.owner_type = 'organization'
      AND (p_after IS NULL OR p.owner_id > p_after)
    ORDER BY p.owner_id ASC
    LIMIT GREATEST(1, LEAST(p_limit, 64));
$$;
REVOKE ALL ON FUNCTION public.list_organization_project_owners(uuid, integer) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_app') THEN
        GRANT EXECUTE ON FUNCTION public.list_organization_project_owners(uuid, integer) TO manifesto_app;
    END IF;
END
$$;
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(HARDEN_OWNER_SCOPE_SQL)
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Owner-scope SECURITY DEFINER hardening requires an explicit retention decision and cannot be downgraded automatically"
                .into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::Migration;
    use sea_orm_migration::prelude::*;

    #[tokio::test]
    async fn harden_owner_scope_migration_is_registered_and_forbids_downgrade() {
        let all = crate::Migrator::migrations();
        assert!(all.iter().any(|m| m.name() == Migration.name()));
        let db = sea_orm::DatabaseConnection::default();
        let manager = SchemaManager::new(&db);
        assert!(Migration.up(&manager).await.is_err());
        assert!(Migration.down(&manager).await.is_err());
    }
}
