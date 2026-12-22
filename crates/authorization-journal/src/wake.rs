//! Redis TLS Pub/Sub wake transport and fail-safe authorization feed subscriber.
//!
//! Redis carries opaque wake pings only; never grants, principals, or acknowledged
//! watermarks. Every replica still replays durable writer notices through [`Feed`]
//! and revalidates detached or unprojected scopes directly on the owning writer.

use crate::{
    Audience, Cursor, Entry, Error, Feed, Notice, Phase, Position, Projection, Root, Writer,
};
use async_trait::async_trait;
use futures::StreamExt;
use redis::{aio::MultiplexedConnection, AsyncConnectionConfig, Client, ConnectionInfo};
use rustycog::{
    core::error::DomainError,
    permission::{
        Permission, PermissionChecker, PermissionInvalidator, PermissionNotification,
        PermissionScope, PermissionSubscription, PrincipalPolicy, PrincipalRef, ResourceRef,
        Subject,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Read,
    num::NonZeroU64,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    sync::{watch, Mutex, Notify},
    time::{sleep, timeout},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const PUBLISH_TIMEOUT: Duration = Duration::from_millis(250);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_HEARTBEAT: Duration = Duration::from_secs(1);
const WAKE_PAYLOAD: &str = "1";
const MAX_RACE_ATTEMPTS: usize = 3;

/// TLS + ACL Redis configuration for one writer wake channel.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WakeConfig {
    pub redis_url: String,
    pub username: String,
    pub password_file: String,
    pub ca_file: String,
    pub channel: String,
}

impl WakeConfig {
    /// Validate TLS, ACL username/password material, CA bundle, and channel syntax.
    ///
    /// # Errors
    /// Rejects non-TLS URLs, embedded credentials, unreadable material, or invalid channel names.
    pub fn build_client(&self) -> Result<Client, Error> {
        if !valid_channel(&self.channel) || !valid_token(&self.username) {
            return Err(Error::Invalid);
        }
        let password = read_material(&self.password_file, 1024)?;
        let password = std::str::from_utf8(&password).map_err(|_| Error::Invalid)?;
        let password = password.strip_suffix('\n').unwrap_or(password);
        let password = password.strip_suffix('\r').unwrap_or(password);
        if !valid_token(password) {
            return Err(Error::Invalid);
        }
        let info = connection_info(&self.redis_url, &self.username, password.to_owned())?;
        let ca = read_material(&self.ca_file, 256 * 1024)?;
        validate_ca(&ca)?;
        install_crypto();
        Client::build_with_tls(
            info,
            redis::TlsCertificates {
                client_tls: None,
                root_cert: Some(ca.to_vec()),
            },
        )
        .map_err(|_| Error::Invalid)
    }
}

fn install_crypto() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
}

fn valid_channel(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_' | b'.'))
}

