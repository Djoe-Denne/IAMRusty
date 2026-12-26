//! `WorkConnect` composition root and owned HTTP lifecycle.

use axum::Router;
use readiness::ReadinessProbe;
use rustycog::{
    command::GenericCommandService,
    config::ServerConfig,
    core::error::DomainError,
    http::{AppState, HttpShutdownBudget, OwnedHttpServer, UserIdExtractor},
    permission::InMemoryPermissionChecker,
};
use std::{collections::HashSet, fs, path::Path, sync::Arc, time::Duration};
use tokio::time::Instant;
pub use work_connect_application::command::DirectoryControl;
use work_connect_application::{command::CommandRegistryFactory, Bridge};
use work_connect_configuration::{Config, Instance, LoginBinding, Provider, ScimSource};
pub use work_connect_domain::provisioning::Reason as DirectoryFailure;
use work_connect_domain::{
    port::{Authenticator, Signer},
    provisioning::{Binding, ConfigRevision, Epoch, Scope, SourceKind},
    Connection,
};
use work_connect_http::{
    create_prefixed_router, create_router, directory, scim, Publication, SERVICE_PREFIX,
};
use work_connect_infra::repository::administration::DirectoryWriter;
use work_connect_infra::{
    repository::Store, ActiveDirectory, CpuBudget, Directory, Issuer, RegistrationSecrets,
    ServiceProvider,
};

/// One composition root in both deployment modes.
pub struct AppBuilder(Config);

