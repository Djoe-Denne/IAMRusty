//! `WorkConnect` composition root and owned HTTP lifecycle.

use axum::Router;
use readiness::ReadinessProbe;
use rustycog::{
    command::GenericCommandService,
    config::ServerConfig,
    core::error::DomainError,
    http::{start_router_owned, AppState, HttpShutdownBudget, OwnedHttpServer, UserIdExtractor},
    permission::InMemoryPermissionChecker,
};
use std::{collections::HashSet, fs, path::Path, sync::Arc, time::Duration};
use tokio::time::Instant;
use work_connect_application::{command::CommandRegistryFactory, Bridge};
use work_connect_configuration::{Config, Instance, Provider};
use work_connect_domain::{
    port::{Authenticator, Signer},
    Connection,
};
use work_connect_http::{create_prefixed_router, create_router, Publication, SERVICE_PREFIX};
use work_connect_infra::{
    repository::Store, ActiveDirectory, CpuBudget, Directory, Issuer, RegistrationSecrets,
    ServiceProvider,
};

/// One composition root in both deployment modes.
pub struct AppBuilder(Config);

/// An initialized service without a bound listener.
pub struct Application {
    proofs: Arc<Store>,
    router: Router,
    probe: Arc<ReadinessProbe>,
    server: ServerConfig,
}

fn failed() -> DomainError {
    DomainError::InvalidInput {
        message: "WorkConnect initialization or lifecycle failed".into(),
    }
}

fn read(path: &Path) -> Result<String, DomainError> {
    fs::read_to_string(path).map_err(|_| boot_error("operator file"))
}

fn boot_error(stage: &str) -> DomainError {
    DomainError::InvalidInput {
        message: format!("WorkConnect startup failed: {stage}"),
    }
}

fn authenticator(
    provider: Provider,
    issuer: &str,
    store: &Store,
    cpu: CpuBudget,
    secrets: &mut RegistrationSecrets,
) -> Result<Arc<dyn Authenticator>, DomainError> {
    match provider {
        Provider::Ldap {
            endpoint,
            people_dn,
            ca_file,
        } => Ok(Arc::new(
            Directory::new(endpoint, people_dn, read(&ca_file)?.as_bytes())
                .map_err(|_| boot_error("directory trust"))?,
        )),
        Provider::AdDs {
            endpoint,
            people_dn,
            ca_file,
            search_account_guid,
            search_password_file,
        } => {
            let directory = ActiveDirectory::new(
                endpoint,
                people_dn,
                &ca_file,
                search_account_guid,
                search_password_file,
                cpu,
                secrets,
            )
            .map_err(|_| boot_error("AD DS registration"))?;
            Ok(Arc::new(directory))
        }
        Provider::Saml {
            entity_id,
            metadata_file,
            certificate_file,
        } => Ok(Arc::new(
            ServiceProvider::new(
                issuer,
                &entity_id,
                &read(&metadata_file)?,
                read(&certificate_file)?,
                store.clone(),
                cpu,
            )
            .map_err(|_| boot_error("SAML metadata or bindings"))?,
        )),
    }
}

impl AppBuilder {
    /// Capture settings before resolving any private material.
    #[must_use]
    pub const fn new(config: Config) -> Self {
        Self(config)
    }

