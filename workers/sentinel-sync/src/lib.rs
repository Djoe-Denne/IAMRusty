//! Sentinel-sync library surface used by the worker binary and tests.

pub mod authorization;
pub mod config;
pub mod fga_client;
pub mod handler;
pub mod idempotency;
pub mod reconcile;
pub mod translator;

fn runtime_database(url: &str) -> sea_orm::ConnectOptions {
    let mut options = sea_orm::ConnectOptions::new(url);
    options.map_sqlx_postgres_opts(rustycog::db::runtime_postgres_options);
    options
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn ledger_and_reconciliation_preserve_tls_and_bound_postgres_work(
    ) -> Result<(), sea_orm::DbErr> {
        let mut options = super::runtime_database(
            "postgres://localhost/fixture?sslmode=verify-full&application_name=sentinel",
        );
        options.min_connections(0).connect_lazy(true);
        let db = sea_orm::Database::connect(options).await?;
        let startup = db.get_postgres_connection_pool().connect_options();
        assert_eq!(startup.get_application_name(), Some("sentinel"));
        assert!(matches!(
            startup.get_ssl_mode(),
            sea_orm::sqlx::postgres::PgSslMode::VerifyFull
        ));
        assert!(startup
            .get_options()
            .unwrap_or_default()
            .ends_with("-c statement_timeout=3s -c idle_in_transaction_session_timeout=5s"));
        Ok(())
    }
}
