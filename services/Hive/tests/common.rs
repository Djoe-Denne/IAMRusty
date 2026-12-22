//! Common test utilities for Hive
//!
//! Mirrors [`rustycog::testing`] patterns and `Telegraph` tests structure, plus
//! the real `OpenFGA` testcontainer every permission-touching Hive test
//! routes through (mirrors `services/Manifesto/tests/common.rs`).

use async_trait::async_trait;
use reqwest::Client;
use rustycog::config::ServerConfig;
use rustycog::testing::*;
use std::sync::Arc;

use anyhow::anyhow;
use hive_configuration::AppConfig;
use hive_http::SERVICE_PREFIX;
use hive_infra::organization_admission::Client as AdmissionClient;
use hive_migration::{Migrator, MigratorTrait};
use hive_setup::app::AppBuilder;

#[path = "../../../crates/platform-user-auth/tests/support/browser_gateway.rs"]
pub mod browser_gateway;
pub use browser_gateway::PLATFORM_ISSUER;

/// Keep reqwest's request/response semantics while selecting an admitted browser user.
pub trait BrowserRequest {
    #[must_use]
    fn browser_as(self, subject: impl std::borrow::Borrow<uuid::Uuid>) -> Self;
}

impl BrowserRequest for reqwest::RequestBuilder {
    fn browser_as(self, subject: impl std::borrow::Borrow<uuid::Uuid>) -> Self {
        browser_gateway::admitted(self, *subject.borrow())
    }
}

/// Build the same platform subject that the gateway presents to `OpenFGA`.
///
/// # Panics
///
/// Panics if the fixture issuer or subject fails principal validation.
#[must_use]
pub fn browser_subject(subject: uuid::Uuid) -> Subject {
    use rustycog::permission::{PrincipalPolicy, PrincipalRef};
    Subject::from_principal(
        PrincipalRef::new(PLATFORM_ISSUER, subject).unwrap(),
        &PrincipalPolicy::new(PLATFORM_ISSUER, false).unwrap(),
    )
    .unwrap()
}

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

// Re-export fixtures
#[path = "fixtures/mod.rs"]
pub mod fixtures;

#[path = "fixtures/invitation.rs"]
pub mod invitation;

static APP: std::sync::Mutex<Option<hive_setup::app::Application>> = std::sync::Mutex::new(None);
static BROWSER_SERVER: std::sync::Mutex<Option<(rustycog::http::OwnedHttpServer, String, Client)>> =
    std::sync::Mutex::new(None);

/// `Hive` test descriptor following [`rustycog::testing`] patterns
pub struct HiveTestDescriptor;

/// Construct an isolated admission authority with the normal operation limits.
#[must_use]
pub fn fixture_builder(config: AppConfig) -> AppBuilder {
    AppBuilder::new(config).with_organization_admission(AdmissionClient::fixture(600, 120))
}

#[async_trait]
impl ServiceTestDescriptor<HiveTestFixture> for HiveTestDescriptor {
    type Config = AppConfig;

    async fn build_app(
        &self,
        mut config: AppConfig,
        _server_config: ServerConfig,
    ) -> anyhow::Result<()> {
        browser_gateway::configure(&mut config.auth)?;
        config.delivery_public_key =
            Some(delivery_envelope::fixture_key().public_key().to_base64());
        let app = fixture_builder(config)
            .with_outbound(hive_setup::HiveOutboundOverrides {
                verified_address: Some(Arc::new(invitation::Addresses)),
                ..Default::default()
            })
            .build_recording_only()
            .await?;
        let browser = browser_gateway::start(
            axum::Router::new().nest(SERVICE_PREFIX, app.router()),
            SERVICE_PREFIX,
        )
        .await?;
        *BROWSER_SERVER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(browser);
        APP.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(app);
        Ok(())
    }

    async fn run_app(&self, _config: AppConfig, server_config: ServerConfig) -> anyhow::Result<()> {
        // Move application out of the static store to run it (run consumes self)
        let app = APP
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .ok_or_else(|| anyhow!("App not built"))?;
        app.run(server_config).await?;
        Ok(())
    }

