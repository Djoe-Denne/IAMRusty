//! OAuth transaction storage is always on the shared writer (ADR-0412).

use async_trait::async_trait;
use iam_domain::{
    entity::oauth_transaction::{
        ConsumeOAuthTransaction, OAuthOperation, OAuthTransaction, OAuthTransactionError,
    },
    port::repository::{work_connection::WriteError, OAuthTransactionWriteRepository},
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use std::sync::Arc;

use super::{work_connection::bounded_work_transaction, SeaOrmWorkConnectionRepository};

pub(crate) mod provider_signup;

pub struct SeaOrmOAuthTransactionWriteRepository {
    writer: Arc<DatabaseConnection>,
}

impl SeaOrmOAuthTransactionWriteRepository {
    #[must_use]
    pub const fn new(writer: Arc<DatabaseConnection>) -> Self {
        Self { writer }
    }

    async fn reserve_work_test(
        &self,
        test_id: uuid::Uuid,
        statement: Statement,
    ) -> Result<(), OAuthTransactionError> {
        let transaction = bounded_work_transaction(&self.writer)
            .await
            .map_err(storage_error)?;
        SeaOrmWorkConnectionRepository::lock_browser_admin_test(&transaction, test_id)
            .await
            .map_err(|error| match error {
                WriteError::Unavailable => OAuthTransactionError::Storage,
                WriteError::Refused(_) => OAuthTransactionError::InvalidTransaction,
            })?;
        transaction
            .execute_raw(statement)
            .await
            .map_err(storage_error)?;
        transaction.commit().await.map_err(storage_error)
    }
}

fn storage_error(_: sea_orm::DbErr) -> OAuthTransactionError {
    OAuthTransactionError::Storage
}

fn hash_bytes(row: &sea_orm::QueryResult, name: &str) -> Result<[u8; 32], OAuthTransactionError> {
    let bytes: Vec<u8> = row.try_get("", name).map_err(storage_error)?;
    bytes.try_into().map_err(|_| OAuthTransactionError::Storage)
}

/// Bind unix seconds as `timestamptz` so Postgres never sees an `i64 as f64`.
fn unix_seconds_timestamptz(
    unix_seconds: i64,
) -> Result<chrono::DateTime<chrono::FixedOffset>, OAuthTransactionError> {
    chrono::DateTime::from_timestamp(unix_seconds, 0)
        .map(|utc| utc.fixed_offset())
        .ok_or(OAuthTransactionError::InvalidTransaction)
}

#[async_trait]
impl OAuthTransactionWriteRepository for SeaOrmOAuthTransactionWriteRepository {
    async fn purge_expired(&self, batch_size: u32) -> Result<u64, OAuthTransactionError> {
        if !(1..=1000).contains(&batch_size) {
            return Err(OAuthTransactionError::InvalidTransaction);
        }
        // The scheduled OAuth sweep also bounds abandoned work flows when no
        // new browser visits trigger cleanup. Each set has an independent cap.
        // The command count still reports only expired OAuth transactions.
        let result = self.writer.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "WITH browser_gate AS MATERIALIZED (
                 SELECT pg_try_advisory_xact_lock(4151205) AS acquired
             ), abandoned AS (
                 DELETE FROM iam_browser_states WHERE reference_hash IN (
                     SELECT reference_hash FROM iam_browser_states
                     WHERE (SELECT acquired FROM browser_gate) AND kind <> 'session'
                         AND expires_at <= CURRENT_TIMESTAMP
                     ORDER BY expires_at,reference_hash LIMIT $1 FOR UPDATE SKIP LOCKED)
             ), unbound AS (
                 DELETE FROM iam_browser_login_generations WHERE generation_hash IN (
                     SELECT generation_hash FROM iam_browser_login_generations g
                     WHERE (SELECT acquired FROM browser_gate)
                         AND expires_at <= CURRENT_TIMESTAMP AND NOT EXISTS (
                         SELECT 1 FROM iam_browser_states s WHERE s.login_generation=g.generation_hash)
                     ORDER BY expires_at,generation_hash LIMIT $1 FOR UPDATE SKIP LOCKED)
             ), expired AS (
                 SELECT id FROM oauth_transactions WHERE expires_at<=clock_timestamp()
                 ORDER BY expires_at,id LIMIT $1 FOR UPDATE SKIP LOCKED)
             DELETE FROM oauth_transactions WHERE id IN (SELECT id FROM expired)",
            vec![i64::from(batch_size).into()],
        )).await.map_err(storage_error)?;
        Ok(result.rows_affected())
    }

    async fn create(&self, tx: &OAuthTransaction) -> Result<(), OAuthTransactionError> {
        if tx.consumed_at.is_some() || tx.expires_at <= chrono::Utc::now().timestamp() {
            return Err(OAuthTransactionError::InvalidTransaction);
        }
        let statement = Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO oauth_transactions (id,nonce_hash,state_hash,browser_nonce_hash,provider,operation,target_user_id,redirect_uri,pkce_verifier,authentication_nonce,expires_at,browser_flow_hash) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
            vec![tx.id.into(), tx.nonce_hash.to_vec().into(), tx.state_hash.to_vec().into(),
                tx.browser_nonce_hash.to_vec().into(), tx.provider.as_str().into(),
                tx.operation.as_str().into(), tx.operation.target_user_id().into(),
                tx.redirect_uri.clone().into(), tx.pkce_verifier.clone().into(), tx.authentication_nonce.clone().into(), unix_seconds_timestamptz(tx.expires_at)?.into(),
                tx.browser_flow_hash.map(|hash| hash.to_vec()).into()]);
        if let OAuthOperation::Test { test_id } = tx.operation {
            return self.reserve_work_test(test_id, statement).await;
        }
        self.writer
            .execute_raw(statement)
            .await
            .map_err(storage_error)?;
        Ok(())
    }

    async fn consume(
        &self,
        input: &ConsumeOAuthTransaction,
    ) -> Result<Option<OAuthTransaction>, OAuthTransactionError> {
        let tx = self.writer.begin().await.map_err(storage_error)?;
        // Lock the matching row before removing the secrets. All bindings and
        // replay/expiry predicates are on the writer, not a replica snapshot.
        let row = tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT id,nonce_hash,state_hash,browser_nonce_hash,pkce_verifier,authentication_nonce,browser_flow_hash FROM oauth_transactions WHERE nonce_hash=$1 AND state_hash=$2 AND browser_nonce_hash=$3 AND provider=$4 AND operation=$5 AND target_user_id IS NOT DISTINCT FROM $6::uuid AND redirect_uri=$7 AND expires_at=$8 AND consumed_at IS NULL AND expires_at>clock_timestamp() FOR UPDATE",
            vec![input.nonce_hash.to_vec().into(), input.state_hash.to_vec().into(), input.browser_nonce_hash.to_vec().into(),
                input.provider.as_str().into(), input.operation.as_str().into(), input.operation.target_user_id().into(),
                input.redirect_uri.clone().into(), unix_seconds_timestamptz(input.expires_at)?.into()]))
            .await.map_err(storage_error)?;
        let Some(row) = row else {
            tx.commit().await.map_err(storage_error)?;
            return Ok(None);
        };
        let id: uuid::Uuid = row.try_get("", "id").map_err(storage_error)?;
        let verifier: Option<String> = row.try_get("", "pkce_verifier").map_err(storage_error)?;
        let authentication_nonce: Option<String> = row
            .try_get("", "authentication_nonce")
            .map_err(storage_error)?;
        let browser_flow_hash: Option<Vec<u8>> = row
            .try_get("", "browser_flow_hash")
            .map_err(storage_error)?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "UPDATE oauth_transactions SET consumed_at=clock_timestamp(),pkce_verifier=NULL,authentication_nonce=NULL,browser_flow_hash=NULL WHERE id=$1", vec![id.into()]))
            .await.map_err(storage_error)?;
        let transaction = OAuthTransaction {
            id,
            nonce_hash: hash_bytes(&row, "nonce_hash")?,
            state_hash: hash_bytes(&row, "state_hash")?,
            browser_nonce_hash: hash_bytes(&row, "browser_nonce_hash")?,
            browser_flow_hash: browser_flow_hash
                .map(TryInto::try_into)
                .transpose()
                .map_err(|_| OAuthTransactionError::Storage)?,
            provider: input.provider.clone(),
            operation: input.operation.clone(),
            redirect_uri: input.redirect_uri.clone(),
            expires_at: input.expires_at,
            consumed_at: Some(chrono::Utc::now().timestamp()),
            pkce_verifier: verifier,
            authentication_nonce,
        };
        tx.commit().await.map_err(storage_error)?;
        Ok(Some(transaction))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iam_domain::entity::oauth_transaction::OAuthOperation;
    use sea_orm::{MockDatabase, MockExecResult};

    // G-2: canonical base64url encoding of 32 zero octets (test data only).
    const AUTHENTICATION_NONCE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    #[tokio::test]
    async fn purge_rejects_invalid_cap_before_any_sql() {
        let db = Arc::new(MockDatabase::new(DbBackend::Postgres).into_connection());
        let repository = SeaOrmOAuthTransactionWriteRepository::new(db.clone());
        for cap in [0, 1001, u32::MAX] {
            assert!(matches!(
                repository.purge_expired(cap).await,
                Err(OAuthTransactionError::InvalidTransaction)
            ));
        }
        drop(repository);
        let no_transactions = Arc::try_unwrap(db)
            .unwrap()
            .into_transaction_log()
            .is_empty();
        assert!(no_transactions, "invalid purge bounds issue no transaction");
    }

    #[tokio::test]
    async fn purge_is_one_bounded_atomic_primary_clock_statement_without_verifier_payload() {
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_exec_results([MockExecResult {
                    last_insert_id: 0,
                    rows_affected: 3,
                }])
                .into_connection(),
        );
        let repository = SeaOrmOAuthTransactionWriteRepository::new(db.clone());
        assert_eq!(repository.purge_expired(3).await.unwrap(), 3);
        drop(repository);
        let transactions = Arc::try_unwrap(db).unwrap().into_transaction_log();
        assert_eq!(transactions.len(), 1);
        let log = format!("{transactions:?}");
        assert!(log.contains("expires_at<=clock_timestamp()"));
        assert!(log.contains("ORDER BY expires_at,id LIMIT $1 FOR UPDATE SKIP LOCKED"));
        assert!(log.contains("DELETE FROM oauth_transactions WHERE id IN (SELECT id FROM expired)"));
        assert!(!log.contains("consumed_at IS"));
        assert!(!log.contains("pkce_verifier"));
        assert!(!log.contains("RETURNING"));
    }

    #[tokio::test]
    async fn purge_storage_error_is_log_safe_and_next_call_can_recover() {
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_exec_errors([sea_orm::DbErr::Custom("pkce-secret state-secret".into())])
                .append_exec_results([MockExecResult {
                    last_insert_id: 0,
                    rows_affected: 0,
                }])
                .into_connection(),
        );
        let repository = SeaOrmOAuthTransactionWriteRepository::new(db);
        let error = repository.purge_expired(100).await.unwrap_err();
        assert!(matches!(error, OAuthTransactionError::Storage));
        assert!(!format!("{error:?} {error}").contains("secret"));
        assert_eq!(repository.purge_expired(100).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn consume_commits_browser_bindings_and_verifier_erasure_before_return() {
        let now = chrono::Utc::now();
        let expires = now.timestamp() + 300;
        let row = crate::repository::entity::oauth_transactions::Model {
            id: uuid::Uuid::new_v4(),
            nonce_hash: vec![1; 32],
            state_hash: vec![2; 32],
            browser_nonce_hash: vec![3; 32],
            browser_flow_hash: Some(vec![4; 32]),
            provider: "github".into(),
            operation: "login".into(),
            target_user_id: None,
            redirect_uri: "https://iam.example/callback".into(),
            pkce_verifier: Some("unit-pkce-verifier".into()),
            authentication_nonce: Some(AUTHENTICATION_NONCE.into()),
            expires_at: chrono::DateTime::from_timestamp(expires, 0)
                .unwrap()
                .fixed_offset(),
            consumed_at: None,
        };
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([vec![row]])
                .append_exec_results([MockExecResult {
                    last_insert_id: 0,
                    rows_affected: 1,
                }])
                .into_connection(),
        );
        let repository = SeaOrmOAuthTransactionWriteRepository::new(db.clone());
        let result = repository
            .consume(&ConsumeOAuthTransaction {
                nonce_hash: [1; 32],
                state_hash: [2; 32],
                browser_nonce_hash: [3; 32],
                provider: "github".parse().unwrap(),
                operation: OAuthOperation::Login,
                redirect_uri: "https://iam.example/callback".into(),
                expires_at: expires,
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.pkce_verifier.as_deref(), Some("unit-pkce-verifier"));
        assert_eq!(result.browser_flow_hash, Some([4; 32]));
        assert!(
            result.authentication_nonce.as_deref() == Some(AUTHENTICATION_NONCE),
            "G-2: committed consume must return the original durable nonce"
        );
        assert!(result.consumed_at.is_some());
        drop(repository);
        let transactions = Arc::try_unwrap(db).unwrap().into_transaction_log();
        assert_eq!(transactions.len(), 1);
        let log = format!("{transactions:?}");
        assert!(log.contains("FOR UPDATE"));
        assert!(log.contains("browser_nonce_hash"));
        assert!(log.contains("consumed_at IS NULL"));
        assert!(log.contains("clock_timestamp()"));
        let normalized: String = log
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_uppercase)
            .collect();
        let projection = normalized
            .split("SELECT")
            .nth(1)
            .expect("G-2: locked SELECT")
            .split_once("FROMOAUTH_TRANSACTIONS")
            .expect("G-2: locked secret projection")
            .0;
        assert!(projection.contains("AUTHENTICATION_NONCE"));
        assert!(projection.contains("PKCE_VERIFIER"));
        assert!(!normalized.contains("AUTHENTICATION_NONCEISNOTNULL"));
        let update = normalized
            .find("UPDATEOAUTH_TRANSACTIONSSET")
            .expect("G-2: consume updates the locked row");
        let update_sql = normalized[update..]
            .split_once("WHEREID=$1")
            .expect("G-2: purge is scoped to the locked row id")
            .0;
        assert!(update_sql.contains("CONSUMED_AT=CLOCK_TIMESTAMP()"));
        assert!(update_sql.contains("PKCE_VERIFIER=NULL"));
        assert!(update_sql.contains("AUTHENTICATION_NONCE=NULL"));
        assert!(
            update
                < normalized
                    .find("COMMIT")
                    .expect("G-2: commit before return"),
            "G-2: double purge must precede the recorded commit"
        );
        assert!(!log.contains("unit-pkce-verifier"));
        assert!(!log.contains(AUTHENTICATION_NONCE));
    }
}
