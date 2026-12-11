//! Real direct IAM TLS, not Envoy or browser capability qualification.
use crate::common::{
    create_fixture_pem_files, create_fixture_totp_key, fixture_config, fixture_writer,
    listener_leases, mock_publisher, prepare_primary_fixture, AbortWorkersOnDrop,
    IAMRustyTestDescriptor, IamTestListenerLease, MockEventPublisher, TestFixture,
};
use anyhow::{ensure, Context as _};
use axum::Router;
use iam_configuration::security::AuthRateLimitConfig;
use iam_configuration::AppConfig;
use iam_http_server::SERVICE_PREFIX;
use iam_setup::app::IAMRustyApp;
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use reqwest::Client;
use std::{net::TcpListener, num::NonZeroU32, sync::Arc, time::Duration};
use tokio::sync::watch;

async fn tls_material() -> anyhow::Result<(axum_server::tls_rustls::RustlsConfig, String)> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut ca_params = CertificateParams::new(Vec::new())?;
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "IAM browser fixture CA");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
    ];
    let ca_key = KeyPair::generate()?;
    let ca = ca_params.self_signed(&ca_key)?;
    let mut leaf_params = CertificateParams::new(vec!["127.0.0.1".into()])?;
    leaf_params
        .distinguished_name
        .push(DnType::CommonName, "IAM browser fixture server");
    leaf_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    leaf_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    let leaf_key = KeyPair::generate()?;
    let leaf = leaf_params.signed_by(&leaf_key, &ca, &ca_key)?;
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        leaf.pem().into_bytes(),
        leaf_key.serialize_pem().into_bytes(),
    )
    .await?;
    Ok((tls, ca.pem()))
}

/// Start the first IAM root on this fixture's writer with its real HTTPS origin.
///
/// # Errors
///
/// Returns an error if fixture, authority, TLS startup or trusted readiness fails.
pub async fn setup_test_server_browser_tls() -> anyhow::Result<(TestFixture, String, Client)> {
    setup_test_server_browser_tls_with_events(Arc::new(MockEventPublisher::new())).await
}

/// Start the owned HTTPS fixture with an observable login event publisher.
///
/// # Errors
///
/// Returns an error if fixture setup, TLS material or application startup fails.
pub async fn setup_test_server_browser_tls_with_events(
    events: Arc<MockEventPublisher>,
) -> anyhow::Result<(TestFixture, String, Client)> {
    setup_test_server_browser_tls_options(events, |_| {}, std::convert::identity).await
}

/// Enable only an explicitly chosen fixture Link policy on the existing TLS router.
///
/// # Errors
/// Returns the same fixture, TLS and application bootstrap errors as the default helper.
pub async fn setup_test_server_browser_tls_with_link_policy(
    maximum_auth_age: NonZeroU32,
) -> anyhow::Result<(TestFixture, String, Client)> {
    setup_test_server_browser_tls_options(
        Arc::new(MockEventPublisher::new()),
        |config| {
            config.browser.link.enabled = true;
            config.browser.link.maximum_auth_age_seconds = Some(maximum_auth_age);
        },
        std::convert::identity,
    )
    .await
}

/// Start the browser TLS listener with the supplied enabled rate-limit policy.
///
/// # Errors
/// Returns an error if the policy is disabled or listener setup fails.
pub async fn setup_test_server_browser_tls_with_rate_limits(
    limits: AuthRateLimitConfig,
) -> anyhow::Result<(TestFixture, String, Client)> {
    ensure!(
        !limits.disabled,
        "rate-limit fixture requires enabled policy"
    );
    setup_test_server_browser_tls_options(
        Arc::new(MockEventPublisher::new()),
        |config| config.security.rate_limit = limits,
        std::convert::identity,
    )
    .await
}

/// Start the browser TLS listener with request instrumentation.
///
/// # Errors
/// Returns an error if fixture setup or listener startup fails.
pub async fn setup_test_server_browser_tls_with_layer(
    layer: impl FnOnce(Router) -> Router + Send,
) -> anyhow::Result<(TestFixture, String, Client)> {
    setup_test_server_browser_tls_options(Arc::new(MockEventPublisher::new()), |_| {}, layer).await
}

pub async fn setup_test_server_browser_tls_options(
    events: Arc<MockEventPublisher>,
    configure: impl FnOnce(&mut AppConfig) + Send,
    layer: impl FnOnce(Router) -> Router + Send,
) -> anyhow::Result<(TestFixture, String, Client)> {
    prepare_primary_fixture().await?;
    let fixture = TestFixture::new(Arc::new(IAMRustyTestDescriptor)).await?;
    let (base, client) = start_browser_tls(&fixture, Some(events), configure, layer).await?;
    Ok((fixture, base, client))
}

/// Start a browser listener through the real queue publisher selected by the test.
///
/// # Errors
/// Returns an error if fixture, queue publisher, TLS startup or trusted readiness fails.
pub async fn setup_test_server_browser_tls_with_queue(
    descriptor: Arc<impl rustycog::testing::ServiceTestDescriptor<TestFixture> + 'static>,
    configure: impl FnOnce(&mut AppConfig) + Send,
) -> anyhow::Result<(TestFixture, String, Client)> {
    prepare_primary_fixture().await?;
    let fixture = TestFixture::new(descriptor).await?;
    let (base, client) =
        start_browser_tls(&fixture, None, configure, std::convert::identity).await?;
    Ok((fixture, base, client))
}

