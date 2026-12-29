pub use sea_orm_migration::prelude::*;

mod m20220101_000001_initial_schema;
mod m20261108_000001_oauth_authentication_nonce;
mod m20261123_000001_unique_username;
mod m20261123_000002_totp_credentials;
mod m20261123_000008_profile_email_verifications;
mod m20261124_000001_auth_epoch;
mod m20261127_000001_session_liveness_projection;
mod m20261127_000002_session_checkpoint_retention;
mod m20261128_000001_password_reset_email_cooldowns;
mod m20261128_000002_password_reset_delivery;
mod m20261129_000001_password_sign_in_state;
mod m20261205_000001_browser_sessions;
mod m20261205_000010_oauth_browser_flow;
mod m20261206_000001_browser_email_registration;
mod m20261206_000002_browser_github_signup;
mod m20261206_000003_browser_authentication_evidence;
mod m20261206_000004_browser_link_attempts;
mod m20261210_000001_browser_project_return;
mod m20261212_000001_account_protection;
mod m20261212_000002_work_connections;
mod m20261213_000001_work_signin_references;
mod m20261213_000002_browser_work_admission;
mod m20261218_000001_work_provider_links;
mod m20261218_000002_work_link_attempts;
mod m20261218_000003_work_test_intent;
mod m20261218_000004_browser_login_generations;
mod m20261218_000005_enterprise_signup;
mod m20261219_000001_work_administration_closures;
mod m20261221_000001_email_delivery;
mod m20261224_000001_browser_step_up;
mod m20261229_000001_account_lifecycle;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20220101_000001_initial_schema::Migration),
            Box::new(m20261108_000001_oauth_authentication_nonce::Migration),
            Box::new(m20261123_000001_unique_username::Migration),
            Box::new(m20261123_000002_totp_credentials::Migration),
            Box::new(m20261123_000008_profile_email_verifications::Migration),
            Box::new(m20261124_000001_auth_epoch::Migration),
            Box::new(m20261127_000001_session_liveness_projection::Migration),
            Box::new(m20261127_000002_session_checkpoint_retention::Migration),
            Box::new(m20261128_000001_password_reset_email_cooldowns::Migration),
            Box::new(m20261128_000002_password_reset_delivery::Migration),
            Box::new(m20261129_000001_password_sign_in_state::Migration),
            Box::new(m20261205_000001_browser_sessions::Migration),
            Box::new(m20261205_000010_oauth_browser_flow::Migration),
            Box::new(m20261206_000001_browser_email_registration::Migration),
            Box::new(m20261206_000002_browser_github_signup::Migration),
            Box::new(m20261206_000003_browser_authentication_evidence::Migration),
            Box::new(m20261206_000004_browser_link_attempts::Migration),
            Box::new(m20261210_000001_browser_project_return::Migration),
            Box::new(m20261212_000001_account_protection::Migration),
            Box::new(m20261212_000002_work_connections::Migration),
            Box::new(m20261213_000001_work_signin_references::Migration),
            Box::new(m20261213_000002_browser_work_admission::Migration),
            Box::new(m20261218_000001_work_provider_links::Migration),
            Box::new(m20261218_000002_work_link_attempts::Migration),
            Box::new(m20261218_000003_work_test_intent::Migration),
            Box::new(m20261218_000004_browser_login_generations::Migration),
            Box::new(m20261218_000005_enterprise_signup::Migration),
            Box::new(m20261219_000001_work_administration_closures::Migration),
            Box::new(m20261221_000001_email_delivery::Migration),
            Box::new(m20261224_000001_browser_step_up::Migration),
            Box::new(m20261229_000001_account_lifecycle::Migration),
        ]
    }
}
