//! `OpenBao` Transit STANDARD. The application cannot read, create or rotate
//! this key. It uses only one operator-selected HTTPS origin and fixed paths.
use super::{record::validate_tag, unavailable, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use iam_configuration::password::SoftwareAuthority;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{fs::File, io::Read, path::Path, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
use transit_http::{header::HeaderValue, Client, StatusCode, Url};
use zeroize::Zeroizing;

const KEY: &str = "iam-password";
const LIMIT: usize = 16_384;

#[derive(Deserialize)]
struct Response<T> {
    data: T,
}

#[derive(Deserialize)]
struct Restrictions {
    exportable: bool,
    allow_plaintext_backup: bool,
    deletion_allowed: bool,
}

#[derive(Deserialize)]
struct Metadata {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    key_size: u32,
    #[serde(flatten)]
    restrictions: Restrictions,
    derived: bool,
    imported_key: bool,
    min_decryption_version: u32,
    min_encryption_version: u32,
    latest_version: u32,
}

impl Metadata {
    fn admits(&self, current: u32, requested: u32) -> bool {
        self.name == KEY
            && self.kind == "hmac"
            && self.key_size == 64
            && !self.restrictions.exportable
            && !self.restrictions.allow_plaintext_backup
            && !self.restrictions.deletion_allowed
            && !self.derived
            && !self.imported_key
            && requested > 0
            && requested >= self.min_decryption_version
            && requested <= current
            && current >= self.min_encryption_version
            && current == self.latest_version
    }
}

#[derive(Serialize)]
struct Mac<'a> {
    input: &'a str,
    key_version: u32,
}

#[derive(Serialize)]
struct Check<'a> {
    input: &'a str,
    hmac: &'a str,
}

#[derive(Deserialize)]
struct Tag {
    hmac: String,
}

#[derive(Deserialize)]
struct Verification {
    valid: bool,
}

pub(super) struct Transit {
    client: Client,
    origin: Url,
    credential: Arc<Path>,
    role_reads: Arc<Semaphore>,
}

fn read(path: &Path, limit: u64) -> Result<Zeroizing<Vec<u8>>> {
    if !path.is_file() {
        return Err(unavailable());
    }
    let file = File::open(path).map_err(|_| unavailable())?;
    if !file.metadata().is_ok_and(|value| value.is_file()) {
        return Err(unavailable());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err(unavailable());
    }
    Ok(bytes)
}

fn load_client(path: &Path, group: &str) -> Result<Client> {
    let bytes = read(path, 65_536)?;
    transit_transport::client(group, &bytes).ok_or_else(unavailable)
}

fn token(path: &Path) -> Result<HeaderValue> {
    let bytes = read(path, 2048)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| unavailable())?;
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    if text.len() < 24 || !text.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(unavailable());
    }
    let mut header = HeaderValue::from_str(text).map_err(|_| unavailable())?;
    header.set_sensitive(true);
    Ok(header)
}

// A caller can time out or be cancelled while the OS is still reading.
// The worker owns its permit until it has actually finished with the file.
async fn blocking_role_read(
    slots: Arc<Semaphore>,
    read_role: impl FnOnce() -> Result<HeaderValue> + Send + 'static,
) -> Result<HeaderValue> {
    let permit = slots.try_acquire_owned().map_err(|_| unavailable())?;
    let worker = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        read_role()
    });
    tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?
}

impl Transit {
    pub async fn new(config: &SoftwareAuthority) -> Result<Self> {
        let origin = Url::parse(&config.origin).map_err(|_| unavailable())?;
        if origin.scheme() != "https"
            || !origin.has_host()
            || origin.origin().ascii_serialization() != config.origin
            || !config.ca_file.is_absolute()
            || !config.token_file.is_absolute()
            || config.ca_file == config.token_file
        {
            return Err(unavailable());
        }
        let path = config.ca_file.clone();
        let group = config.tls_group.clone();
        let client = tokio::task::spawn_blocking(move || load_client(&path, &group))
            .await
            .map_err(|_| unavailable())??;
        Ok(Self {
            client,
            origin,
            credential: Arc::from(config.token_file.as_path()),
            role_reads: Arc::new(Semaphore::new(config.workers)),
        })
    }