    async fn run_migrations_up(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        println!("Running migrations up");
        Migrator::up(connection, None).await?;
        Ok(())
    }

    async fn run_migrations_down(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        // This descriptor receives only the fixtures' owned disposable PG.
        // Reset isolation without invoking the forbidden production authority
        // downgrade; fresh reapplies all migrations before the generic up step.
        println!("Resetting disposable Hive fixture schema");
        Migrator::fresh(connection).await?;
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

/// Hive-specific test fixture
pub struct HiveTestFixture {
    browser_server: Option<rustycog::http::OwnedHttpServer>,
    pub fixture: rustycog::testing::common::TestFixture,
}

impl HiveTestFixture {
    /// Build the fixture (DB + `OpenFGA` testcontainer + migrations).
    ///
    /// # Errors
    ///
    /// Returns an error if the shared test fixture cannot start.
    pub async fn new(
        descriptor: Arc<HiveTestDescriptor>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let fixture = rustycog::testing::common::TestFixture::new(descriptor).await?;
        Ok(Self {
            fixture,
            browser_server: None,
        })
    }

    /// Get the database connection
    pub fn db(&self) -> Arc<sea_orm::DatabaseConnection> {
        self.fixture.db()
    }

    /// Get the `OpenFGA` fixture
    pub const fn openfga(&self) -> &TestOpenFga {
        self.fixture.openfga()
    }
}

/// Bootstrap the Hive test server **and** the real `OpenFGA` testcontainer.
///
/// Returns a 4-tuple:
/// 1. [`HiveTestFixture`] — owns the test DB, the singleton `OpenFGA`
///    testcontainer, and the migration lifecycle.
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
/// Returns an error if the fixture, `OpenFGA` container, or HTTP server cannot start.
pub async fn setup_test_server(
) -> Result<(HiveTestFixture, String, Client, TestOpenFga), Box<dyn std::error::Error>> {
    // Bring up the OpenFGA testcontainer + database first so the env
    // vars are populated before the app boots.
    let descriptor = Arc::new(HiveTestDescriptor);
    let mut fixture = HiveTestFixture::new(descriptor.clone()).await?;
    let openfga = fixture.openfga().clone();

    let _direct =
        rustycog::testing::setup_test_server::<HiveTestDescriptor, HiveTestFixture>(descriptor)
            .await?;
    let (server, base, client) = BROWSER_SERVER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .ok_or_else(|| anyhow!("browser listener was not built"))?;
    fixture.browser_server = Some(server);
    Ok((fixture, base, client, openfga))
}

/// Keep public readiness checks off the browser-only transport.
///
/// # Errors
///
/// Returns an error if the fixture or its direct listener cannot start.
pub async fn setup_direct_test_server(
) -> Result<(HiveTestFixture, String, Client, TestOpenFga), Box<dyn std::error::Error>> {
    let (fixture, base, client, openfga, _) = Box::pin(setup_owned_test_server(None, None)).await?;
    Ok((fixture, base, client, openfga))
}

struct HiveListenerLease {
    db: Arc<sea_orm::DatabaseConnection>,
    app: Arc<hive_setup::app::Application>,
    shutdown: tokio::sync::watch::Sender<bool>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
}

static OWNED_LISTENERS: std::sync::OnceLock<std::sync::Mutex<Vec<HiveListenerLease>>> =
    std::sync::OnceLock::new();

fn owned_listeners() -> &'static std::sync::Mutex<Vec<HiveListenerLease>> {
    OWNED_LISTENERS.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

struct AbortHiveWorkers(Vec<tokio::task::AbortHandle>);

impl Drop for AbortHiveWorkers {
    fn drop(&mut self) {
        for worker in &self.0 {
            worker.abort();
        }
    }
}

async fn reclaim_finished_owned_listeners() {
    let finished = {
        let mut leases = owned_listeners()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (finished, live): (Vec<_>, Vec<_>) =
            leases.drain(..).partition(|lease| lease.task.is_finished());
        *leases = live;
        finished
    };
    for lease in finished {
        let _ = lease.task.await;
    }
}

fn apply_fixture_database_url(
    config: &mut AppConfig,
    database_url: &str,
) -> Result<(), anyhow::Error> {
    let db_url = reqwest::Url::parse(database_url)?;
    let host = db_url
        .host_str()
        .ok_or_else(|| anyhow!("missing fixture DB host"))?;
    config.database.host.clear();
    config.database.host.push_str(host);
    config.database.port = db_url
        .port()
        .ok_or_else(|| anyhow!("missing fixture DB port"))?;
    let db = db_url.path().trim_start_matches('/');
    config.database.db.clear();
    config.database.db.push_str(db);
    config.database.creds.username.clear();
    config.database.creds.username.push_str(db_url.username());
    let password = db_url
        .password()
        .ok_or_else(|| anyhow!("missing fixture DB credential"))?;
    config.database.creds.password.clear();
    config.database.creds.password.push_str(password);
    config.database.read_replicas.clear();
    Ok(())
}

async fn run_owned_hive_server(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    server_app: Arc<hive_setup::app::Application>,
    mut stop: tokio::sync::watch::Receiver<bool>,
    signal: tokio::sync::watch::Sender<bool>,
) -> anyhow::Result<()> {
    let mut workers = server_app.start_background_tasks();
    let _abort = AbortHiveWorkers(
        workers
            .iter()
            .map(tokio::task::JoinHandle::abort_handle)
            .collect(),
    );
    let server = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let stopped = *stop.borrow();
        if !stopped {
            let _ = stop.changed().await;
        }
    });
    let server = std::future::IntoFuture::into_future(server);
    tokio::pin!(server);
    let (mut result, server_finished) = tokio::select! {
        result = &mut server => (result.map_err(anyhow::Error::from), true),
        result = observe_hive_workers(&mut workers) => (result, false),
    };
    signal.send_replace(true);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let stopped = tokio::time::timeout_at(deadline, server_app.outbox_dispatcher.stop()).await;
    let stop_result = match stopped {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(anyhow!("Hive owned dispatcher stop failed")),
        Err(_) => Err(anyhow!("Hive owned dispatcher stop timed out")),
    };
    if result.is_ok() {
        result = stop_result;
    }
    while !workers.is_empty() {
        if let Ok((joined, index, rest)) =
            tokio::time::timeout_at(deadline, futures::future::select_all(workers.iter_mut())).await
        {
            drop(rest);
            drop(workers.swap_remove(index));
            let joined = joined
                .map_err(|_| anyhow!("Hive owned worker join failed"))
                .and_then(|worker_result| worker_result);
            if result.is_ok() {
                result = joined;
            }
        } else {
            for worker in &workers {
                worker.abort();
            }
            let remaining = std::mem::take(&mut workers);
            for worker in remaining {
                let _ = worker.await;
            }
            if result.is_ok() {
                result = Err(anyhow!("Hive owned worker drain timed out"));
            }
        }
    }
    if !server_finished {
        let drained = tokio::time::timeout(std::time::Duration::from_secs(5), &mut server).await;
        let drained = drained.map_or_else(
            |_| Err(anyhow!("Hive owned HTTP drain timed out")),
            |serve_result| serve_result.map_err(anyhow::Error::from),
        );
        if result.is_ok() {
            result = drained;
        }
    }
    result
}

