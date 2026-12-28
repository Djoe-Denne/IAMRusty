use crate::clock::boot_time;
use crate::replica_proof::{
    canonical_epoch, BrowserSession, BrowserSnapshot, Proof, ReplicaAdmission, ReplicaSource,
    Snapshot,
};
use reqwest::{header::HeaderValue, Certificate, Client, ClientBuilder, Identity, StatusCode, Url};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};
use sqlx::Row as _;
use std::{
    path::Path,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};
use tokio::time::{interval, timeout, MissedTickBehavior};
use uuid::Uuid;

const PROBE_INTERVAL: Duration = Duration::from_secs(1);
const PROBE_BUDGET: Duration = Duration::from_millis(900);
const DEFAULT_REPLICA_MAX_CONNECTIONS: u32 = 16;
const MAX_REPLICA_CONNECTIONS: u32 = 64;
const SNAPSHOT_SQL: &str = "
    SELECT r.generation,
           EXISTS (SELECT 1 FROM public.iam_session_liveness_checkpoints WHERE challenge = $2),
           (SELECT auth_epoch FROM public.iam_session_liveness_epochs WHERE subject = $3)
    FROM public.iam_session_liveness_ready r
    WHERE r.configured_generation = $1";
const BROWSER_SNAPSHOT_SQL: &str = include_str!("browser_snapshot.sql");

struct PostgresReplica {
    pool: PgPool,
    configured_generation: Uuid,
}

impl PostgresReplica {
    fn new(options: PgConnectOptions, configured_generation: Uuid, max_connections: u32) -> Self {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(Duration::from_millis(150))
            .connect_lazy_with(rustycog::db::runtime_postgres_options(options));
        Self {
            pool,
            configured_generation,
        }
    }

    async fn ready_generation(&self) -> Option<Uuid> {
        sqlx::query_scalar(
            "SELECT generation FROM public.iam_session_liveness_ready WHERE configured_generation = $1",
        )
        .bind(self.configured_generation)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
    }
}

#[async_trait::async_trait]
impl ReplicaSource for PostgresReplica {
    async fn snapshot(&self, challenge: Uuid, subject: Uuid) -> Option<Snapshot> {
        let (generation, applied, epoch): (Uuid, bool, Option<String>) =
            sqlx::query_as(SNAPSHOT_SQL)
                .bind(self.configured_generation)
                .bind(challenge)
                .bind(subject)
                .fetch_optional(&self.pool)
                .await
                .ok()??;
        let epoch = match epoch {
            Some(text) => Some(canonical_epoch(&text)?),
            None => None,
        };
        Some(Snapshot {
            ready_generation: Some(generation),
            applied_challenge: applied.then_some(challenge),
            epoch,
        })
    }

    async fn browser_snapshot(&self, challenge: Uuid, digest: [u8; 32]) -> Option<BrowserSnapshot> {
        let row = sqlx::query(BROWSER_SNAPSHOT_SQL)
            .bind(self.configured_generation)
            .bind(challenge)
            .bind(hex::encode(digest))
            .fetch_optional(&self.pool)
            .await
            .ok()??;
        let proof = Snapshot {
            ready_generation: Some(row.try_get("generation").ok()?),
            applied_challenge: row.try_get::<bool, _>("applied").ok()?.then_some(challenge),
            epoch: row
                .try_get::<Option<&str>, _>("account_epoch")
                .ok()?
                .and_then(canonical_epoch),
        };
        let session = match row.try_get::<Option<Uuid>, _>("user_id").ok()? {
            Some(user_id) => Some((
                BrowserSession {
                    user_id,
                    issuer: row.try_get("issuer").ok()?,
                    auth_epoch: canonical_epoch(row.try_get("session_epoch").ok()?)?,
                    public_jwk: row.try_get("public_jwk").ok()?,
                    expires_at: row.try_get("expires_at").ok()?,
                    idle_expires_at: row.try_get("idle_expires_at").ok()?,
                    step_up_verified_at: row.try_get("step_up_verified_at").ok()?,
                },
                row.try_get("terminated").ok()?,
            )),
            None => None,
        };
        Some(BrowserSnapshot { proof, session })
    }
}

struct CheckpointClient {
    http: Client,
    endpoint: Url,
    token: Option<HeaderValue>,
}