    /// # Errors
    /// Refuses partial registration, key reuse and unavailable storage.
    pub async fn build(self) -> Result<Application, DomainError> {
        let config = self.0;
        config.validate()?;
        let writer = read(&config.database_url_file)?;
        let store = Arc::new(
            Store::connect(writer.trim())
                .await
                .map_err(|_| boot_error("transaction writer"))?,
        );
        let probe = Arc::new(
            ReadinessProbe::new("work-connect-service")
                .with_database(Arc::new(store.readiness_connection())),
        );
        let origin = config.origin.clone();
        let bridge_store = Arc::clone(&store);
        let entries = tokio::task::spawn_blocking(move || {
            register(config.connections, &origin, &bridge_store)
        })
        .await
        .map_err(|_| boot_error("connection registration"))??;
        let publications = entries
            .iter()
            .map(|(slug, bridge)| {
                (
                    slug.clone(),
                    Publication {
                        issuer: bridge.issuer().to_owned(),
                        jwks: bridge.jwks().to_owned(),
                    },
                )
            })
            .collect();
        let (registry, metrics) = CommandRegistryFactory::create_work_connect_registry(
            entries.into_iter().collect(),
            Some(store.clone()),
            &config.command,
        );
        let commands = Arc::new(registry);
        let state = AppState::new(
            Arc::new(GenericCommandService::new(commands)),
            UserIdExtractor::from_inline_jwks(r#"{"keys":[]}"#, None).map_err(|_| failed())?,
            Arc::new(InMemoryPermissionChecker::new()),
        );
        Ok(Application {
            proofs: store,
            router: create_router(state, publications, &config.origin, metrics),
            probe,
            server: config.server,
        })
    }
}

// Read and validate all credentials on one blocking worker. Drop the
// catalogue reuse index before publishing any connection.
fn register(
    connections: Vec<Instance>,
    origin: &str,
    store: &Arc<Store>,
) -> Result<Vec<(String, Bridge)>, DomainError> {
    let mut keys = HashSet::new();
    let mut secrets =
        RegistrationSecrets::new().map_err(|_| boot_error("connection registration"))?;
    let mut entries = Vec::with_capacity(connections.len());
    for item in connections {
        let issuer = format!("{origin}{SERVICE_PREFIX}/{}", item.slug);
        let cpu = CpuBudget::default();
        let signer = Issuer::new(&read(&item.signing_key_file)?, cpu.clone())
            .map_err(|_| boot_error("issuer key"))?;
        let raw = read(&item.client_secret_file)?;
        let secret = raw.trim_end_matches(['\r', '\n']);
        if !(32..=128).contains(&secret.len())
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || !keys.insert(signer.jwks().to_owned())
        {
            return Err(boot_error("connection registration"));
        }
        secrets
            .reserve(secret)
            .map_err(|_| boot_error("connection registration"))?;
        let upstream = authenticator(item.provider, &issuer, store, cpu, &mut secrets)?;
        let client = Connection {
            issuer,
            organization: item.organization,
            client_id: item.client_id,
            redirect_uri: item.redirect_uri,
            test_redirect_uri: item.test_redirect_uri,
            signup_redirect_uri: item.signup_redirect_uri,
        };
        entries.push((
            item.slug,
            Bridge::new(client, secret, upstream, store.clone(), Arc::new(signer)),
        ));
    }
    Ok(entries)
}

impl Application {
    /// Return the unprefixed service for the modular monolith.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// Shared database-aware readiness.
    #[must_use]
    pub fn readiness(&self) -> Arc<ReadinessProbe> {
        self.probe.clone()
    }

    /// # Errors
    /// Refuses a failed TLS or listener bind.
    pub async fn start(&self) -> Result<OwnedHttpServer, DomainError> {
        let router = create_prefixed_router(self.router(), self.readiness());
        start_router_owned(router, self.server.clone())
            .await
            .map_err(|_| failed())
    }

    /// The serving root polls this future alongside the listener. An idle
    /// provider cancellation must expire even when no new request arrives.
    /// Dropping the future on shutdown leaves no detached worker.
    pub async fn maintain_proofs(&self) {
        let mut ticks = tokio::time::interval(Duration::from_secs(5));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticks.tick().await;
            if self.proofs.expire_proofs().await.is_err() {
                tracing::warn!(
                    event = "work_proof_expiry_unavailable",
                    "Proof expiry will retry"
                );
            }
        }
    }

    /// # Errors
    /// Reports unexpected termination, signal or shutdown failure.
    pub async fn run(self) -> Result<(), DomainError> {
        let mut server = self.start().await?;
        let result = tokio::select! {
            signal = tokio::signal::ctrl_c() => signal.map_err(|_| failed()),
            _ = server.wait_for_server_exit() => Err(failed()),
            () = self.maintain_proofs() => Err(failed()),
        };
        let now = Instant::now();
        let budget =
            HttpShutdownBudget::new(now + Duration::from_secs(5), now + Duration::from_secs(6))
                .map_err(|_| failed())?;
        server.request_shutdown(budget);
        if server.join().await.map_err(|_| failed())?.forced {
            return Err(failed());
        }
        result
    }
}
