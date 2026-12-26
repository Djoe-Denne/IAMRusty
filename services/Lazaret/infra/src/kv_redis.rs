//! Redis KV adapter. Layout: HASH `lazaret:kv:{binding}` + HASH `lazaret:cas:{binding}`.

use apparatus_contracts::{
    ApparatusError, BindingId, KvStore, MAX_KV_ENTRIES_PER_BINDING, MAX_KV_KEY_LEN,
    MAX_KV_VALUE_BYTES,
};
use async_trait::async_trait;
use lazaret_domain::AsyncKvStore;
use redis::{Commands, IntoConnectionInfo};
use std::path::Path;

/// Redis KV namespaced by `binding_id`. Caller still only passes `key`.
#[derive(Clone)]
pub struct RedisKvStore {
    client: redis::Client,
}

impl RedisKvStore {
    /// Connect using `redis://host:port` with optional ACL credentials.
    ///
    /// # Errors
    ///
    /// Returns [`ApparatusError::InvalidOperation`] if the URL is unusable or not plaintext TCP.
    /// Use [`Self::connect_tls`] for a verified TLS endpoint with an explicit CA.
    pub fn connect(url: &str) -> Result<Self, ApparatusError> {
        Self::connect_with_auth(url, None, None)
    }

    /// Connect using `redis://host:port` and optional Redis 7 ACL username/password.
    ///
    /// # Errors
    ///
    /// Returns [`ApparatusError::InvalidOperation`] if the URL is unusable or not plaintext TCP.
    pub fn connect_with_auth(
        url: &str,
        username: Option<String>,
        password: Option<String>,
    ) -> Result<Self, ApparatusError> {
        let mut info = url.into_connection_info().map_err(|_| store_failed())?;
        if !matches!(info.addr, redis::ConnectionAddr::Tcp(..)) {
            return Err(store_failed());
        }
        if let Some(user) = username.filter(|u| !u.trim().is_empty()) {
            info.redis.username = Some(user);
        }
        if let Some(pass) = password.filter(|p| !p.is_empty()) {
            info.redis.password = Some(pass);
        }
        let client = redis::Client::open(info).map_err(|_| store_failed())?;
        Ok(Self { client })
    }

    /// Construct a native TLS client with explicit PEM trust anchors.
    /// No network connection is made until a KV operation is performed.
    ///
    /// # Errors
    ///
    /// Returns [`ApparatusError::InvalidOperation`] for a non-TLS/insecure URL,
    /// unreadable or invalid CA bundle, or invalid native client parameters.
    pub fn connect_tls(url: &str, ca_cert_path: &Path) -> Result<Self, ApparatusError> {
        Self::connect_tls_with_auth(url, ca_cert_path, None, None)
    }

    /// Construct a native TLS client with explicit PEM trust anchors and optional Redis ACL credentials.
    ///
    /// # Errors
    ///
    /// Returns [`ApparatusError::InvalidOperation`] for a non-TLS/insecure URL,
    /// unreadable or invalid CA bundle, or invalid native client parameters.
    pub fn connect_tls_with_auth(
        url: &str,
        ca_cert_path: &Path,
        username: Option<String>,
        password: Option<String>,
    ) -> Result<Self, ApparatusError> {
        use rustls::pki_types::{pem::PemObject, CertificateDer};

        let mut info = url.into_connection_info().map_err(|_| store_failed())?;
        if !matches!(
            info.addr,
            redis::ConnectionAddr::TcpTls {
                insecure: false,
                ..
            }
        ) {
            return Err(store_failed());
        }
        if let Some(user) = username.filter(|u| !u.trim().is_empty()) {
            info.redis.username = Some(user);
        }
        if let Some(pass) = password.filter(|p| !p.is_empty()) {
            info.redis.password = Some(pass);
        }
        let ca_pem = std::fs::read(ca_cert_path).map_err(|_| store_failed())?;
        // The driver accepts a PEM stream with zero certificates. Refuse it
        // here instead of deferring an invalid CA input to the first handshake.
        let mut roots = rustls::RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(&ca_pem) {
            roots
                .add(cert.map_err(|_| store_failed())?)
                .map_err(|_| store_failed())?;
        }
        if roots.is_empty() {
            return Err(store_failed());
        }
        // Redis also enables ring. With both providers compiled, Rustls cannot
        // pick one implicitly. Respect an installed provider, otherwise use the
        // workspace's native aws-lc-rs provider (a racing install is harmless).
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        }
        let client = redis::Client::build_with_tls(
            info,
            redis::TlsCertificates {
                client_tls: None,
                root_cert: Some(ca_pem),
            },
        )
        .map_err(|_| store_failed())?;
        Ok(Self { client })
    }

    fn connection(&self) -> Result<redis::Connection, ApparatusError> {
        self.client.get_connection().map_err(|_| store_failed())
    }

    /// Delete both hashes for one binding.
    ///
    /// # Errors
    ///
    /// Returns [`ApparatusError`] if the Redis connection or script fails.
    fn purge_namespace(&self, binding: &BindingId) -> Result<(), ApparatusError> {
        let mut con = self.connection()?;
        let script = redis::Script::new(
            r"
redis.call('DEL', KEYS[1])
redis.call('DEL', KEYS[2])
return 1
",
        );
        let _: i32 = script
            .key(kv_hash(binding))
            .key(cas_hash(binding))
            .invoke(&mut con)
            .map_err(|_| store_failed())?;
        Ok(())
    }
}