impl CheckpointClient {
    async fn prove(&self, replica: &PostgresReplica) -> Option<Proof> {
        let generation = replica.ready_generation().await?;
        let challenge = Uuid::new_v4();
        let started = boot_time()?;
        let mut req = self.http.post(self.endpoint.clone());
        if let Some(token) = &self.token {
            req = req.header("x-iam-checkpoint-token", token.clone());
        }
        let response = req
            .json(&serde_json::json!({ "challenge": challenge }))
            .send()
            .await
            .ok()?;
        if response.status() != StatusCode::NO_CONTENT {
            return None;
        }
        let mut ticks = interval(Duration::from_millis(40));
        loop {
            ticks.tick().await;
            let snapshot = replica.snapshot(challenge, Uuid::nil()).await?;
            if snapshot.ready_generation != Some(generation) {
                return None;
            }
            if snapshot.applied_challenge == Some(challenge) {
                return Some(Proof {
                    challenge,
                    generation,
                    started,
                });
            }
        }
    }
}

pub struct ReplicaRuntime {
    replica: Arc<PostgresReplica>,
    checkpoint: CheckpointClient,
}

impl ReplicaRuntime {
    pub(super) fn from_env() -> Result<Option<Self>, String> {
        let dsn = match std::env::var("EXT_AUTHZ_REPLICA_DSN") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => return Ok(None),
            Err(_) => return Err("invalid replica DSN".into()),
        };
        if boot_time().is_none() {
            return Err("replica admission requires a suspend-inclusive clock".into());
        }
        let options = dsn
            .parse::<PgConnectOptions>()
            .map_err(|_| "invalid replica DSN")?;
        if !matches!(options.get_ssl_mode(), PgSslMode::VerifyFull) {
            return Err("replica DSN requires sslmode=verify-full".into());
        }
        let configured_generation = std::env::var("EXT_AUTHZ_REPLICA_GENERATION")
            .ok()
            .and_then(|value| Uuid::parse_str(&value).ok())
            .ok_or("missing or invalid replica generation")?;
        let max_connections = parse_replica_max_connections(
            std::env::var("EXT_AUTHZ_REPLICA_MAX_CONNECTIONS")
                .ok()
                .as_deref(),
        )?;
        let checkpoint = CheckpointClient::from_env()?;
        Ok(Some(Self {
            replica: Arc::new(PostgresReplica::new(
                options,
                configured_generation,
                max_connections,
            )),
            checkpoint,
        }))
    }

    pub(super) fn start(self) -> Arc<ReplicaAdmission> {
        let admission = Arc::new(ReplicaAdmission {
            clock: Arc::new(boot_time),
            proof: RwLock::new(None),
            source: self.replica.clone(),
        });
        let worker = admission.clone();
        tokio::spawn(async move {
            let mut ticks = interval(PROBE_INTERVAL);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                ticks.tick().await;
                if let Ok(Some(proof)) =
                    timeout(PROBE_BUDGET, self.checkpoint.prove(&self.replica)).await
                {
                    worker
                        .proof
                        .write()
                        .unwrap_or_else(PoisonError::into_inner)
                        .replace(proof);
                } else {
                    tracing::debug!("replica checkpoint unverified");
                }
            }
        });
        admission
    }
}

impl CheckpointClient {
    fn from_env() -> Result<Self, String> {
        let endpoint = std::env::var("EXT_AUTHZ_CHECKPOINT_URL")
            .ok()
            .and_then(|value| Url::parse(&value).ok())
            .filter(|url| {
                url.scheme() == "https"
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.path() == "/iam/internal/auth/session-liveness/checkpoint"
            })
            .ok_or("checkpoint endpoint requires the private HTTPS IAM checkpoint URL")?;
        let token = match std::env::var("EXT_AUTHZ_CHECKPOINT_TOKEN") {
            Ok(value) if !value.trim().is_empty() => {
                let mut hv = HeaderValue::from_str(&value)
                    .map_err(|_| "missing or invalid checkpoint capability")?;
                hv.set_sensitive(true);
                Some(hv)
            }
            Ok(_) | Err(std::env::VarError::NotPresent) => None,
            Err(_) => return Err("missing or invalid checkpoint capability".into()),
        };
        let http = iam_https_client(
            "EXT_AUTHZ_CHECKPOINT_CA_FILE",
            "EXT_AUTHZ_CHECKPOINT_IDENTITY_FILE",
        )?;
        Ok(Self {
            http,
            endpoint,
            token,
        })
    }
}

