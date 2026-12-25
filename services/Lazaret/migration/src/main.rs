use sea_orm_migration::prelude::*;

#[tokio::main]
async fn main() {
    cli::run_cli(lazaret_migration::Migrator).await;
}
