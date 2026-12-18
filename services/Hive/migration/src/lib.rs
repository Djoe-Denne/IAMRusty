pub use sea_orm_migration::prelude::*;

mod m20240101_000001_initial_schema;
mod m20261028_000002_owner_issuer;
mod m20261218_000001_directory_authority;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20240101_000001_initial_schema::Migration),
            Box::new(m20261028_000002_owner_issuer::Migration),
            Box::new(m20261218_000001_directory_authority::Migration),
        ]
    }
}
