use hive_configuration::load_config;
use hive_setup::{app, config};
use tracing::info;

/// Start the Hive organization-management service.
///
/// # Errors
///
/// Returns an error if configuration cannot be loaded or the application fails to build or run.
#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    security_invariants::require_run_env()?;
    let config = load_config()?;

    // Initialize logging
    config::setup_logging(&config);
    info!(
        "Configuration loaded with log level: {}",
        config.logging.level
    );

    // Create server configuration
    let server_config = config::ServerConfig {
        host: config.server.host.clone(),
        port: config.server.port,
        tls_enabled: config.server.tls_enabled,
        tls_cert_path: if config.server.tls_enabled {
            config.server.tls_cert_path.clone()
        } else {
            String::new()
        },
        tls_key_path: if config.server.tls_enabled {
            config.server.tls_key_path.clone()
        } else {
            String::new()
        },
        tls_client_ca_path: config.server.tls_client_ca_path.clone(),
        tls_require_client_cert: config.server.tls_require_client_cert,
        tls_port: if config.server.tls_enabled {
            config.server.tls_port
        } else {
            0
        },
    };

    // Build and run the application
    app::AppBuilder::new(config)
        .build()
        .await
        .map_err(|e| anyhow::anyhow!("Failed to build application: {e}"))?
        .run(server_config)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to run application: {e}"))
}
