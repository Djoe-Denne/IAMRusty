use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

// The signed Test ID identifies immutable candidate history. It never selects
// a user to sign in or link. Adapt the original operation and target checks.
const DROP_CHECKS: &str = "
    ALTER TABLE oauth_transactions
        DROP CONSTRAINT oauth_transactions_operation_check,
        DROP CONSTRAINT oauth_transactions_check,
        DROP CONSTRAINT oauth_transactions_browser_flow_hash_check;";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(&format!(
            "{DROP_CHECKS}
            ALTER TABLE oauth_transactions
                ADD CONSTRAINT oauth_transactions_operation_check
                    CHECK (operation IN ('login','signup','link','relink','test')),
                ADD CONSTRAINT oauth_transactions_check
                    CHECK ((operation IN ('login','signup','test') AND target_user_id IS NULL)
                        OR (operation IN ('link','relink') AND target_user_id IS NOT NULL)),
                ADD CONSTRAINT oauth_transactions_browser_flow_hash_check
                    CHECK ((operation='test' AND
                            ((consumed_at IS NULL AND browser_flow_hash IS NOT NULL
                                AND octet_length(browser_flow_hash)=32 AND pkce_verifier IS NOT NULL
                                AND authentication_nonce IS NOT NULL)
                            OR (consumed_at IS NOT NULL AND browser_flow_hash IS NULL
                                AND pkce_verifier IS NULL AND authentication_nonce IS NULL)))
                        OR (operation<>'test' AND (browser_flow_hash IS NULL OR
                            (operation IN ('login','signup','link') AND octet_length(browser_flow_hash)=32))));"
        )).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(&format!(
            "{DROP_CHECKS}
            ALTER TABLE oauth_transactions
                ADD CONSTRAINT oauth_transactions_operation_check
                    CHECK (operation IN ('login','signup','link','relink')),
                ADD CONSTRAINT oauth_transactions_check
                    CHECK ((operation IN ('login','signup') AND target_user_id IS NULL)
                        OR (operation IN ('link','relink') AND target_user_id IS NOT NULL)),
                ADD CONSTRAINT oauth_transactions_browser_flow_hash_check
                    CHECK (browser_flow_hash IS NULL OR
                        (operation IN ('login','signup','link') AND octet_length(browser_flow_hash)=32));"
        )).await?;
        Ok(())
    }
}
