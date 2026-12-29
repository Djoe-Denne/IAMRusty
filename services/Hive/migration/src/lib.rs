pub use sea_orm_migration::prelude::*;

mod m20240101_000001_initial_schema;
mod m20261028_000002_owner_issuer;
mod m20261218_000001_directory_authority;
mod m20261219_000001_directory_enrollments;
mod m20261220_000001_directory_policy;
mod m20261220_000002_custody;
mod m20261221_000001_invitation_delivery;
mod m20261221_000002_authorization_journal;
mod m20261226_000001_tenant_rls_policies;
mod m20261229_000001_account_lifecycle_and_org_archival;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20240101_000001_initial_schema::Migration),
            Box::new(m20261028_000002_owner_issuer::Migration),
            Box::new(m20261218_000001_directory_authority::Migration),
            Box::new(m20261219_000001_directory_enrollments::Migration),
            Box::new(m20261220_000001_directory_policy::Migration),
            Box::new(m20261220_000002_custody::Migration),
            Box::new(m20261221_000001_invitation_delivery::Migration),
            Box::new(m20261221_000002_authorization_journal::Migration),
            Box::new(m20261226_000001_tenant_rls_policies::Migration),
            Box::new(m20261229_000001_account_lifecycle_and_org_archival::Migration),
        ]
    }
}