fn store_failed() -> ApparatusError {
    ApparatusError::InvalidOperation {
        reason: "kv store failed".to_owned(),
    }
}

fn redis_error_text(error: &redis::RedisError) -> String {
    format!(
        "{} {} {}",
        error,
        error.code().unwrap_or(""),
        error.detail().unwrap_or("")
    )
}

fn check_key(key: &str) -> Result<(), ApparatusError> {
    if key.is_empty() || key.chars().count() > MAX_KV_KEY_LEN {
        return Err(ApparatusError::InvalidOperation {
            reason: "kv key length out of bounds".to_owned(),
        });
    }
    Ok(())
}

fn kv_hash(binding: &BindingId) -> String {
    format!("lazaret:kv:{}", binding.as_str())
}

fn cas_hash(binding: &BindingId) -> String {
    format!("lazaret:cas:{}", binding.as_str())
}

impl KvStore for RedisKvStore {
    fn kv_get(&self, binding: &BindingId, key: &str) -> Result<Option<Vec<u8>>, ApparatusError> {
        check_key(key)?;
        let mut con = self.connection()?;
        let found: Option<Vec<u8>> = con
            .hget(kv_hash(binding), key)
            .map_err(|_| store_failed())?;
        Ok(found)
    }

    fn kv_put(
        &self,
        binding: &BindingId,
        key: &str,
        value: &[u8],
        expected_cas: Option<i64>,
    ) -> Result<i64, ApparatusError> {
        check_key(key)?;
        if value.len() > MAX_KV_VALUE_BYTES {
            return Err(ApparatusError::PayloadTooLarge {
                max: MAX_KV_VALUE_BYTES,
                actual: value.len(),
            });
        }
        let mut con = self.connection()?;
        let script = redis::Script::new(
            r"
local cas_hash = KEYS[1]
local kv_hash = KEYS[2]
local field = ARGV[1]
local expected = ARGV[2]
local value = ARGV[3]
local quota = tonumber(ARGV[4])
local current = redis.call('HGET', cas_hash, field)
local cur = 0
if current then cur = tonumber(current) end
if expected ~= '' then
  if cur ~= tonumber(expected) then return redis.error_reply('cas mismatch') end
end
if not current then
  local n = redis.call('HLEN', kv_hash)
  if n >= quota then return redis.error_reply('kv entry quota exceeded') end
end
local nxt = cur + 1
redis.call('HSET', cas_hash, field, nxt)
redis.call('HSET', kv_hash, field, value)
return nxt
",
        );
        let expected = expected_cas.map(|n| n.to_string()).unwrap_or_default();
        let quota = i64::try_from(MAX_KV_ENTRIES_PER_BINDING).map_err(|_| {
            ApparatusError::InvalidOperation {
                reason: "kv entry quota exceeds i64".to_owned(),
            }
        })?;
        let next: Result<i64, redis::RedisError> = script
            .key(cas_hash(binding))
            .key(kv_hash(binding))
            .arg(key)
            .arg(expected)
            .arg(value)
            .arg(quota)
            .invoke(&mut con);
        let next = next.map_err(|error| {
            let msg = redis_error_text(&error);
            if msg.contains("cas mismatch") {
                ApparatusError::InvalidOperation {
                    reason: "cas mismatch".to_owned(),
                }
            } else if msg.contains("quota") {
                ApparatusError::InvalidOperation {
                    reason: "kv entry quota exceeded".to_owned(),
                }
            } else {
                tracing::warn!(error = %msg, "Redis KV put script failed");
                store_failed()
            }
        })?;
        Ok(next)
    }

    fn kv_delete(&self, binding: &BindingId, key: &str) -> Result<bool, ApparatusError> {
        check_key(key)?;
        let mut con = self.connection()?;
        let script = redis::Script::new(
            r"
local kv_hash = KEYS[1]
local cas_hash = KEYS[2]
local field = ARGV[1]
local removed = redis.call('HDEL', kv_hash, field)
redis.call('HDEL', cas_hash, field)
return removed
",
        );
        let removed: i32 = script
            .key(kv_hash(binding))
            .key(cas_hash(binding))
            .arg(key)
            .invoke(&mut con)
            .map_err(|_| store_failed())?;
        Ok(removed > 0)
    }

