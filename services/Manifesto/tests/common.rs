//! Common test utilities for Manifesto
//!
//! Provides test infrastructure following `rustycog::testing` patterns
//! and Manifesto-specific test setup, including the real `OpenFGA`
//! testcontainer every permission-touching test routes through.

// Test utilities from rustycog::testing
pub use rustycog::testing::TestFixture;
pub use rustycog::testing::*;

// Re-export the real OpenFGA testcontainer fixture so tests can arrange
// `Check` decisions by writing real relationship tuples without pulling
// `rustycog::testing::common::openfga_testcontainer` paths into every file.
pub use rustycog::testing::common::openfga_testcontainer::TestOpenFga;

// Re-export the permission domain types tests need to express tuples.

// Re-export the component-catalog fixture so tests that arrange a custom
// catalog (or an error scenario) don't have to reach into
// `tests/fixtures/component_service/`.
#[path = "fixtures/component_service/mod.rs"]
mod component_service_fixture;
pub use component_service_fixture::{
    ComponentInfoBody, ComponentServiceFixtures, ComponentServiceMockService,
};

// Migration crate import
use manifesto_migration::{Migrator, MigratorTrait};

// Manifesto imports
use async_trait::async_trait;
use manifesto_configuration::ManifestoConfig;
use manifesto_http_server::SERVICE_PREFIX;
use manifesto_infra::organization_budget::Client as AdmissionClient;
use reqwest::Client;
use rustycog::config::ServerConfig;
use std::sync::Arc;

#[path = "../../../crates/platform-user-auth/tests/support/browser_gateway.rs"]
pub mod browser_gateway;
pub use browser_gateway::PLATFORM_ISSUER;

/// Explicit identity metadata on the authenticated gateway connection.
/// This deliberately does not mint or accept a platform-user bearer.
pub trait BrowserSessionRequest {
    #[must_use]
    fn browser_session(self, subject: impl AsRef<str>) -> Self;
}

impl BrowserSessionRequest for reqwest::RequestBuilder {
    fn browser_session(self, subject: impl AsRef<str>) -> Self {
        browser_gateway::admitted(
            self,
            uuid::Uuid::parse_str(subject.as_ref()).expect("browser fixture subject UUID"),
        )
    }
}

#[must_use]
pub fn browser_subject(user_id: uuid::Uuid) -> String {
    user_id.to_string()
}

/// Build the platform subject used for matching the gateway's `OpenFGA` grants.
///
/// # Panics
///
/// Panics if the fixture issuer or subject fails principal validation.
#[must_use]
pub fn platform_subject(user_id: uuid::Uuid) -> rustycog::permission::Subject {
    use rustycog::permission::{PrincipalPolicy, PrincipalRef, Subject};
    Subject::from_principal(
        PrincipalRef::new(PLATFORM_ISSUER, user_id).expect("fixture principal"),
        &PrincipalPolicy::new(PLATFORM_ISSUER, false).expect("fixture principal policy"),
    )
    .expect("fixture subject")
}

/// Keep the application and its background tasks alive for the entire test.
pub struct ManifestoServerFixture {
    _server: rustycog::http::OwnedHttpServer,
    app: manifesto_setup::Application,
    tasks: Vec<tokio::task::JoinHandle<anyhow::Result<()>>>,
    fixture: TestFixture,
}

impl std::ops::Deref for ManifestoServerFixture {
    type Target = TestFixture;

    fn deref(&self) -> &Self::Target {
        &self.fixture
    }
}

impl ManifestoServerFixture {
    /// Access the live Manifesto application composition root owned by this fixture.
    #[must_use]
    pub const fn app(&self) -> &manifesto_setup::Application {
        &self.app
    }

    /// A separate direct listener has no TLS peer provenance. Only refusal
    /// controls should use it; business requests use the gateway transport.
    ///
    /// # Errors
    ///
    /// Returns an error if the direct listener fails to bind.
    pub async fn direct_server(&self) -> anyhow::Result<(rustycog::http::OwnedHttpServer, String)> {
        let server = rustycog::http::start_router_owned(
            axum::Router::new().nest(SERVICE_PREFIX, self.app.router()),
            ServerConfig {
                host: "127.0.0.1".into(),
                port: 0,
                tls_enabled: false,
                ..ServerConfig::default()
            },
        )
        .await?;
        let addr = server
            .local_addrs()
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("direct refusal listener did not bind"))?;
        Ok((server, format!("http://{addr}{SERVICE_PREFIX}")))
    }
}