/// Start an independent TLS listener for the same public authority and writer.
///
/// # Errors
/// Returns an error if configuration, TLS startup or trusted readiness fails.
pub async fn setup_browser_tls_replica(
    fixture: &TestFixture,
    primary_base: &str,
    configure: impl FnOnce(&mut AppConfig) + Send,
) -> anyhow::Result<(String, Client)> {
    let public_origin = primary_base
        .strip_suffix(SERVICE_PREFIX)
        .context("primary fixture must use the IAM prefix")?;
    start_browser_tls(
        fixture,
        Some(Arc::new(MockEventPublisher::new())),
        |config| {
            public_origin.clone_into(&mut config.jwt.public_base_url);
            configure(config);
        },
        std::convert::identity,
    )
    .await
}

async fn start_browser_tls(
    fixture: &TestFixture,
    events: Option<Arc<MockEventPublisher>>,
    configure: impl FnOnce(&mut AppConfig) + Send,
    layer: impl FnOnce(Router) -> Router + Send,
) -> anyhow::Result<(String, Client)> {
    let fixture_db = fixture_writer(fixture)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let origin = format!("https://{address}");
    let (tls, ca) = tls_material().await?;
    let client = Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_pem(ca.as_bytes())?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()?;
    let mut config = fixture_config(fixture)?;
    let files = create_fixture_pem_files(&mut config)?;
    config.totp_key_file = Some(create_fixture_totp_key(&files)?);
    config.jwt.public_base_url = origin.clone();
    configure(&mut config);
    config.server.port = address.port();
    config.server.tls_port = address.port();
    config.server.tls_enabled = true;
    config.jwt.issuer = config.jwt.platform_issuer();
    let issuer = &config.jwt.issuer;
    config.jwt.jwks_url = Some(format!("{issuer}/.well-known/jwks.json"));
    config.auth.jwt.platform_issuer = Some(config.jwt.platform_issuer());
    config.auth.jwt.jwks_url = config.jwt.jwks_url.clone();
    config.auth.jwt.hs256_secret = None;
    config.auth.jwt.allowed_algorithms = vec!["RS256".into()];
    for connector in &mut config.idp.connectors {
        for redirect in &mut connector.redirect_uris {
            let uri = url::Url::parse(redirect)?;
            *redirect = format!("{}{}", config.jwt.public_base_url, uri.path());
        }
    }
    let publisher = events.map(mock_publisher);
    let app = Arc::new(Box::pin(iam_setup::app::build_app_state(config.clone(), publisher)).await?);
    let handle = axum_server::Handle::new();
    let (shutdown, receiver) = watch::channel(false);
    let router = layer(iam_http_server::browser_session::for_tls_listener(
        Router::new().nest(SERVICE_PREFIX, app.router()),
    ));
    let task = tokio::spawn(serve_tls(
        app.clone(),
        router,
        listener,
        tls,
        handle.clone(),
        receiver,
    ));
    listener_leases()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(IamTestListenerLease {
            fixture_db,
            config,
            app,
            shutdown,
            task,
            pem_files: Some(files),
        });
    let base = format!("{origin}{SERVICE_PREFIX}");
    let ready = async {
        let listening = tokio::time::timeout(Duration::from_secs(5), handle.listening()).await?;
        ensure!(
            listening == Some(address),
            "TLS fixture must serve its prebound address"
        );
        let health = client.get(format!("{base}/health")).send().await?;
        ensure!(
            health.status().is_success(),
            "trusted direct IAM TLS readiness must succeed"
        );
        Ok::<(), anyhow::Error>(())
    }
    .await;
    if let Err(error) = ready {
        crate::common::cleanup_test_servers(fixture).await?;
        return Err(error.context("direct IAM TLS fixture startup"));
    }
    Ok((base, client))
}

async fn serve_tls(
    app: Arc<IAMRustyApp>,
    router: Router,
    listener: TcpListener,
    tls: axum_server::tls_rustls::RustlsConfig,
    handle: axum_server::Handle,
    mut receiver: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut workers = app.start_background_tasks();
    let _abort_workers = AbortWorkersOnDrop(
        workers
            .iter()
            .map(tokio::task::JoinHandle::abort_handle)
            .collect(),
    );
    let server = axum_server::from_tcp_rustls(listener, tls)
        .handle(handle.clone())
        .serve(router.into_make_service_with_connect_info::<std::net::SocketAddr>());
    tokio::pin!(server);
    let (result, finished) = tokio::select! {
        result = &mut server => (result.map_err(anyhow::Error::from), true),
        _ = receiver.changed() => (Ok(()), false),
        result = iam_setup::app::wait_for_background_failure(&mut workers) => (result, false),
    };
    handle.graceful_shutdown(Some(Duration::from_secs(2)));
    let drain = if finished {
        Ok(())
    } else {
        tokio::time::timeout(Duration::from_secs(4), &mut server)
            .await
            .context("direct IAM TLS listener drain timed out")
            .and_then(|result| result.context("direct IAM TLS listener drain failed"))
    };
    let cleanup = app.shutdown_background_tasks(&mut workers).await;
    result.and(drain).and(cleanup)
}
