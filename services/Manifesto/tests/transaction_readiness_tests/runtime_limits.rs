//! Both pools connect to the disposable test database. A distinct application
//! name proves the configured reader was used instead of the writer fallback.
use super::{ManifestoTestDescriptor, TestFixture};
use rustycog::db::DbConnectionPool;
use sea_orm::{sqlx, DatabaseConnection};
use serial_test::serial;
use std::{sync::Arc, time::Duration};

async fn assert_sessions(db: &DatabaseConnection, reader: bool) -> anyhow::Result<()> {
    let pool = db.get_postgres_connection_pool();
    let mut connections = [pool.acquire().await?, pool.acquire().await?];
    let mut pids = Vec::new();
    for session in &mut connections {
        let (pid, application, statement, idle): (i32, String, String, String) = sqlx::query_as(
            "SELECT pg_backend_pid(), current_setting('application_name'), \
             current_setting('statement_timeout'), current_setting('idle_in_transaction_session_timeout')",
        )
        .fetch_one(&mut **session)
        .await?;
        assert_eq!(application == "timeout-reader", reader);
        assert_eq!(statement, "3s");
        assert_eq!(idle, "5s");
        pids.push(pid);
    }
    assert_ne!(pids[0], pids[1]);
    Ok(())
}

#[tokio::test]
#[serial]
async fn runtime_connections_bound_statements_and_idle_transactions() -> anyhow::Result<()> {
    let fixture = TestFixture::new(Arc::new(ManifestoTestDescriptor)).await?;
    let database = fixture
        .database
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing fixture"))?;
    let url = &database.database_url;
    let pool =
        DbConnectionPool::new_from_url(url, vec![format!("{url}?application_name=timeout-reader")])
            .await?;
    let writer = pool.get_write_connection();
    let reader = pool.get_read_connection();
    assert_sessions(&writer, false).await?;
    assert_sessions(&reader, true).await?;

    // The test deadline is longer than the server's deadline. A client-side
    // timeout or an unrelated connection error must not satisfy this check.
    let mut session = writer.get_postgres_connection_pool().acquire().await?;
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        sqlx::query("SELECT pg_sleep(10)").execute(&mut *session),
    )
    .await?;
    let Err(sqlx::Error::Database(error)) = result else {
        anyhow::bail!("expected PostgreSQL statement cancellation");
    };
    assert_eq!(error.code().as_deref(), Some("57014"));
    let recovered: i32 = sqlx::query_scalar("SELECT 1")
        .fetch_one(&mut *session)
        .await?;
    assert_eq!(recovered, 1);
    Ok(())
}
