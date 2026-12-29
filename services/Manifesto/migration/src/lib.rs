pub use sea_orm_migration::prelude::*;

mod m20241015_000001_initial_schema;
mod m20261020_000001_apparatus_runtime_control;
mod m20261020_000002_apparatus_runtime_admission;
mod m20261221_000002_authorization_journal;
mod m20261226_000001_tenant_rls_policies;
mod m20261228_000001_harden_project_owner_scope;
mod m20261228_000002_projects_name_trgm_index;
mod m20261229_000001_lifecycle_archival_transfers_and_contributions;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20241015_000001_initial_schema::Migration),
            Box::new(m20261020_000001_apparatus_runtime_control::Migration),
            Box::new(m20261020_000002_apparatus_runtime_admission::Migration),
            Box::new(m20261221_000002_authorization_journal::Migration),
            Box::new(m20261226_000001_tenant_rls_policies::Migration),
            Box::new(m20261228_000001_harden_project_owner_scope::Migration),
            Box::new(m20261228_000002_projects_name_trgm_index::Migration),
            Box::new(m20261229_000001_lifecycle_archival_transfers_and_contributions::Migration),
        ]
    }
}
