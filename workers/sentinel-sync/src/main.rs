//! sentinel-sync worker entry point.
//!
//! Boots a single event consumer that receives domain events from Hive,
//! Manifesto, IAM, and Telegraph, feeds each event through the per-service
//! translator, and writes the resulting tuple deltas into `OpenFGA`.

use std::sync::Arc;

use anyhow::{Context, Result};
use rustycog::events::{create_event_consumer_from_queue_config, EventConsumer};
use tracing::{error, info};

use sentinel_sync::authorization::Recovery;
use sentinel_sync::config::SentinelSyncConfig;
use sentinel_sync::fga_client::OpenFgaWriteClient;
use sentinel_sync::handler::SyncEventHandler;
use sentinel_sync::reconcile;
use sentinel_sync::translator::{
    hive::HiveTranslator, iam::IamTranslator, manifesto::ManifestoTranslator,
    telegraph::TelegraphTranslator,
};

#[tokio::main]
async fn main() -> Result<()> {
    security_invariants::require_run_env()?;
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let config = SentinelSyncConfig::load().context("failed to load sentinel-sync config")?;
    if std::env::args().any(|arg| arg == "--reconcile") {
        let database_url = std::env::var("MANIFESTO_DATABASE_URL")
            .context("MANIFESTO_DATABASE_URL is required for --reconcile")?;
        let fga = OpenFgaWriteClient::new(config.openfga.clone())?;
        let written = reconcile::reconcile_manifesto(&database_url, &fga).await?;
        info!(written, "manifesto OpenFGA reconcile completed");
        return Ok(());
    }
    info!(
        api_url = %config.openfga.api_url(),
        store_id = %config.openfga.store_id,
        "sentinel-sync starting"
    );

    let fga = OpenFgaWriteClient::new(config.openfga.clone())?;
    let recovery = Recovery::open(&config, fga.clone()).await?;

    let translators: Vec<Arc<dyn sentinel_sync::translator::Translator>> = vec![
        Arc::new(HiveTranslator::new(config.principal.clone())),
        Arc::new(ManifestoTranslator::new()),
        Arc::new(IamTranslator::new()),
        Arc::new(TelegraphTranslator::new()),
    ];

    let handler = SyncEventHandler::new(translators, recovery.events.clone(), fga)
        .with_authorization(recovery.projection.clone());

    let consumer = create_event_consumer_from_queue_config(&config.queue)
        .await
        .context("failed to create event consumer")?;

    // Start consuming; on shutdown signal, stop gracefully.
    let consumer_handle = {
        let consumer = consumer.clone();
        tokio::spawn(async move {
            if let Err(e) = consumer.start(handler).await {
                error!("event consumer failed: {e}");
                Err(e)
            } else {
                Ok(())
            }
        })
    };

    tokio::select! {
        () = recovery.run() => {
            anyhow::bail!("authorization recovery stopped unexpectedly");
        }
        _ = tokio::signal::ctrl_c() => {
            info!("shutdown signal received");
        }
        result = consumer_handle => {
            match result {
                Ok(Ok(())) => info!("consumer completed"),
                Ok(Err(e)) => return Err(anyhow::anyhow!("consumer failed: {e}")),
                Err(e) => return Err(anyhow::anyhow!("consumer task panicked: {e}")),
            }
        }
    }

    if let Err(e) = consumer.stop().await {
        error!("failed to stop consumer: {e}");
    }

    info!("sentinel-sync stopped");
    Ok(())
}