/// Real fixture storage/`OpenFGA` and root; only the supplied IAM outbound config is overridden.
///
/// # Errors
///
/// Returns an error if another owned listener is still live, or if the fixture, IAM-backed app, or HTTP server cannot start.
pub async fn setup_test_server_with_iam_service(
    iam: hive_configuration::IamServiceConfig,
) -> Result<
    (
        HiveTestFixture,
        String,
        Client,
        TestOpenFga,
        rustycog::config::AuthConfig,
    ),
    Box<dyn std::error::Error>,
> {
    let (mut fixture, _direct_base, _direct_client, openfga, mut auth) =
        Box::pin(setup_test_server_with_auth_and_iam(iam, None)).await?;
    let (server, base, client) = Box::pin(browser_listener_for(&fixture)).await?;
    browser_gateway::configure(&mut auth)?;
    fixture.browser_server = Some(server);
    Ok((fixture, base, client, openfga, auth))
}

/// Add a browser listener without changing the direct workload verifier.
/// Both application instances use the fixture's real writer and `OpenFGA`.
///
/// # Errors
///
/// Returns an error if the fixture lacks an owned app or the browser listener cannot start.
pub async fn browser_listener_for(
    fixture: &HiveTestFixture,
) -> anyhow::Result<(rustycog::http::OwnedHttpServer, String, Client)> {
    browser_listener_with_peers(fixture, None, Vec::new()).await
}