    async fn call<T: DeserializeOwned + Send>(
        &self,
        path: &'static str,
        request: Option<&(impl Serialize + Sync)>,
    ) -> Result<T> {
        let mut endpoint = self.origin.clone();
        endpoint.set_path(path);
        let path = Arc::clone(&self.credential);
        let credential =
            blocking_role_read(Arc::clone(&self.role_reads), move || token(&path)).await?;
        let builder = match request {
            Some(body) => self.client.post(endpoint).json(body),
            None => self.client.get(endpoint),
        };
        let mut response = builder
            .header("X-Vault-Token", credential)
            .send()
            .await
            .map_err(|_| unavailable())?;
        if response.status() != StatusCode::OK {
            return Err(unavailable());
        }
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if chunk.len() > LIMIT - bytes.len() {
                return Err(unavailable());
            }
            bytes.extend_from_slice(&chunk);
        }
        let response: Response<T> = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        Ok(response.data)
    }

    pub async fn admit(&self, current: u32, requested: u32) -> Result<()> {
        let metadata: Metadata = self
            .call("/v1/transit/keys/iam-password", None::<&()>)
            .await?;
        metadata
            .admits(current, requested)
            .then_some(())
            .ok_or_else(unavailable)
    }

    pub async fn protect(&self, version: u32, bytes: &[u8]) -> Result<String> {
        let input = Zeroizing::new(STANDARD.encode(bytes));
        let body = Mac {
            input: input.as_str(),
            key_version: version,
        };
        let tag: Tag = self
            .call("/v1/transit/hmac/iam-password/sha2-512", Some(&body))
            .await?;
        validate_tag(&tag.hmac, version)?;
        Ok(tag.hmac)
    }

    pub async fn verify(&self, bytes: &[u8], tag: &str) -> Result<bool> {
        let input = Zeroizing::new(STANDARD.encode(bytes));
        let body = Check {
            input: input.as_str(),
            hmac: tag,
        };
        let proof: Verification = self
            .call("/v1/transit/verify/iam-password/sha2-512", Some(&body))
            .await?;
        Ok(proof.valid)
    }
}

#[cfg(test)]
mod tests {
    use super::{blocking_role_read, unavailable, Metadata};
    use serde_json::json;
    use std::{
        sync::{mpsc, Arc},
        time::Duration,
    };
    use tokio::sync::{oneshot, Semaphore};

    #[tokio::test]
    async fn cancellation_keeps_role_file_admission_until_the_reader_exits() {
        let slots = Arc::new(Semaphore::new(1));
        let (start, started) = oneshot::channel();
        let (release, wait) = mpsc::channel();
        let task = tokio::spawn(blocking_role_read(Arc::clone(&slots), move || {
            let _ = start.send(());
            let _ = wait.recv_timeout(Duration::from_secs(5));
            Err(unavailable())
        }));
        started.await.unwrap();
        task.abort();
        assert!(task.await.is_err_and(|e| e.is_cancelled()));
        assert_eq!(slots.available_permits(), 0);
        let (dispatch, mut dispatched) = oneshot::channel();
        let result = blocking_role_read(Arc::clone(&slots), move || {
            let _ = dispatch.send(());
            Err(unavailable())
        })
        .await;
        assert!(result.is_err());
        assert!(matches!(
            dispatched.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        release.send(()).unwrap();
        let permit = tokio::time::timeout(Duration::from_secs(2), slots.acquire())
            .await
            .unwrap()
            .unwrap();
        drop(permit);
        assert_eq!(slots.available_permits(), 1);
    }

    #[test]
    fn only_a_current_dedicated_non_exportable_mac_key_can_be_used() {
        let accepted = json!({
            "type":"hmac","key_size":64,"name":"iam-password","derived":false,
            "imported_key":false,"deletion_allowed":false,"exportable":false,
            "allow_plaintext_backup":false,"min_decryption_version":1,
            "min_encryption_version":2,"latest_version":2
        });
        let key: Metadata = serde_json::from_value(accepted.clone()).unwrap();
        assert!(key.admits(2, 1));
        assert!(key.admits(2, 2));
        assert!(!key.admits(1, 1));
        assert!(!key.admits(3, 2));
        assert!(!key.admits(2, 3));
        assert!(!key.admits(2, 0));
        for (field, invalid) in [
            ("name", json!("session-lookup")),
            ("type", json!("aes256-gcm96")),
            ("key_size", json!(32)),
            ("derived", json!(true)),
            ("imported_key", json!(true)),
            ("exportable", json!(true)),
            ("allow_plaintext_backup", json!(true)),
            ("deletion_allowed", json!(true)),
            ("min_decryption_version", json!(2)),
            ("min_encryption_version", json!(3)),
            ("latest_version", json!(3)),
        ] {
            let mut metadata = accepted.clone();
            metadata[field] = invalid;
            let key: Metadata = serde_json::from_value(metadata).unwrap();
            assert!(!key.admits(2, 1), "unexpected key admission: {field}");
        }
    }
}