    fn kv_purge(&self, binding: &BindingId) {
        let _ = self.purge_namespace(binding);
    }
}

#[async_trait]
impl AsyncKvStore for RedisKvStore {
    async fn get(&self, binding: &BindingId, key: &str) -> Result<Option<Vec<u8>>, ApparatusError> {
        let store = self.clone();
        let binding = binding.clone();
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || KvStore::kv_get(&store, &binding, &key))
            .await
            .map_err(|_| store_failed())?
    }

    async fn put(
        &self,
        binding: &BindingId,
        key: &str,
        value: &[u8],
        expected_cas: Option<i64>,
    ) -> Result<i64, ApparatusError> {
        let store = self.clone();
        let binding = binding.clone();
        let key = key.to_owned();
        let value = value.to_vec();
        tokio::task::spawn_blocking(move || {
            KvStore::kv_put(&store, &binding, &key, &value, expected_cas)
        })
        .await
        .map_err(|_| store_failed())?
    }

    async fn delete(&self, binding: &BindingId, key: &str) -> Result<bool, ApparatusError> {
        let store = self.clone();
        let binding = binding.clone();
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || KvStore::kv_delete(&store, &binding, &key))
            .await
            .map_err(|_| store_failed())?
    }

    async fn purge(&self, binding: &BindingId) -> Result<(), ApparatusError> {
        let store = self.clone();
        let binding = binding.clone();
        tokio::task::spawn_blocking(move || store.purge_namespace(&binding))
            .await
            .map_err(|_| store_failed())?
    }
}

#[cfg(test)]
mod tls_tests {
    use super::RedisKvStore;

    #[test]
    fn tls_requires_a_readable_nonempty_certificate_bundle() {
        let dir = tempfile::tempdir().expect("test directory");
        let ca = dir.path().join("ca.pem");
        assert!(RedisKvStore::connect_tls("rediss://localhost:6379", &ca).is_err());
        for contents in [
            "",
            "not a certificate",
            "-----BEGIN CERTIFICATE-----\n!\n-----END CERTIFICATE-----",
        ] {
            std::fs::write(&ca, contents).expect("CA test file");
            assert!(RedisKvStore::connect_tls("rediss://localhost:6379", &ca).is_err());
        }
    }

    #[test]
    fn tls_refuses_plaintext_and_insecure_urls() {
        let dir = tempfile::tempdir().expect("test directory");
        let ca = dir.path().join("ca.pem");
        let cert =
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("test certificate");
        std::fs::write(&ca, cert.cert.pem()).expect("valid CA control");
        for url in [
            "redis://localhost:6379",
            "rediss://localhost:6379/#insecure",
        ] {
            assert!(RedisKvStore::connect_tls(url, &ca).is_err());
        }
        assert!(RedisKvStore::connect("rediss://localhost:6379/#insecure").is_err());
    }

    #[test]
    fn tls_installs_a_standard_provider_without_prior_http_setup() {
        let dir = tempfile::tempdir().expect("test directory");
        let ca = dir.path().join("ca.pem");
        let cert =
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("test certificate");
        std::fs::write(&ca, cert.cert.pem()).expect("CA test file");
        let store = RedisKvStore::connect_tls("rediss://localhost:6379", &ca)
            .expect("valid native client parameters");
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
        assert!(matches!(
            store.client.get_connection_info().addr,
            redis::ConnectionAddr::TcpTls {
                insecure: false,
                ..
            }
        ));
        // Construction is deliberately not asserted as a successful handshake.
    }

    #[test]
    fn connect_with_auth_attaches_acl_username_and_password_for_tcp_and_tls() {
        let plain = RedisKvStore::connect_with_auth(
            "redis://127.0.0.1:6379",
            Some("svc_lazaret".into()),
            Some("acl-secret".into()),
        )
        .expect("tcp auth client");
        assert_eq!(
            plain.client.get_connection_info().redis.username.as_deref(),
            Some("svc_lazaret")
        );
        assert_eq!(
            plain.client.get_connection_info().redis.password.as_deref(),
            Some("acl-secret")
        );
        assert!(RedisKvStore::connect_with_auth("not-a-url", None, None).is_err());

        let dir = tempfile::tempdir().expect("test directory");
        let ca = dir.path().join("ca.pem");
        let cert =
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("test certificate");
        std::fs::write(&ca, cert.cert.pem()).expect("CA test file");
        let tls = RedisKvStore::connect_tls_with_auth(
            "rediss://localhost:6379",
            &ca,
            Some("svc_lazaret".into()),
            Some("acl-secret".into()),
        )
        .expect("tls auth client");
        assert_eq!(
            tls.client.get_connection_info().redis.username.as_deref(),
            Some("svc_lazaret")
        );
        assert_eq!(
            tls.client.get_connection_info().redis.password.as_deref(),
            Some("acl-secret")
        );
    }
}