/// # Errors
/// Returns an error if the owned writer or the selected private peer configuration is unavailable.
pub async fn browser_listener_with_peers(
    fixture: &HiveTestFixture,
    peers: Option<hive_setup::HiveOutboundOverrides>,
    custody: Vec<hive_configuration::custody::TransitProfile>,
) -> anyhow::Result<(rustycog::http::OwnedHttpServer, String, Client)> {
    browser_listener(fixture, peers, custody, AdmissionClient::fixture(600, 120)).await
}

async fn browser_listener(
    fixture: &HiveTestFixture,
    peers: Option<hive_setup::HiveOutboundOverrides>,
    custody: Vec<hive_configuration::custody::TransitProfile>,
    budget: AdmissionClient,
) -> anyhow::Result<(rustycog::http::OwnedHttpServer, String, Client)> {
    let db = fixture.db();
    let mut config = owned_listeners()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|lease| Arc::ptr_eq(&db, &lease.db))
        .ok_or_else(|| anyhow!("owned Hive app not found"))?
        .app
        .config
        .clone();
    config.custody = custody;
    browser_gateway::configure(&mut config.auth)?;
    let app = if let Some(peers) = peers {
        config.directory_enrollment.enabled = true;
        config.directory_enrollment.provisioning = true;
        config.openfga.cache_ttl_seconds = Some(120);
        AppBuilder::new(config)
            .with_organization_admission(budget)
            .with_outbound(peers)
            .build()
            .await?
    } else {
        AppBuilder::new(config)
            .with_organization_admission(budget)
            .build()
            .await?
    };
    browser_gateway::start(
        axum::Router::new().nest(SERVICE_PREFIX, app.router()),
        SERVICE_PREFIX,
    )
    .await
}

/// Inject only external directory capabilities. Keep the listener, authorization
/// service and transactional writer in their real test configurations.
///
/// # Errors
/// Returns an error if the owned application or its browser listener cannot start.
pub async fn with_directory_peers(
    fixture: &mut HiveTestFixture,
    peers: hive_setup::HiveOutboundOverrides,
) -> anyhow::Result<(String, Client)> {
    with_directory_budget(fixture, peers, AdmissionClient::fixture(600, 120)).await
}

/// # Errors
/// Returns the real listener's startup error for the injected fixture policy.
pub async fn with_directory_budget(
    fixture: &mut HiveTestFixture,
    peers: hive_setup::HiveOutboundOverrides,
    budget: AdmissionClient,
) -> anyhow::Result<(String, Client)> {
    let (listener, base, client) =
        browser_listener(fixture, Some(peers), Vec::new(), budget).await?;
    fixture.browser_server = Some(listener);
    Ok((base, client))
}

/// Same real harness and lifecycle, with an explicit verifier configuration for
/// recognized-authority regressions. Does not replace the permission checker.
///
/// # Errors
///
/// Returns an error if another owned listener is live or fixture, configuration,
/// application, or HTTP server initialization fails.
pub async fn setup_test_server_with_auth_and_iam(
    iam: hive_configuration::IamServiceConfig,
    auth: Option<rustycog::config::AuthConfig>,
) -> Result<
    (
        HiveTestFixture,
        String,
        Client,
        TestOpenFga,
        rustycog::config::AuthConfig,
    ),
    Box<dyn std::error::Error>,
> {
    Box::pin(setup_owned_test_server(Some(iam), auth)).await
}

async fn setup_owned_test_server(
    iam: Option<hive_configuration::IamServiceConfig>,
    auth: Option<rustycog::config::AuthConfig>,
) -> Result<
    (
        HiveTestFixture,
        String,
        Client,
        TestOpenFga,
        rustycog::config::AuthConfig,
    ),
    Box<dyn std::error::Error>,
