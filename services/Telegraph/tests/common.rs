//! Common test utilities for Telegraph
//!
//! Provides test infrastructure following `rustycog::testing` patterns
//! and Telegraph-specific test setup, including the real `OpenFGA`
//! testcontainer every permission-gated route is routed through
//! (mirrors `services/Manifesto/tests/common.rs`).

use async_trait::async_trait;
use reqwest::Client;
use rustycog::config::{load_config_fresh, ServerConfig};
use rustycog::testing::sqs_testcontainer::TestSqs;
use rustycog::testing::*;
use std::sync::{Arc, Mutex};
use telegraph_configuration::TelegraphConfig;
use telegraph_http_server::SERVICE_PREFIX;
use telegraph_setup::app::{AppBuilder, TelegraphApp};
use telegraph_setup::runtime::OwnedTaskAbortGuard;
use telegraphmigration::{Migrator, MigratorTrait};

// Re-export the real OpenFGA testcontainer fixture so tests can arrange
// `Check` decisions by writing real relationship tuples without pulling
// `rustycog::testing::common::openfga_testcontainer` paths into every file.
// The harness writes **no** permissive default; each test must
// explicitly call `openfga.allow(subject, action, resource)` for every
// tuple the route guard will check (default = deny).
pub use rustycog::testing::common::openfga_testcontainer::TestOpenFga;

// Re-export the permission domain types tests need to express tuples.
#[allow(unused_imports)]
pub use rustycog::permission::{Permission, ResourceRef, Subject};

#[path = "fixtures/mod.rs"]
pub mod fixtures;

#[path = "../../../crates/platform-user-auth/tests/support/browser_gateway.rs"]
pub mod browser_gateway;

pub trait BrowserRequest {
    #[must_use]
    fn admitted_as(self, subject: uuid::Uuid) -> Self;
}

impl BrowserRequest for reqwest::RequestBuilder {
    fn admitted_as(self, subject: uuid::Uuid) -> Self {
        browser_gateway::admitted(self, subject)
    }
}

use fixtures::smtp::testcontainer::TestSmtp;

static APP: Mutex<Option<Arc<TelegraphApp>>> = Mutex::new(None);
/// Telegraph test descriptor following `rustycog::testing` patterns
pub struct TelegraphTestDescriptor;

#[async_trait]
impl ServiceTestDescriptor<TelegraphTestFixture> for TelegraphTestDescriptor {
    type Config = TelegraphConfig;

    async fn build_app(
        &self,
        config: TelegraphConfig,
        _server_config: ServerConfig,
    ) -> anyhow::Result<()> {
        let app = Box::pin(AppBuilder::new(config).build()).await?;
        APP.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(Arc::new(app));
        Ok(())
    }

    async fn run_app(
        &self,
        _config: TelegraphConfig,
        server_config: ServerConfig,
    ) -> anyhow::Result<()> {
        // Retain this app while it runs, without holding the slot lock across await.
        // A subsequent build may replace the slot without invalidating this lease.
        let app = APP
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Telegraph test app has not been built"))?;
        app.run(server_config).await?;
        Ok(())
    }

    async fn run_migrations_up(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        Migrator::up(connection, None).await?;
        Ok(())
    }

    async fn run_migrations_down(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        // Disposable Telegraph test DB only: reset schema without invoking
        // forbidden production RLS downgrade.
        Migrator::fresh(connection).await?;
        Ok(())
    }

    fn has_db(&self) -> bool {
        true
    }

    fn has_sqs(&self) -> bool {
        true
    }

    fn has_openfga(&self) -> bool {
        true
    }

    fn openfga_authorization_model_json(&self) -> Option<&'static str> {
        Some(include_str!("../../../ops/openfga/model.json"))
    }
}

impl TelegraphTestDescriptor {
    const fn has_smtp() -> bool {
        true
    }
}

/// Telegraph-specific test fixture with SMTP capabilities
pub struct TelegraphTestFixture {
    gateway: Option<BrowserTestRuntime>,
    pub fixture: TestFixture,
    pub smtp: Option<std::sync::Arc<TestSmtp>>,
}

struct BrowserTestRuntime {
    _http: rustycog::http::OwnedHttpServer,
    _background: OwnedTaskAbortGuard,
}

