//! Standalone `WorkConnect` service.

use rustycog::core::error::DomainError;
use work_connect_configuration::Config;
use work_connect_setup::AppBuilder;

#[tokio::main]
async fn main() -> Result<(), DomainError> {
    security_invariants::require_run_env().map_err(|_| DomainError::InvalidInput {
        message: "RUN_ENV must be explicitly set".to_owned(),
    })?;
    let config = Config::load()?;
    rustycog::logger::setup_logging(&config);
    AppBuilder::new(config).build().await?.run().await
}