/// An initialized service without a bound listener.
pub struct Application {
    control: DirectoryControl,
    directory_peer: Option<Arc<directory::Peer>>,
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
            samba_domain,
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
            Ok(Arc::new(directory.with_samba_domain(samba_domain)))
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
        let (entries, sources, directory, directory_peer) =
            tokio::task::spawn_blocking(move || {
                let mut secrets =
                    RegistrationSecrets::new().map_err(|_| boot_error("registration"))?;
                let entries = register(config.connections, &origin, &bridge_store, &mut secrets)?;
                let (sources, bindings) = register_sources(config.scim, &mut secrets)?;
                let directory_peer = config
                    .directory_peer
                    .map(|peer| {
                        let raw = read(&peer.token_file)?;
                        let token = raw.trim_end_matches(['\r', '\n']);
                        let peer = directory::Peer::new(peer.client_leaf_sha256, token)
                            .ok_or_else(|| boot_error("directory peer"))?;
                        secrets
                            .reserve(token)
                            .map_err(|_| boot_error("directory peer"))?;
                        Ok::<_, DomainError>(Arc::new(peer))
                    })
                    .transpose()?;
                let directory = DirectoryWriter::new(
                    bridge_store,
                    bindings,
                    config.directory_exports,
                    &mut secrets,
                )
                .map_err(|_| boot_error("directory catalogue"))?;
                Ok::<_, DomainError>((entries, sources, directory, directory_peer))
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
            Some(Arc::new(directory)),
            &config.command,
        );
        let commands = Arc::new(registry);
        let state = AppState::new(
            Arc::new(GenericCommandService::new(commands)),
            UserIdExtractor::from_inline_jwks(r#"{"keys":[]}"#, None).map_err(|_| failed())?,
            Arc::new(InMemoryPermissionChecker::new()),
        );
        let provisioning = scim::router(
            state.command_service.clone(),
            config.origin.clone(),
            sources,
        );
        Ok(Application {
            control: DirectoryControl::new(state.command_service.clone()),
            directory_peer,
            proofs: store,
            router: create_router(state, publications, &config.origin, metrics).merge(provisioning),
            probe,
            server: config.server,
        })
    }
}

type PushRegistration = (Binding, Option<LoginBinding>);

fn register_sources(
    sources: Vec<ScimSource>,
    secrets: &mut RegistrationSecrets,
) -> Result<(Vec<scim::Registration>, Vec<PushRegistration>), DomainError> {
    sources
        .into_iter()
        .map(|source| {
            let raw = read(&source.token_file)?;
            let token = raw.trim_end_matches(['\r', '\n']);
            let binding = Binding {
                scope: Scope {
                    organization: source.organization,
                    population: source.population,
                    source: source.source,
                },
                fingerprint: source.fingerprint,
                epoch: Epoch(source.epoch),
                config: ConfigRevision(source.config_revision),
                kind: SourceKind::Scim,
                enabled: true,
            };
            let mut registration = scim::Registration::new(binding, token)
                .ok_or_else(|| boot_error("SCIM registration"))?;
            secrets
                .reserve(token)
                .map_err(|_| boot_error("SCIM registration"))?;
            if let Some(prev_file) = &source.previous_token_file {
                let prev_raw = read(prev_file)?;
                let prev_token = prev_raw.trim_end_matches(['\r', '\n']);
                registration = registration
                    .with_previous_token(prev_token)
                    .ok_or_else(|| boot_error("SCIM registration"))?;
                secrets
                    .reserve(prev_token)
                    .map_err(|_| boot_error("SCIM registration"))?;
            }
            Ok((registration, (binding, source.login)))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|entries| entries.into_iter().unzip())
}

// Read and validate all credentials on one blocking worker. Drop the
// catalogue reuse index before publishing any connection.
fn register(
    connections: Vec<Instance>,
    origin: &str,
    store: &Arc<Store>,
    secrets: &mut RegistrationSecrets,
) -> Result<Vec<(String, Bridge)>, DomainError> {
    let mut keys = HashSet::new();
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
        let upstream = authenticator(item.provider, &issuer, store, cpu, secrets)?;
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
    /// Trusted capability for the monolith's Hive adapter.
    #[must_use]
    pub fn directory_control(&self) -> DirectoryControl {
        self.control.clone()
    }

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
        let mut router = self.router();
        if let Some(peer) = &self.directory_peer {
            router = router.merge(directory::router(self.control.clone(), peer.clone()));
        }
        let router = create_prefixed_router(router, self.readiness());
        security_invariants::start_hardened_router_owned_with_profile(
            router,
            self.server.clone(),
            security_invariants::TlsPolicyProfile::TlsServerOnly,
        )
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

#[cfg(test)]
mod tests {
    use super::register_sources;
    use work_connect_configuration::ScimSource;
    use work_connect_infra::RegistrationSecrets;

    #[test]
    fn register_sources_accepts_previous_token_file_and_blocks_token_reuse() {
        let dir = std::env::temp_dir().join(format!("wc-scim-setup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let primary_path = dir.join("primary.tok");
        let prev_path = dir.join("previous.tok");
        let primary = work_connect_domain::digest("primary-setup-scim-secret");
        let previous = work_connect_domain::digest("previous-setup-scim-secret");
        std::fs::write(&primary_path, format!("{primary}\n")).unwrap();
        std::fs::write(&prev_path, format!("{previous}\n")).unwrap();

        let source = ScimSource {
            organization: uuid::Uuid::new_v4(),
            population: uuid::Uuid::new_v4(),
            source: uuid::Uuid::new_v4(),
            fingerprint: [9_u8; 32],
            epoch: 1,
            config_revision: 1,
            token_file: primary_path.clone(),
            previous_token_file: Some(prev_path.clone()),
            login: None,
        };
        let mut secrets = RegistrationSecrets::new().unwrap();
        let (regs, bindings) = register_sources(vec![source], &mut secrets).unwrap();
        assert_eq!(regs.len(), 1);
        assert_eq!(bindings.len(), 1);

        // Reusing the same previous_token across sources must fail closed.
        let dup = ScimSource {
            organization: uuid::Uuid::new_v4(),
            population: uuid::Uuid::new_v4(),
            source: uuid::Uuid::new_v4(),
            fingerprint: [8_u8; 32],
            epoch: 1,
            config_revision: 1,
            token_file: primary_path,
            previous_token_file: Some(prev_path),
            login: None,
        };
        assert!(register_sources(vec![dup], &mut secrets).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