impl TelegraphTestFixture {
    /// Create a new Telegraph test fixture with optional SMTP
    ///
    /// # Errors
    ///
    /// Returns an error if the shared test fixture or SMTP container fails to start.
    pub async fn new(
        descriptor: Arc<TelegraphTestDescriptor>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let fixture = TestFixture::new(descriptor).await?;

        // Initialize SMTP container if needed
        let smtp = if TelegraphTestDescriptor::has_smtp() {
            Some(TestSmtp::new().await?)
        } else {
            None
        };

        Ok(Self {
            gateway: None,
            fixture,
            smtp,
        })
    }

    /// Get the database connection
    pub fn db(&self) -> Arc<sea_orm::DatabaseConnection> {
        self.fixture.db()
    }

    /// Get the SQS client
    pub const fn sqs(&self) -> &TestSqs {
        self.fixture.sqs()
    }

    /// Get the SMTP container
    ///
    /// # Panics
    ///
    /// Panics if the SMTP container was not initialized.
    pub const fn smtp(&self) -> &std::sync::Arc<TestSmtp> {
        self.smtp.as_ref().expect("SMTP container not initialized")
    }

    /// Get the `OpenFGA` fixture
    pub const fn openfga(&self) -> &TestOpenFga {
        self.fixture.openfga()
    }
}

/// Setup Telegraph test server with database, SMTP, and the real
/// `OpenFGA` testcontainer.
///
/// Returns a 4-tuple:
/// 1. [`TelegraphTestFixture`] — owns the test DB, SQS testcontainer,
///    SMTP container, and the singleton `OpenFGA` testcontainer.
/// 2. `String` — base URL of the live HTTP server.
/// 3. `Client` — `reqwest` client preconfigured for the test server.
/// 4. `TestOpenFga` (clone) — typed handle exposing `allow` / `deny`
///    against the real `OpenFGA` Check pipeline. The harness writes
///    **no** permissive default; each test must explicitly call
///    `openfga.allow(...)` for every tuple the route guard will check
///    (default = deny).
///
/// The `OpenFGA` fixture is process-global, so tests must remain
/// `#[serial]` to avoid tuple-state collisions.
///
/// # Errors
///
/// Returns an error if the test fixture, SMTP container, or HTTP server fails to start.
pub async fn setup_test_server(
) -> Result<(TelegraphTestFixture, String, Client, TestOpenFga), Box<dyn std::error::Error>> {
    // Bring up the OpenFGA testcontainer + database first so the env
    // vars are populated before the app boots.
    let descriptor = Arc::new(TelegraphTestDescriptor);
    let fixture = TelegraphTestFixture::new(descriptor.clone()).await?;
    let openfga = fixture.openfga().clone();
    // Start the Telegraph server
    let (server_url, client) = rustycog::testing::setup_test_server::<
        TelegraphTestDescriptor,
        TelegraphTestFixture,
    >(descriptor)
    .await?;

    Ok((fixture, prefixed_url(&server_url), client, openfga))
}

/// Start the Telegraph browser fixture, including its background tasks.
///
/// # Errors
///
/// Returns an error if the fixture, application, or gateway listener cannot start.
pub async fn setup_browser_test_server(
) -> Result<(TelegraphTestFixture, String, Client, TestOpenFga), Box<dyn std::error::Error>> {
    let mut fixture = TelegraphTestFixture::new(Arc::new(TelegraphTestDescriptor)).await?;
    let openfga = fixture.openfga().clone();
    let mut config = load_config_fresh::<TelegraphConfig>()?;
    browser_gateway::configure(&mut config.auth)?;
    let app = Box::pin(AppBuilder::new(config).build()).await?;
    let (http, url, client) = browser_gateway::start(
        axum::Router::new().nest(SERVICE_PREFIX, app.router()),
        SERVICE_PREFIX,
    )
    .await?;
    let tasks = app.start_background_tasks();
    let background = OwnedTaskAbortGuard::new(&tasks);
    fixture.gateway = Some(BrowserTestRuntime {
        _http: http,
        _background: background,
    });
    Ok((fixture, url, client, openfga))
}

fn prefixed_url(server_url: &str) -> String {
    format!("{server_url}{SERVICE_PREFIX}")
}
