use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "ALTER TABLE oauth_transactions DROP CONSTRAINT oauth_transactions_browser_flow_hash_check;
             ALTER TABLE oauth_transactions ADD CONSTRAINT oauth_transactions_browser_flow_hash_check
             CHECK (browser_flow_hash IS NULL OR
                 (operation IN ('login','signup','link') AND octet_length(browser_flow_hash)=32));
             CREATE TABLE iam_browser_link_attempts (
                 id UUID PRIMARY KEY,
                 issuer TEXT NOT NULL,
                 user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                 session_reference_hash TEXT NOT NULL REFERENCES iam_browser_states(reference_hash) ON DELETE CASCADE,
                 auth_epoch TEXT NOT NULL,
                 flow_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(flow_hash)=32),
                 transaction_id UUID UNIQUE REFERENCES oauth_transactions(id) ON DELETE CASCADE,
                 status TEXT NOT NULL CHECK (status IN ('pending','ready','failed','consumed','invalidated')),
                 failure TEXT CHECK (failure IN ('provider_already_linked','provider_email_conflict')),
                 created_at TIMESTAMPTZ NOT NULL,
                 expires_at TIMESTAMPTZ NOT NULL
                     CHECK (expires_at>created_at AND expires_at<=created_at+INTERVAL '10 minutes'),
                 preparation_digest BYTEA CHECK (preparation_digest IS NULL OR octet_length(preparation_digest)=32),
                 preparation_payload BYTEA CHECK (preparation_payload IS NULL OR octet_length(preparation_payload)<=65536),
                 CHECK (status<>'ready' OR (transaction_id IS NOT NULL AND preparation_digest IS NOT NULL
                     AND preparation_payload IS NOT NULL)),
                 CHECK (status='ready' OR (preparation_digest IS NULL AND preparation_payload IS NULL)),
                 CHECK (status<>'failed' OR transaction_id IS NOT NULL),
                 CHECK ((status='failed')=(failure IS NOT NULL))
             );
             CREATE UNIQUE INDEX iam_browser_link_active_session ON iam_browser_link_attempts
                 (session_reference_hash) WHERE status IN ('pending','ready','failed');
             CREATE INDEX iam_browser_link_expiry ON iam_browser_link_attempts(expires_at);"
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "DELETE FROM oauth_transactions WHERE id IN
                 (SELECT transaction_id FROM iam_browser_link_attempts WHERE transaction_id IS NOT NULL)
                 OR (operation='link' AND browser_flow_hash IS NOT NULL);
             DROP TABLE iam_browser_link_attempts;
             ALTER TABLE oauth_transactions DROP CONSTRAINT oauth_transactions_browser_flow_hash_check;
             ALTER TABLE oauth_transactions ADD CONSTRAINT oauth_transactions_browser_flow_hash_check
             CHECK (browser_flow_hash IS NULL OR
                 (operation IN ('login','signup') AND octet_length(browser_flow_hash)=32));"
        ).await?;
        Ok(())
    }
}
