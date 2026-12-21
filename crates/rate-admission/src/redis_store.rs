//! One bounded, multiplexed TLS connection per service instance.

use super::{Counter, Refusal, Service};
use redis::{aio::MultiplexedConnection, AsyncConnectionConfig, Client, ConnectionInfo, Value};
use std::{fs::File, io::Read, sync::Arc, time::Duration};
use tokio::{
    sync::{Mutex, Semaphore},
    time::{timeout_at, Instant},
};
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

const SCRIPT: &str = include_str!("admit.lua");
const DEADLINE: Duration = Duration::from_millis(250);
const MAX_IN_FLIGHT: usize = 64;

pub struct RedisStore {
    client: Client,
    connection: Mutex<Option<Arc<MultiplexedConnection>>>,
    slots: Semaphore,
}

impl RedisStore {
    pub(super) fn load(service: Service) -> Result<(Self, Zeroizing<Vec<u8>>), &'static str> {
        let url = service
            .setting("REDIS_URL")
            .map_err(|_| "missing admission Redis URL")?;
        let password = material(service, "REDIS_PASSWORD_FILE", 1024)?;
        let password = std::str::from_utf8(&password).map_err(|_| "invalid admission ACL file")?;
        let password = password.strip_suffix('\n').unwrap_or(password);
        let password = password.strip_suffix('\r').unwrap_or(password);
        let info = connection_info(&url, service, password.to_owned())?;
        let key = material(service, "KEY_FILE", 32)?;
        if key.len() != 32 || key.iter().all(|byte| *byte == 0) {
            return Err("invalid admission digest key");
        }
        let ca = material(service, "REDIS_CA_FILE", 256 * 1024)?;
        validate_ca(&ca)?;
        // The driver enables ring alongside the workspace's aws-lc-rs provider.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        }
        let client = Client::build_with_tls(
            info,
            redis::TlsCertificates {
                client_tls: None,
                root_cert: Some(ca.to_vec()),
            },
        )
        .map_err(|_| "invalid admission TLS configuration")?;
        Ok((
            Self {
                client,
                connection: Mutex::new(None),
                slots: Semaphore::new(MAX_IN_FLIGHT),
            },
            key,
        ))
    }

    async fn acquire(&self) -> Result<Arc<MultiplexedConnection>, Refusal> {
        let mut cached = self.connection.lock().await;
        if let Some(connection) = cached.as_ref() {
            return Ok(Arc::clone(connection));
        }
        // Single flight during reconnect; commands run outside the mutex.
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(DEADLINE)
            .set_response_timeout(DEADLINE);
        let connection = self
            .client
            .get_multiplexed_async_connection_with_config(&config)
            .await
            .map_err(|_| Refusal::Unavailable)?;
        let connection = Arc::new(connection);
        *cached = Some(Arc::clone(&connection));
        drop(cached);
        Ok(connection)
    }

    pub(super) async fn charge(&self, counters: &[Counter], seconds: u64) -> Result<(), Refusal> {
        let _slot = self.slots.try_acquire().map_err(|_| Refusal::Unavailable)?;
        let deadline = Instant::now() + DEADLINE;
        let connection = timeout_at(deadline, self.acquire())
            .await
            .map_err(|_| Refusal::Unavailable)??;
        if Instant::now() >= deadline {
            return Err(Refusal::Unavailable);
        }
        let mut handle = connection.as_ref().clone();
        let cmd = command(counters, seconds);
        let result = timeout_at(deadline, cmd.query_async::<Value>(&mut handle)).await;
        if let Ok(Ok(reply)) = result {
            if Instant::now() < deadline {
                return decode(&reply, seconds);
            }
        }
        // The write may have committed. Never retry this decision. An older
        // request must not evict a newer connection installed by another task.
        if let Ok(mut cached) = self.connection.try_lock() {
            if cached.as_ref().is_some_and(|c| Arc::ptr_eq(c, &connection)) {
                *cached = None;
            }
        }
        Err(Refusal::Unavailable)
    }
}

fn material(service: Service, name: &str, max: u64) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let path = service
        .setting(name)
        .map_err(|_| "missing admission material path")?;
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(path)
        .and_then(|file| file.take(max + 1).read_to_end(&mut bytes))
        .map_err(|_| "unreadable admission material")?;
    if bytes.is_empty() || bytes.len() as u64 > max {
        return Err("invalid admission material length");
    }
    Ok(bytes)
}

fn connection_info(
    endpoint: &str,
    service: Service,
    password: String,
) -> Result<ConnectionInfo, &'static str> {
    use redis::{ConnectionAddr, IntoConnectionInfo, ProtocolVersion};

    let invalid = "invalid admission TLS endpoint or ACL";
    let url = url::Url::parse(endpoint).map_err(|_| invalid)?;
    if !endpoint.starts_with("rediss://")
        || endpoint.contains('@')
        || endpoint
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        || url.scheme() != "rediss"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
        || url.port() == Some(0)
        || password.is_empty()
        || password
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid);
    }
    let mut info = endpoint.into_connection_info().map_err(|_| invalid)?;
    if !matches!(
        info.addr,
        ConnectionAddr::TcpTls {
            insecure: false,
            ..
        }
    ) {
        return Err(invalid);
    }
    // HELLO 3 AUTH always supplies the service user. No password-only fallback.
    info.redis.protocol = ProtocolVersion::RESP3;
    info.redis.username = Some(format!("admission-{}", service.name()));
    info.redis.password = Some(password);
    Ok(info)
}

fn validate_ca(pem: &[u8]) -> Result<(), &'static str> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};

    let invalid = "invalid admission trust anchors";
    let mut roots = rustls::RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(pem) {
        roots
            .add(certificate.map_err(|_| invalid)?)
            .map_err(|_| invalid)?;
    }
    if roots.is_empty() {
        return Err(invalid);
    }
    Ok(())
}

fn command(counters: &[Counter], seconds: u64) -> redis::Cmd {
    let mut cmd = redis::cmd("EVAL");
    cmd.arg(SCRIPT).arg(counters.len());
    for counter in counters {
        cmd.arg(&counter.key);
    }
    cmd.arg(seconds * 1000);
    for counter in counters {
        cmd.arg(counter.limit);
    }
    cmd
}

fn decode(reply: &Value, seconds: u64) -> Result<(), Refusal> {
    let Value::Int(raw) = reply else {
        return Err(Refusal::Unavailable);
    };
    let ms = u64::try_from(*raw).map_err(|_| Refusal::Unavailable)?;
    if ms == 0 {
        return Ok(());
    }
    if ms > seconds * 1000 {
        return Err(Refusal::Unavailable);
    }
    let delay = u32::try_from(ms.div_ceil(1000).min(60)).map_err(|_| Refusal::Unavailable)?;
    Err(Refusal::Exhausted(delay))
}