> {
    // Never reset migrations underneath another live owned listener.
    reclaim_finished_owned_listeners().await;
    if !owned_listeners()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_empty()
    {
        return Err(anyhow!(
            "join Hive cleanup_test_servers before creating another owned primary fixture"
        )
        .into());
    }
    let fixture = HiveTestFixture::new(Arc::new(HiveTestDescriptor)).await?;
    let openfga = fixture.openfga().clone();
    let database = fixture
        .fixture
        .database
        .as_ref()
        .ok_or_else(|| anyhow!("Hive fixture requires writer DB"))?;
    let db = database.get_connection();
    let mut config = rustycog::config::load_config_fresh::<AppConfig>()?;
    apply_fixture_database_url(&mut config, &database.database_url)?;
    if let Some(iam) = iam {
        config.iam_service = iam;
    }
    if let Some(auth) = auth {
        config.auth = auth;
    }
    config.openfga.cache_ttl_seconds = Some(0);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    config.server.host = "127.0.0.1".into();
    config.server.port = address.port();
    config.server.tls_enabled = false;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let app = Arc::new(fixture_builder(config).build().await?);
    let effective_auth = app.config.auth.clone();
    let router = axum::Router::new().nest(SERVICE_PREFIX, app.router());
    let (shutdown, stop) = tokio::sync::watch::channel(false);
    let server_app = app.clone();
    let signal = shutdown.clone();
    let task = tokio::spawn(async move {
        run_owned_hive_server(listener, router, server_app, stop, signal).await
    });
    owned_listeners()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(HiveListenerLease {
            db,
            app,
            shutdown,
            task,
        });
    let base = format!("http://{address}{SERVICE_PREFIX}");
    for _ in 0..100 {
        if client
            .get(format!("{base}/ready"))
            .timeout(std::time::Duration::from_millis(200))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
        {
            return Ok((fixture, base, client, openfga, effective_auth));
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    cleanup_test_servers(&fixture).await?;
    Err(anyhow!("Hive owned listener failed readiness").into())
}

async fn observe_hive_workers(
    workers: &mut Vec<tokio::task::JoinHandle<anyhow::Result<()>>>,
) -> anyhow::Result<()> {
    if workers.is_empty() {
        return Err(anyhow!("Hive owned worker set is empty"));
    }
    let (result, index, rest) = futures::future::select_all(workers.iter_mut()).await;
    drop(rest);
    drop(workers.swap_remove(index));
    match result {
        Ok(Ok(())) => Err(anyhow!("Hive owned worker exited unexpectedly")),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(anyhow!("Hive owned worker join failed")),
    }
}

/// Stop/join this fixture's exact app/listener handles only; never shared containers.
///
/// # Errors
///
/// Returns an error if the fixture has no writer DB, or if an owned listener fails to stop.
pub async fn cleanup_test_servers(fixture: &HiveTestFixture) -> anyhow::Result<()> {
    let db = fixture
        .fixture
        .database
        .as_ref()
        .ok_or_else(|| anyhow!("Hive fixture requires writer DB"))?
        .get_connection();
    let leases = {
        let mut all = owned_listeners()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (owned, other): (Vec<_>, Vec<_>) =
            all.drain(..).partition(|lease| Arc::ptr_eq(&db, &lease.db));
        *all = other;
        owned
    };
    for lease in &leases {
        lease.shutdown.send_replace(true);
    }
    let mut first_error = None;
    for mut lease in leases {
        let error =
            match tokio::time::timeout(std::time::Duration::from_secs(15), &mut lease.task).await {
                Ok(Ok(result)) => result.err(),
                Ok(Err(_)) => Some(anyhow!("Hive owned listener join failed")),
                Err(_) => {
                    lease.task.abort();
                    let _ = lease.task.await;
                    Some(anyhow!("Hive owned listener cleanup timed out"))
                }
            };
        if first_error.is_none() {
            first_error = error;
        }
    }
    first_error.map_or(Ok(()), Err)
}
