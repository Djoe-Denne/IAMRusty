//! Sentinel-sync library surface used by the worker binary and tests.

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