pub fn iam_https_client(ca: &str, identity: &str) -> Result<Client, String> {
    build_iam_https_client(
        tls_file(ca)?.as_deref(),
        tls_file(identity)?.as_deref(),
        false,
    )
}

pub fn reserved_iam_https_client(ca: &Path, identity: &Path) -> Result<Client, String> {
    let ca = std::fs::read(ca).map_err(|_| "cannot read EXT_AUTHZ_RESERVED_FALLBACK_CA_FILE")?;
    let identity = std::fs::read(identity)
        .map_err(|_| "cannot read EXT_AUTHZ_RESERVED_FALLBACK_IDENTITY_FILE")?;
    build_iam_https_client(Some(&ca), Some(&identity), true)
}

pub fn iam_http_policy() -> ClientBuilder {
    Client::builder()
        .use_rustls_tls()
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
}

fn build_iam_https_client(
    ca: Option<&[u8]>,
    identity: Option<&[u8]>,
    reserved: bool,
) -> Result<Client, String> {
    let mut http = iam_http_policy();
    if reserved {
        http = http.https_only(true);
    }
    if let Some(pem) = ca {
        let certs = Certificate::from_pem_bundle(pem).map_err(|_| "invalid IAM workload CA")?;
        if reserved && certs.is_empty() {
            return Err("missing IAM workload CA certificates".into());
        }
        for cert in certs {
            http = http.add_root_certificate(cert);
        }
        http = http.tls_built_in_root_certs(false);
    }
    if let Some(pem) = identity {
        let identity = Identity::from_pem(pem).map_err(|_| "invalid IAM workload TLS identity")?;
        http = http.identity(identity);
    }
    http.build()
        .map_err(|_| "IAM workload HTTP client setup failed".into())
}

fn parse_replica_max_connections(raw: Option<&str>) -> Result<u32, String> {
    raw.map_or(Ok(DEFAULT_REPLICA_MAX_CONNECTIONS), |value| {
        value
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|count| (1..=MAX_REPLICA_CONNECTIONS).contains(count))
            .ok_or_else(|| "invalid EXT_AUTHZ_REPLICA_MAX_CONNECTIONS".into())
    })
}

fn tls_file(variable: &str) -> Result<Option<Vec<u8>>, String> {
    std::env::var_os(variable)
        .map(|path| std::fs::read(path).map_err(|_| format!("cannot read {variable}")))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::{
        build_iam_https_client, parse_replica_max_connections, PgSslMode, PostgresReplica, Uuid,
    };

    #[test]
    fn replica_pool_cap_parser_uses_default_and_rejects_out_of_range_values() {
        assert_eq!(parse_replica_max_connections(None).unwrap(), 16);
        assert_eq!(parse_replica_max_connections(Some("24")).unwrap(), 24);
        assert!(parse_replica_max_connections(Some("0")).is_err());
        assert!(parse_replica_max_connections(Some("65")).is_err());
        assert!(parse_replica_max_connections(Some("bad")).is_err());
    }

    #[tokio::test]
    async fn admission_replica_preserves_tls_and_bounds_postgres_work() {
        let options = "postgres://localhost/fixture?sslmode=verify-full&application_name=admission"
            .parse()
            .unwrap();
        let replica = PostgresReplica::new(options, Uuid::new_v4(), 16);
        let startup = replica.pool.connect_options();
        assert_eq!(startup.get_application_name(), Some("admission"));
        assert!(matches!(startup.get_ssl_mode(), PgSslMode::VerifyFull));
        assert!(startup
            .get_options()
            .unwrap_or_default()
            .ends_with("-c statement_timeout=3s -c idle_in_transaction_session_timeout=5s"));
    }

    #[test]
    fn reserved_fallback_rejects_an_empty_ca_bundle() {
        assert_eq!(
            build_iam_https_client(Some(b""), Some(b""), true)
                .err()
                .as_deref(),
            Some("missing IAM workload CA certificates")
        );
    }
}
