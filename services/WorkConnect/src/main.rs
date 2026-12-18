//! Standalone `WorkConnect` service.

use rustycog::core::error::DomainError;
use work_connect_configuration::Config;
use work_connect_setup::AppBuilder;

#[tokio::main]
async fn main() -> Result<(), DomainError> {
    let config = Config::load()?;
    rustycog::logger::setup_logging(&config);
    AppBuilder::new(config).build().await?.run().await
}