fn read_material(path: &str, max: u64) -> Result<Zeroizing<Vec<u8>>, Error> {
    let file = File::open(path).map_err(|_| Error::Unavailable)?;
    if !file.metadata().map_err(|_| Error::Unavailable)?.is_file() {
        return Err(Error::Invalid);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unavailable)?;
    if bytes.is_empty() || bytes.len() as u64 > max {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

fn connection_info(
    endpoint: &str,
    username: &str,
    password: String,
) -> Result<ConnectionInfo, Error> {
    use redis::{ConnectionAddr, IntoConnectionInfo, ProtocolVersion};

    let url = url::Url::parse(endpoint).map_err(|_| Error::Invalid)?;
    if !endpoint.starts_with("rediss://")
        || endpoint.contains('@')
        || endpoint
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
        || url.scheme() != "rediss"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
        || url.port() == Some(0)
    {
        return Err(Error::Invalid);
    }
    let mut info = endpoint
        .into_connection_info()
        .map_err(|_| Error::Invalid)?;
    if !matches!(
        info.addr,
        ConnectionAddr::TcpTls {
            insecure: false,
            ..
        }
    ) {
        return Err(Error::Invalid);
    }
    info.redis.protocol = ProtocolVersion::RESP3;
    info.redis.username = Some(username.to_owned());
    info.redis.password = Some(password);
    Ok(info)
}

fn validate_ca(pem: &[u8]) -> Result<(), Error> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};

    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(pem) {
        roots
            .add(cert.map_err(|_| Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
    }
    if roots.is_empty() {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// In-process wake coordinator with a bounded drain barrier.
///
/// Ensures a writer pod observes its own committed mutations before returning
/// HTTP success while never blocking when disconnected.
pub struct LocalWake {
    notify: Notify,
    requested: AtomicU64,
    connected: AtomicBool,
    drained: watch::Sender<u64>,
}

impl Default for LocalWake {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalWake {
    #[must_use]
    pub fn new() -> Self {
        let (drained, _) = watch::channel(0);
        Self {
            notify: Notify::new(),
            requested: AtomicU64::new(0),
            connected: AtomicBool::new(false),
            drained,
        }
    }

    pub(crate) fn connect(&self) -> LocalWakeGuard<'_> {
        self.connected.store(true, Ordering::Release);
        LocalWakeGuard { wake: self }
    }

    fn request(&self) -> u64 {
        let seq = self.requested.fetch_add(1, Ordering::AcqRel) + 1;
        self.notify.notify_one();
        seq
    }

    pub(crate) fn requested(&self) -> u64 {
        self.requested.load(Ordering::Acquire)
    }

    pub(crate) fn mark_drained(&self, seq: u64) {
        self.drained.send_if_modified(|current| {
            if seq > *current {
                *current = seq;
                true
            } else {
                false
            }
        });
        if self.requested() > seq {
            self.notify.notify_one();
        }
    }

    async fn await_drained(&self, target: u64, limit: Duration) {
        if !self.connected.load(Ordering::Acquire) {
            return;
        }
        let mut rx = self.drained.subscribe();
        let _ = timeout(limit, rx.wait_for(|done| *done >= target)).await;
    }

    pub(crate) async fn notified(&self) {
        self.notify.notified().await;
    }
}

pub(crate) struct LocalWakeGuard<'a> {
    wake: &'a LocalWake,
}

impl Drop for LocalWakeGuard<'_> {
    fn drop(&mut self) {
        self.wake.connected.store(false, Ordering::Release);
    }
}

/// Non-blocking post-commit wake publisher (local Notify + optional Redis Pub/Sub).
#[derive(Clone)]
pub struct WakePublisher {
    local: Arc<LocalWake>,
    remote: Option<Arc<RemotePublisher>>,
}

struct RemotePublisher {
    client: Client,
    channel: String,
    connection: Mutex<Option<Arc<MultiplexedConnection>>>,
    pending: Notify,
}

impl WakePublisher {
    /// Local-only wake (for single-process or in-process test setups).
    #[must_use]
    pub fn local_only() -> Self {
        Self {
            local: Arc::new(LocalWake::new()),
            remote: None,
        }
    }

    /// Validated Redis TLS Pub/Sub publisher paired with a local wake handle.
    ///
    /// # Errors
    /// Fails closed if TLS, CA, ACL credentials, or channel settings are invalid.
    pub fn connect(config: &WakeConfig) -> Result<Self, Error> {
        let client = config.build_client()?;
        Ok(Self {
            local: Arc::new(LocalWake::new()),
            remote: Some(Arc::new(RemotePublisher {
                client,
                channel: config.channel.clone(),
                connection: Mutex::new(None),
                pending: Notify::new(),
            })),
        })
    }

    /// Share the local wake handle with an in-process subscriber on the same pod.
    #[must_use]
    pub fn local_notifier(&self) -> Arc<LocalWake> {
        Arc::clone(&self.local)
    }

    /// Signal local subscribers immediately and queue one coalesced Redis wake ping.
    pub fn signal(&self) {
        let _ = self.local.request();
        if let Some(remote) = &self.remote {
            remote.pending.notify_one();
        }
    }

    /// Signal local + remote subscribers and wait up to `limit` for the attached
    /// local subscriber to finish draining the committed notice into its cache fence.
    /// Returns immediately when no local subscriber is attached.
    pub async fn signal_and_await_local(&self, limit: Duration) {
        let target = self.local.request();
        if let Some(remote) = &self.remote {
            remote.pending.notify_one();
        }
        self.local.await_drained(target, limit).await;
    }

    /// Publish one wake ping immediately (used by the background pump and tests).
    ///
    /// # Errors
    /// Returns [`Error::Unavailable`] if Redis cannot accept the ping within the deadline.
    pub async fn publish_now(&self) -> Result<(), Error> {
        let _ = self.local.request();
        let Some(remote) = &self.remote else {
            return Ok(());
        };
        remote.publish().await
    }

    /// Run the coalescing Redis wake pump until `shutdown` fires.
    pub async fn run_pump(&self, mut shutdown: watch::Receiver<bool>) {
        let Some(remote) = &self.remote else {
            let _ = shutdown.wait_for(|done| *done).await;
            return;
        };
        loop {
            if *shutdown.borrow() {
                return;
            }
            tokio::select! {
                () = remote.pending.notified() => {
                    let _ = remote.publish().await;
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return;
                    }
                }
            }
        }
    }
}

impl RemotePublisher {
    async fn acquire(&self) -> Result<Arc<MultiplexedConnection>, Error> {
        let mut guard = self.connection.lock().await;
        if let Some(conn) = guard.as_ref() {
            return Ok(Arc::clone(conn));
        }
        let cfg = AsyncConnectionConfig::new()
            .set_connection_timeout(PUBLISH_TIMEOUT)
            .set_response_timeout(PUBLISH_TIMEOUT);
        let conn = self
            .client
            .get_multiplexed_async_connection_with_config(&cfg)
            .await
            .map_err(|_| Error::Unavailable)?;
        let conn = Arc::new(conn);
        *guard = Some(Arc::clone(&conn));
        drop(guard);
        Ok(conn)
    }

    async fn publish(&self) -> Result<(), Error> {
        let conn = timeout(PUBLISH_TIMEOUT, self.acquire())
            .await
            .map_err(|_| Error::Unavailable)??;
        let mut handle = conn.as_ref().clone();
        let res = timeout(
            PUBLISH_TIMEOUT,
            redis::cmd("PUBLISH")
                .arg(&self.channel)
                .arg(WAKE_PAYLOAD)
                .query_async::<i64>(&mut handle),
        )
        .await;
        if matches!(res, Ok(Ok(_))) {
            return Ok(());
        }
        if let Ok(mut guard) = self.connection.try_lock() {
            if guard.as_ref().is_some_and(|c| Arc::ptr_eq(c, &conn)) {
                *guard = None;
            }
        }
        Err(Error::Unavailable)
    }
}

/// Wraps a writer [`Projection`] so every successful acknowledgment broadcasts a wake ping.
pub struct NotifyingProjection {
    inner: Arc<dyn Projection>,
    wake: WakePublisher,
}

impl NotifyingProjection {
    #[must_use]
    pub fn new(inner: Arc<dyn Projection>, wake: WakePublisher) -> Self {
        Self { inner, wake }
    }
}

#[async_trait]
impl Projection for NotifyingProjection {
    async fn entry(&self, root: Root, generation: i64) -> Result<Entry, Error> {
        self.inner.entry(root, generation).await
    }

    async fn acknowledge(&self, position: Position) -> Result<(), Error> {
        self.inner.acknowledge(position).await?;
        self.wake.signal();
        Ok(())
    }

    async fn pending(&self, after: Option<Uuid>) -> Result<Vec<Position>, Error> {
        self.inner.pending(after).await
    }
}

/// Convert one verified writer [`Notice`] into exact [`PermissionNotification`]s.
///
/// # Errors
/// Rejects zero/negative generations or invalid principal identities.
pub fn notice_notifications(
    notice: &Notice,
    policy: &PrincipalPolicy,
) -> Result<Vec<PermissionNotification>, Error> {
    let raw = u64::try_from(notice.position.generation).map_err(|_| Error::Invalid)?;
    let generation = NonZeroU64::new(raw).ok_or(Error::Invalid)?;
    let resource = match notice.position.root {
        Root::Organization(id) => ResourceRef::new("organization", id),
        Root::Project(id) => ResourceRef::new("project", id),
    };
    let scopes = audience_scopes(resource, &notice.audience, policy)?;
    Ok(scopes
        .into_iter()
        .map(|scope| match notice.phase {
            Phase::Committed => PermissionNotification::Committed { scope, generation },
            Phase::Projected => PermissionNotification::Projected { scope, generation },
        })
        .collect())
}

fn audience_scopes(
    resource: ResourceRef,
    audience: &Audience,
    policy: &PrincipalPolicy,
) -> Result<Vec<PermissionScope>, Error> {
    match audience {
        Audience::All => Ok(vec![PermissionScope::Resource(resource)]),
        Audience::Principal(principal) => Ok(vec![PermissionScope::Principal {
            resource,
            principal: principal.checked()?,
        }]),
        Audience::Account(user_id) => {
            if user_id.is_nil() {
                return Err(Error::Invalid);
            }
            let primary = PrincipalRef::new(policy.platform_issuer.clone(), *user_id)
                .map_err(|_| Error::Invalid)?;
            let mut scopes = vec![
                PermissionScope::Principal {
                    resource,
                    principal: primary,
                },
                PermissionScope::LegacyPlatform {
                    resource,
                    user_id: *user_id,
                },
            ];
            if policy.allow_historical_platform_issuer {
                let legacy = PrincipalRef::new("iamrusty", *user_id).map_err(|_| Error::Invalid)?;
                scopes.push(PermissionScope::Principal {
                    resource,
                    principal: legacy,
                });
            }
            Ok(scopes)
        }
    }
}

/// One writer feed tracked by a [`WakeSubscriber`].
#[derive(Clone)]
pub struct FeedSource {
    pub writer: Writer,
    pub feed: Arc<dyn Feed>,
    pub channel: String,
    pub local_wake: Option<Arc<LocalWake>>,
}

/// Background Redis Pub/Sub wake subscriber driving one [`PermissionInvalidator`].
///
/// Dropping the live [`PermissionSubscription`] on disconnect/lag forces fail-safe
/// authoritative writer revalidation without denying valid unrelated organizations.
pub struct WakeSubscriber {
    client: Client,
    sources: Vec<FeedSource>,
    policy: PrincipalPolicy,
    invalidator: PermissionInvalidator,
    epoch: Arc<AtomicU64>,
    heartbeat: Duration,
}

impl WakeSubscriber {
    /// Construct a validated subscriber covering one or more writer feeds.
    ///
    /// # Errors
    /// Fails closed on invalid Redis TLS/ACL settings or an empty source list.
    pub fn new(
        config: &WakeConfig,
        sources: Vec<FeedSource>,
        policy: PrincipalPolicy,
        invalidator: PermissionInvalidator,
    ) -> Result<Self, Error> {
        if sources.is_empty() || sources.iter().any(|source| !valid_channel(&source.channel)) {
            return Err(Error::Invalid);
        }
        let client = config.build_client()?;
        Ok(Self {
            client,
            sources,
            policy,
            invalidator,
            epoch: Arc::new(AtomicU64::new(0)),
            heartbeat: DEFAULT_HEARTBEAT,
        })
    }

    #[must_use]
    pub const fn with_heartbeat(mut self, interval: Duration) -> Self {
        self.heartbeat = interval;
        self
    }

    /// Wrap a fenced checker so denials racing a concurrent `Committed`,
    /// `Projected`, or reconnect transition retry against the settled state.
    #[must_use]
    pub fn wrap_checker(&self, inner: Arc<dyn PermissionChecker>) -> Arc<dyn PermissionChecker> {
        Arc::new(EpochRetryChecker::new(inner, Arc::clone(&self.epoch)))
    }

    /// Run until `shutdown` becomes `true`. Reconnects automatically on transport loss.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        let mut backoff = Duration::from_millis(50);
        while !*shutdown.borrow() {
            match self.run_session(&mut shutdown).await {
                Ok(()) => return,
                Err(established) => {
                    if established {
                        backoff = Duration::from_millis(50);
                    }
                    tokio::select! {
                        () = sleep(backoff) => {}
                        changed = shutdown.changed() => {
                            if changed.is_err() || *shutdown.borrow() {
                                return;
                            }
                        }
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(1));
                }
            }
        }
    }

    async fn run_session(&self, shutdown: &mut watch::Receiver<bool>) -> Result<(), bool> {
        let mut pubsub = timeout(CONNECT_TIMEOUT, self.client.get_async_pubsub())
            .await
            .map_err(|_| false)?
            .map_err(|_| false)?;
        for source in &self.sources {
            timeout(CONNECT_TIMEOUT, pubsub.subscribe(&source.channel))
                .await
                .map_err(|_| false)?
                .map_err(|_| false)?;
        }
        let subscription = self.invalidator.attach();
        self.epoch.fetch_add(1, Ordering::Release);
        let _epoch_guard = EpochGuard(&self.epoch);
        let mut cursors = Vec::with_capacity(self.sources.len());
        for source in &self.sources {
            cursors.push(source.feed.heartbeat().await.map_err(|_| true)?);
        }
        let initial_targets: Vec<Option<u64>> = self
            .sources
            .iter()
            .map(|s| s.local_wake.as_deref().map(LocalWake::requested))
            .collect();
        self.drain_all(&subscription, &mut cursors)
            .await
            .map_err(|_| true)?;
        let _guards: Vec<LocalWakeGuard<'_>> = self
            .sources
            .iter()
            .zip(initial_targets)
            .filter_map(|(source, target)| {
                let lw = source.local_wake.as_deref()?;
                let guard = lw.connect();
                if let Some(seq) = target {
                    lw.mark_drained(seq);
                }
                Some(guard)
            })
            .collect();
        let mut stream = pubsub.into_on_message();
        let mut tick = tokio::time::interval(self.heartbeat);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let first_local = self.sources.first().and_then(|s| s.local_wake.clone());
        let second_local = self.sources.get(1).and_then(|s| s.local_wake.clone());
        loop {
            tokio::select! {
                msg = stream.next() => {
                    let Some(msg) = msg else { return Err(true); };
                    let payload: String = msg.get_payload().map_err(|_| true)?;
                    if payload.len() > 64 {
                        return Err(true);
                    }
                    let channel = msg.get_channel_name();
                    if let Some((idx, _)) = self.sources.iter().enumerate().find(|(_, s)| s.channel == channel) {
                        self.drain_one(idx, &subscription, &mut cursors[idx]).await.map_err(|_| true)?;
                    } else {
                        self.drain_all(&subscription, &mut cursors).await.map_err(|_| true)?;
                    }
                }
                () = wait_local(first_local.as_deref()) => {
                    self.drain_for_local(first_local.as_deref(), &subscription, &mut cursors).await.map_err(|_| true)?;
                }
                () = wait_local(second_local.as_deref()) => {
                    self.drain_for_local(second_local.as_deref(), &subscription, &mut cursors).await.map_err(|_| true)?;
                }
                _ = tick.tick() => {
                    self.heartbeat_all(&subscription, &mut cursors).await.map_err(|_| true)?;
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                }
            }
        }
    }

    async fn drain_for_local(
        &self,
        local: Option<&LocalWake>,
        subscription: &PermissionSubscription,
        cursors: &mut [Cursor],
    ) -> Result<(), Error> {
        let target = local.map(LocalWake::requested);
        self.drain_all(subscription, cursors).await?;
        if let (Some(lw), Some(seq)) = (local, target) {
            lw.mark_drained(seq);
        }
        Ok(())
    }

    async fn drain_all(
        &self,
        subscription: &PermissionSubscription,
        cursors: &mut [Cursor],
    ) -> Result<(), Error> {
        for (idx, cursor) in cursors.iter_mut().enumerate() {
            self.drain_one(idx, subscription, cursor).await?;
        }
        Ok(())
    }

    async fn heartbeat_all(
        &self,
        subscription: &PermissionSubscription,
        cursors: &mut [Cursor],
    ) -> Result<(), Error> {
        for (idx, cursor) in cursors.iter_mut().enumerate() {
            let head = self.sources[idx].feed.heartbeat().await?;
            if head.stream != cursor.stream || head.offset < cursor.offset {
                return Err(Error::Gap);
            }
            if head.offset > cursor.offset {
                self.drain_one(idx, subscription, cursor).await?;
            }
        }
        Ok(())
    }

    async fn drain_one(
        &self,
        idx: usize,
        subscription: &PermissionSubscription,
        cursor: &mut Cursor,
    ) -> Result<(), Error> {
        let source = &self.sources[idx];
        loop {
            let page = source.feed.replay(*cursor).await?;
            let next = page.validate(source.writer, *cursor)?;
            for notice in &page.notices {
                for notification in notice_notifications(notice, &self.policy)? {
                    subscription.notify(notification);
                    self.epoch.fetch_add(1, Ordering::Release);
                }
            }
            *cursor = next;
            if next == page.through {
                return Ok(());
            }
        }
    }
}

