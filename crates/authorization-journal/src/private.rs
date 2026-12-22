//! Private workload transport for writer authorization evidence.
//!
//! This module does not mount a public route. The private listener must verify
//! the TLS chain before inserting the peer certificate. A host-supplied
//! verifier maps only admitted leaves to roles.
use crate::{
    Binding, Cursor, Entry, Error, Feed, OrganizationEvidence, OrganizationProof, Page, Position,
    Projection, Question, Root, Writer,
};
use async_trait::async_trait;
use axum::{
    body::to_bytes,
    extract::{Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use reqwest::{Client, Url};
use rustycog::http::PeerClientCertificate;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{io::Read, sync::Arc, time::Duration};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

const READ: &str = "/hive/internal/authorization/v1/read";
const HIVE: &str = "/hive/internal/authorization/v1/projection";
const MANIFESTO: &str = "/manifesto/internal/authorization/v1/projection";
const MAX_REPLY: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Manifesto,
    Sentinel,
}

/// Map the verified TLS leaf to one exact existing workload identity.
/// Missing, expired, ambiguous and unrelated identities must return `None`.
pub trait PeerVerifier: Send + Sync {
    fn identify(&self, peer: &PeerClientCertificate) -> Option<Role>;
}

/// Validates a non-wildcard DNS SAN (at most 253 ASCII characters).
#[must_use]
pub fn valid_dns_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Exact single-DNS-SAN peer verifier matching short-lived (`<= 3600 s`) mTLS leaves.
#[derive(Clone, Debug)]
pub struct DnsSanPeerVerifier {
    sentinel_san: String,
    manifesto_san: Option<String>,
}

impl DnsSanPeerVerifier {
    /// Construct an exact allowlist verifier with disjoint workload identities.
    ///
    /// # Errors
    /// Rejects malformed DNS names, duplicate role identities, or reuse of a forbidden SAN.
    pub fn new(
        sentinel_san: String,
        manifesto_san: Option<String>,
        forbidden_sans: &[&str],
    ) -> Result<Self, Error> {
        let disallowed = |san: &str| {
            !valid_dns_name(san)
                || san.eq_ignore_ascii_case("envoy-mesh")
                || forbidden_sans
                    .iter()
                    .any(|other| other.eq_ignore_ascii_case(san))
        };
        if disallowed(&sentinel_san) {
            return Err(Error::Invalid);
        }
        if let Some(ref manifesto) = manifesto_san {
            if disallowed(manifesto) || manifesto.eq_ignore_ascii_case(&sentinel_san) {
                return Err(Error::Invalid);
            }
        }
        Ok(Self {
            sentinel_san,
            manifesto_san,
        })
    }

    /// Construct a peer verifier using the service's auth configuration to forbid
    /// reusing the configured mesh proxy SAN as a private authorization peer identity.
    ///
    /// # Errors
    /// Rejects malformed DNS names, duplicate role identities, or reuse of a forbidden SAN.
    pub fn for_auth_config(
        sentinel_san: String,
        manifesto_san: Option<String>,
        auth: &rustycog::config::AuthConfig,
    ) -> Result<Self, Error> {
        Self::new(
            sentinel_san,
            manifesto_san,
            &[&auth.mesh.trusted_gateway_san],
        )
    }
}

fn single_valid_dns_san(der: &[u8]) -> Option<String> {
    use x509_parser::extensions::GeneralName;

    if der.is_empty() || der.len() > 16_384 {
        return None;
    }
    let ([], leaf) = x509_parser::parse_x509_certificate(der).ok()? else {
        return None;
    };
    let san = leaf.subject_alternative_name().ok()??;
    let validity = leaf.validity();
    let lifetime = validity
        .not_after
        .timestamp()
        .saturating_sub(validity.not_before.timestamp());
    if !validity.is_valid() || !(1..=3600).contains(&lifetime) {
        return None;
    }
    match san.value.general_names.as_slice() {
        [GeneralName::DNSName(name)] if valid_dns_name(name) => Some((*name).to_owned()),
        _ => None,
    }
}

impl PeerVerifier for DnsSanPeerVerifier {
    fn identify(&self, peer: &PeerClientCertificate) -> Option<Role> {
        let san = single_valid_dns_san(&peer.der)?;
        if san.eq_ignore_ascii_case(&self.sentinel_san) {
            Some(Role::Sentinel)
        } else if self
            .manifesto_san
            .as_deref()
            .is_some_and(|expected| san.eq_ignore_ascii_case(expected))
        {
            Some(Role::Manifesto)
        } else {
            None
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T> {
    id: Uuid,
    binding: Binding,
    payload: T,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum ProjectRequest {
    Entry { root: Root, generation: i64 },
    Acknowledge(Position),
    Pending { after: Option<Uuid> },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum ProjectReply {
    Entry(Entry),
    Acknowledged(Position),
    Pending(Vec<Position>),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum ReadRequest {
    Heartbeat,
    Replay(Cursor),
    Proof(Question),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum ReadReply {
    Heartbeat(Cursor),
    Replay(Page),
    Proof(OrganizationEvidence),
}

fn admitted(request: &Request, verifier: &dyn PeerVerifier, role: Role) -> bool {
    let headers = request.headers();
    if request.uri().query().is_some()
        || headers.contains_key(header::COOKIE)
        || headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::ORIGIN)
        || headers.contains_key("x-principal-iss")
        || headers.contains_key("x-principal-sub")
        || headers.get_all(header::CONTENT_TYPE).iter().count() != 1
        || headers
            .get(header::CONTENT_TYPE)
            .is_none_or(|v| v != "application/json")
    {
        return false;
    }
    request
        .extensions()
        .get::<PeerClientCertificate>()
        .is_some_and(|cert| {
            (1..=16_384).contains(&cert.der.len()) && verifier.identify(cert) == Some(role)
        })
}

#[derive(Clone)]
struct Server {
    binding: Binding,
    verifier: Arc<dyn PeerVerifier>,
}

impl Server {
    async fn input<T: DeserializeOwned>(
        &self,
        request: Request,
        role: Role,
    ) -> Result<Envelope<T>, StatusCode> {
        if !admitted(&request, self.verifier.as_ref(), role) {
            return Err(StatusCode::FORBIDDEN);
        }
        let body =
            tokio::time::timeout(Duration::from_secs(2), to_bytes(request.into_body(), 8192))
                .await
                .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
                .map_err(|_| StatusCode::BAD_REQUEST)?;
        let message: Envelope<T> =
            serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
        if message.id.is_nil() || message.binding != self.binding {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(message)
    }

    fn reply<T: Serialize>(&self, id: Uuid, payload: T) -> Response {
        let reply = Envelope {
            id,
            binding: self.binding.clone(),
            payload,
        };
        ([(header::CACHE_CONTROL, "no-store")], Json(reply)).into_response()
    }
}

type ProjectState = (Server, Arc<dyn Projection>);
type ReadState = (Server, Arc<dyn Feed>, Arc<dyn OrganizationProof>);

async fn project(
    State((server, source)): State<ProjectState>,
    request: Request,
) -> Result<Response, StatusCode> {
    let input = server
        .input::<ProjectRequest>(request, Role::Sentinel)
        .await?;
    let reply = match input.payload {
        ProjectRequest::Entry { root, generation } => source
            .entry(root, generation)
            .await
            .map(ProjectReply::Entry),
        ProjectRequest::Acknowledge(p) => source
            .acknowledge(p)
            .await
            .map(|()| ProjectReply::Acknowledged(p)),
        ProjectRequest::Pending { after } => source.pending(after).await.map(ProjectReply::Pending),
    }
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(server.reply(input.id, reply))
}

async fn read(
    State((server, feed, proof)): State<ReadState>,
    request: Request,
) -> Result<Response, StatusCode> {
    let input = server
        .input::<ReadRequest>(request, Role::Manifesto)
        .await?;
    let reply = match input.payload {
        ReadRequest::Heartbeat => feed.heartbeat().await.map(ReadReply::Heartbeat),
        ReadRequest::Replay(cursor) => feed.replay(cursor).await.map(ReadReply::Replay),
        ReadRequest::Proof(question) => proof.prove(question).await.map(ReadReply::Proof),
    }
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(server.reply(input.id, reply))
}

/// # Errors
/// Rejects an unbound deployment. Merge only on an authenticated private listener.
pub fn hive_routes(
    binding: Binding,
    verifier: Arc<dyn PeerVerifier>,
    projection: Arc<dyn Projection>,
    feed: Arc<dyn Feed>,
    proof: Arc<dyn OrganizationProof>,
) -> Result<Router, Error> {
    binding.validate()?;
    let server = Server { binding, verifier };
    Ok(Router::new()
        .route(HIVE, post(project))
        .with_state((server.clone(), projection))
        .merge(
            Router::new()
                .route(READ, post(read))
                .with_state((server, feed, proof)),
        ))
}

/// # Errors
/// Rejects an unbound deployment. Manifesto has no peer proof reader.
pub fn manifesto_routes(
    binding: Binding,
    verifier: Arc<dyn PeerVerifier>,
    projection: Arc<dyn Projection>,
) -> Result<Router, Error> {
    binding.validate()?;
    Ok(Router::new()
        .route(MANIFESTO, post(project))
        .with_state((Server { binding, verifier }, projection)))
}

/// Paths only. Use separate client identities for the two workload roles.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub origin: String,
    pub ca_file: String,
    pub identity_file: String,
}

fn unavailable<T>(_: T) -> Error {
    Error::Unavailable
}

fn origin(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value).map_err(unavailable)?;
    if url.scheme() != "https"
        || url.domain().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Invalid);
    }
    Ok(url)
}

fn pem(path: &str) -> Result<Zeroizing<Vec<u8>>, Error> {
    let file = std::fs::File::open(path).map_err(unavailable)?;
    if !file.metadata().map_err(unavailable)?.is_file() {
        return Err(Error::Invalid);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(65_537)
        .read_to_end(&mut bytes)
        .map_err(unavailable)?;
    if bytes.is_empty() || bytes.len() > 65_536 {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

struct Remote {
    client: Client,
    url: Url,
    binding: Binding,
}

impl Remote {
    fn open(settings: &Endpoint, path: &str, binding: Binding) -> Result<Self, Error> {
        binding.validate()?;
        let mut url = origin(&settings.origin)?;
        url.set_path(path);
        let identity =
            reqwest::Identity::from_pem(&pem(&settings.identity_file)?).map_err(unavailable)?;
        let roots =
            reqwest::Certificate::from_pem_bundle(&pem(&settings.ca_file)?).map_err(unavailable)?;
        if roots.is_empty() {
            return Err(Error::Invalid);
        }
        let mut client = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .tls_built_in_root_certs(false)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(3))
            .identity(identity);
        for root in roots {
            client = client.add_root_certificate(root);
        }
        Ok(Self {
            client: client.build().map_err(unavailable)?,
            url,
            binding,
        })
    }

    async fn call<T: Serialize + Send, R: DeserializeOwned>(&self, payload: T) -> Result<R, Error> {
        let id = Uuid::new_v4();
        let body = Envelope {
            id,
            binding: self.binding.clone(),
            payload,
        };
        let mut response = self
            .client
            .post(self.url.clone())
            .json(&body)
            .send()
            .await
            .map_err(unavailable)?;
        if response.status() != StatusCode::OK {
            return Err(Error::Unavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
            if chunk.len() > MAX_REPLY - bytes.len() {
                return Err(Error::Invalid);
            }
            bytes.extend_from_slice(&chunk);
        }
        let result: Envelope<R> = serde_json::from_slice(&bytes).map_err(unavailable)?;
        if result.binding != self.binding || result.id != id {
            return Err(Error::Invalid);
        }
        Ok(result.payload)
    }
}

/// # Errors
/// Requires HTTPS with a dedicated CA and the Sentinel client identity.
pub fn projection_client(
    settings: &Endpoint,
    writer: Writer,
    binding: Binding,
) -> Result<Arc<dyn Projection>, Error> {
    let path = match writer {
        Writer::Hive => HIVE,
        Writer::Manifesto => MANIFESTO,
    };
    Ok(Arc::new(Remote::open(settings, path, binding)?))
}

/// Read-only feed and organization-proof client pair.
pub type ReaderClient = (Arc<dyn Feed>, Arc<dyn OrganizationProof>);

/// # Errors
/// Requires HTTPS with the Manifesto read-only client identity.
pub fn reader_client(settings: &Endpoint, binding: Binding) -> Result<ReaderClient, Error> {
    let remote = Arc::new(Remote::open(settings, READ, binding)?);
    Ok((remote.clone(), remote))
}

#[async_trait]
impl Projection for Remote {
    async fn entry(&self, root: Root, generation: i64) -> Result<Entry, Error> {
        match self
            .call(ProjectRequest::Entry { root, generation })
            .await?
        {
            ProjectReply::Entry(entry)
                if entry.position.root == root && entry.position.generation == generation =>
            {
                entry.validate()?;
                Ok(entry)
            }
            _ => Err(Error::Invalid),
        }
    }

    async fn acknowledge(&self, position: Position) -> Result<(), Error> {
        match self.call(ProjectRequest::Acknowledge(position)).await? {
            ProjectReply::Acknowledged(p) if p == position => Ok(()),
            _ => Err(Error::Invalid),
        }
    }

    async fn pending(&self, after: Option<Uuid>) -> Result<Vec<Position>, Error> {
        match self.call(ProjectRequest::Pending { after }).await? {
            ProjectReply::Pending(page) if page.len() <= crate::PAGE_SIZE => Ok(page),
            _ => Err(Error::Invalid),
        }
    }
}

#[async_trait]
impl Feed for Remote {
    async fn heartbeat(&self) -> Result<Cursor, Error> {
        match self.call(ReadRequest::Heartbeat).await? {
            ReadReply::Heartbeat(cursor) if !cursor.stream.is_nil() && cursor.offset >= 0 => {
                Ok(cursor)
            }
            _ => Err(Error::Invalid),
        }
    }

    async fn replay(&self, after: Cursor) -> Result<Page, Error> {
        match self.call(ReadRequest::Replay(after)).await? {
            ReadReply::Replay(page) => {
                page.validate(Writer::Hive, after)?;
                Ok(page)
            }
            _ => Err(Error::Invalid),
        }
    }
}

#[async_trait]
impl OrganizationProof for Remote {
    async fn prove(&self, question: Question) -> Result<OrganizationEvidence, Error> {
        match self.call(ReadRequest::Proof(question.clone())).await? {
            ReadReply::Proof(result) if result.question == question => Ok(result),
            _ => Err(Error::Invalid),
        }
    }
}