impl Drop for ManifestoServerFixture {
    fn drop(&mut self) {
        self.app.apparatus_runtime.abort();
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Start the Manifesto browser listener with its application and background tasks.
///
/// # Errors
///
/// Returns an error if the auth configuration, application, or listener cannot start.
pub async fn start_browser_server(
    fixture: TestFixture,
    config: ManifestoConfig,
    publisher: Option<
        Arc<dyn rustycog::events::EventPublisher<rustycog::core::error::DomainError>>,
    >,
) -> anyhow::Result<(ManifestoServerFixture, String, Client)> {
    start_with_peers(
        fixture,
        config,
        publisher,
        manifesto_setup::ManifestoOutboundOverrides::default(),
        AdmissionClient::fixture(600, 120),
    )
    .await
}

async fn start_with_peers(
    fixture: TestFixture,
    mut config: ManifestoConfig,
    publisher: Option<
        Arc<dyn rustycog::events::EventPublisher<rustycog::core::error::DomainError>>,
    >,
    peers: manifesto_setup::ManifestoOutboundOverrides,
    admission: AdmissionClient,
) -> anyhow::Result<(ManifestoServerFixture, String, Client)> {
    browser_gateway::configure(&mut config.auth)?;
    let app = Box::pin(manifesto_setup::Application::with_organization_budget(
        config,
        publisher,
        manifesto_setup::runtime_maintenance::RuntimeMaintenanceOverrides::default(),
        peers,
        admission,
    ))
    .await?;
    let router = axum::Router::new().nest(SERVICE_PREFIX, app.router());
    let (server, url, client) = match browser_gateway::start(router, SERVICE_PREFIX).await {
        Ok(started) => started,
        Err(error) => {
            app.apparatus_runtime.abort();
            return Err(error);
        }
    };
    let tasks = app.start_background_tasks();
    Ok((
        ManifestoServerFixture {
            fixture,
            _server: server,
            app,
            tasks,
        },
        url,
        client,
    ))
}
pub struct ManifestoTestDescriptor;

/// Start the normal service with an explicitly isolated request budget.
///
/// # Errors
/// Returns service initialization or listener failures.
pub async fn build_and_run_fixture(
    config: ManifestoConfig,
    server: ServerConfig,
    publisher: Option<
        Arc<dyn rustycog::events::EventPublisher<rustycog::core::error::DomainError>>,
    >,
) -> anyhow::Result<()> {
    let app = Box::pin(manifesto_setup::Application::with_organization_budget(
        config,
        publisher,
        manifesto_setup::runtime_maintenance::RuntimeMaintenanceOverrides::default(),
        manifesto_setup::ManifestoOutboundOverrides::default(),
        AdmissionClient::fixture(600, 120),
    ))
    .await?;
    app.run(server).await
}

#[path = "common/migration_roundtrip.rs"]
pub mod migration_roundtrip;

#[async_trait]
impl ServiceTestDescriptor<TestFixture> for ManifestoTestDescriptor {
    type Config = ManifestoConfig;

    async fn build_app(
        &self,
        _config: ManifestoConfig,
        _server_config: ServerConfig,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn run_app(
        &self,
        config: ManifestoConfig,
        server_config: ServerConfig,
    ) -> anyhow::Result<()> {
        Box::pin(build_and_run_fixture(config, server_config, None)).await
    }

    async fn run_migrations_up(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        // This descriptor only receives the harness-owned disposable PG.
        // Reset here, not in down: the generic harness tolerates down errors,
        // whereas an isolation failure must abort before starting any test app.
        Migrator::fresh(connection).await?;
        Ok(())
    }

    async fn run_migrations_down(
        &self,
        _connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        // Production authority deliberately forbids down. Disposable reset and
        // reseeding are performed by the fallible up step above, not by bypassing
        // a production retention fence or ignoring its error.
        Ok(())
    }

    fn has_db(&self) -> bool {
        true
    }

    fn has_sqs(&self) -> bool {
        false
    }

    fn has_openfga(&self) -> bool {
        true
    }

    fn openfga_authorization_model_json(&self) -> Option<&'static str> {
        Some(include_str!("../../../ops/openfga/model.json"))
    }
}

/// Bootstrap the Manifesto test server plus the real `OpenFGA`
/// testcontainer and the wiremock-backed component-catalog fake every
/// component-gated route depends on.
///
/// Returns a 5-tuple:
/// 1. `ManifestoServerFixture` — owns the test DB, the singleton
///    `openfga/openfga` testcontainer, migration lifecycle, live application,
///    HTTP listener and background tasks.
/// 2. `String` — base URL of the live mTLS HTTP server.
/// 3. `Client` — `reqwest` gateway client; principal metadata must be explicit.
/// 4. `TestOpenFga` (clone) — typed handle exposing `allow` / `deny` /
///    `read_tuples` against the real `OpenFGA` Check pipeline. The harness
///    writes **no** permissive default — each test must explicitly grant
///    every tuple the route guard will check by calling
///    `openfga.allow(subject, action, resource)`. Denial tests simply
///    omit the grant (default = deny).
/// 5. [`ComponentServiceMockService`] — wiremock fake of the upstream
///    component-catalog HTTP service, pre-arranged with the default
///    catalog (`taskboard` + `wiki`).
///
/// The `OpenFGA` fixture is process-global, so tests must remain
/// `#[serial]` to avoid tuple-state collisions. The component-catalog
/// fake shares the singleton wiremock listener on an ephemeral port —
/// `reset()` on it wipes every wiremock stub, including any other
/// fixture mounted on the same singleton.
///
/// Bring-up order: the `OpenFGA` testcontainer publishes
/// `MANIFESTO_OPENFGA__*` env vars during `TestFixture::new`; the app
/// boots **after** that so its `OpenFgaPermissionChecker` resolves the
/// fixture's URL / store id / model id instead of the `test.toml`
/// placeholders.
///
/// # Errors
///
/// Returns an error if the test fixture, component-catalog fake, or HTTP server fails to start.
pub async fn setup_test_server() -> Result<
    (
        ManifestoServerFixture,
        String,
        Client,
        TestOpenFga,
        ComponentServiceMockService,
    ),
    Box<dyn std::error::Error>,
> {
    setup_with_peers(manifesto_setup::ManifestoOutboundOverrides::default()).await
}

/// # Errors
/// Returns an error if the owned database, authorization fixture or HTTP listener fails.
pub async fn setup_with_peers(
    peers: manifesto_setup::ManifestoOutboundOverrides,
) -> Result<
    (
        ManifestoServerFixture,
        String,
        Client,
        TestOpenFga,
        ComponentServiceMockService,
    ),
    Box<dyn std::error::Error>,
> {
    setup_with_organization_budget(peers, AdmissionClient::fixture(600, 120)).await
}

/// # Errors
/// Returns the real database, authorization or listener fixture error.
pub async fn setup_with_organization_budget(
    peers: manifesto_setup::ManifestoOutboundOverrides,
    admission: AdmissionClient,
) -> Result<
    (
        ManifestoServerFixture,
        String,
        Client,
        TestOpenFga,
        ComponentServiceMockService,
    ),
    Box<dyn std::error::Error>,
> {
    // Bring up the OpenFGA testcontainer + database first so the env
    // vars are populated before the app boots.
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor.clone()).await?;
    let openfga = fixture.openfga().clone();

    // Build the wiremock catalog fake **after** OpenFGA so the singleton
    // wiremock reset performed by `MockServerFixture::new()` does not
    // wipe an unrelated fixture.
    let components = ComponentServiceFixtures::service().await;
    components.mock_default_catalog().await;
    std::env::set_var(
        "MANIFESTO_SERVICE__COMPONENT_SERVICE__BASE_URL",
        components.base_url(),
    );

    let config = rustycog::config::load_config_fresh::<ManifestoConfig>()?;
    let (fixture, server_url, client) =
        Box::pin(start_with_peers(fixture, config, None, peers, admission)).await?;
    Ok((fixture, server_url, client, openfga, components))
}