async fn wait_local(notify: Option<&LocalWake>) {
    match notify {
        Some(n) => n.notified().await,
        None => std::future::pending().await,
    }
}

struct EpochGuard<'a>(&'a AtomicU64);

impl Drop for EpochGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}

/// Retries a denied check only when the attached invalidation subscriber
/// applied a state transition while the check was in flight.
///
/// True denials never retry because the transition epoch does not change.
/// Concurrent revocations remain fail-closed because the retry re-observes
/// the post-commit fence against the authoritative writer.
pub struct EpochRetryChecker {
    inner: Arc<dyn PermissionChecker>,
    epoch: Arc<AtomicU64>,
}

impl EpochRetryChecker {
    #[must_use]
    pub fn new(inner: Arc<dyn PermissionChecker>, epoch: Arc<AtomicU64>) -> Self {
        Self { inner, epoch }
    }
}

#[async_trait]
impl PermissionChecker for EpochRetryChecker {
    async fn check(
        &self,
        subject: Subject,
        action: Permission,
        resource: ResourceRef,
    ) -> Result<bool, DomainError> {
        let mut attempt = 0;
        loop {
            let before = self.epoch.load(Ordering::Acquire);
            let allowed = self.inner.check(subject.clone(), action, resource).await?;
            attempt += 1;
            if allowed
                || attempt == MAX_RACE_ATTEMPTS
                || self.epoch.load(Ordering::Acquire) == before
            {
                return Ok(allowed);
            }
        }
    }
}
