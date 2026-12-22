#![cfg(feature = "redis-wake")]

use async_trait::async_trait;
use authorization_journal::{
    wake::{
        notice_notifications, FeedSource, NotifyingProjection, WakeConfig, WakePublisher,
        WakeSubscriber,
    },
    Audience, Cursor, Delta, Entry, Error, Feed, Notice, Page, Phase, Position, Principal,
    Projection, Root, Writer,
};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use rustycog::{
    core::error::DomainError,
    permission::{
        CachedPermissionChecker, Permission, PermissionAuthority, PermissionChecker,
        PermissionProof, PermissionRequest, PermissionScope, PrincipalPolicy, ResourceRef,
        RevalidatedDecision, ScopeVersion, Subject, SubjectKind,
    },
};
use serial_test::serial;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, RwLock,
    },
    time::{Duration, Instant},
};
use tempfile::TempDir;
use testcontainers::{
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
    CopyDataSource, GenericImage, ImageExt,
};
use tokio::sync::watch;
use uuid::Uuid;

const REDIS_IMAGE: &str = "redis";
const REDIS_TAG: &str = "7.2.7-alpine";
const WAKE_USER: &str = "authz-hive";
const WAKE_PASS: &str = "wake-pass-0123456789abcdef";
const WAKE_CHANNEL: &str = "authz:v1:wake:hive";

struct RedisTlsFixture {
    _dir: TempDir,
    container: Option<testcontainers::ContainerAsync<GenericImage>>,
    config: WakeConfig,
}

async fn boot_redis_tls() -> RedisTlsFixture {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
    let dir = TempDir::new().unwrap();
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let srv_key = KeyPair::generate().unwrap();
    let srv = CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .signed_by(&srv_key, &ca, &ca_key)
        .unwrap();

    let ca_path = dir.path().join("ca.crt");
    let pass_path = dir.path().join("pass");
    std::fs::write(&ca_path, ca.pem()).unwrap();
    std::fs::write(&pass_path, format!("{WAKE_PASS}\n")).unwrap();

    let acl = format!(
        "user default off\n\
         user {WAKE_USER} on >{WAKE_PASS} resetkeys resetchannels &authz:v1:wake:* \
         -@all +hello +ping +publish +subscribe +unsubscribe\n"
    );
    let conf = "bind 0.0.0.0\nprotected-mode yes\nport 0\ntls-port 6379\n\
        tls-cert-file /tls/server.crt\ntls-key-file /tls/server.key\n\
        tls-ca-cert-file /tls/ca.crt\ntls-protocols \"TLSv1.2 TLSv1.3\"\n\
        tls-auth-clients no\naclfile /etc/redis/users.acl\n";
    let container = GenericImage::new(REDIS_IMAGE, REDIS_TAG)
        .with_exposed_port(6379.tcp())
        .with_wait_for(WaitFor::message_on_stdout(
            "Ready to accept connections tls",
        ))
        .with_copy_to("/tls/ca.crt", CopyDataSource::Data(ca.pem().into_bytes()))
        .with_copy_to(
            "/tls/server.crt",
            CopyDataSource::Data(srv.pem().into_bytes()),
        )
        .with_copy_to(
            "/tls/server.key",
            CopyDataSource::Data(srv_key.serialize_pem().into_bytes()),
        )
        .with_copy_to(
            "/etc/redis/users.acl",
            CopyDataSource::Data(acl.into_bytes()),
        )
        .with_copy_to(
            "/etc/redis/redis.conf",
            CopyDataSource::Data(conf.as_bytes().to_vec()),
        )
        .with_cmd(["redis-server", "/etc/redis/redis.conf"])
        .start()
        .await
        .expect("start redis TLS container");
    let port = container.get_host_port_ipv4(6379.tcp()).await.unwrap();
    RedisTlsFixture {
        _dir: dir,
        container: Some(container),
        config: WakeConfig {
            redis_url: format!("rediss://localhost:{port}"),
            username: WAKE_USER.into(),
            password_file: pass_path.to_string_lossy().into_owned(),
            ca_file: ca_path.to_string_lossy().into_owned(),
            channel: WAKE_CHANNEL.into(),
        },
    }
}

struct StaleOpenFga {
    calls: AtomicUsize,
    projected_allow: AtomicBool,
}

#[async_trait]
impl PermissionChecker for StaleOpenFga {
    async fn check(
        &self,
        _subject: Subject,
        _action: Permission,
        _resource: ResourceRef,
    ) -> Result<bool, DomainError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.projected_allow.load(Ordering::SeqCst))
    }
}

#[derive(Default)]
struct WriterState {
    stream: Uuid,
    notices: Vec<Notice>,
    heads: HashMap<(Uuid, Option<Principal>), (u64, u64)>,
    allowed: HashMap<(Uuid, Principal), bool>,
}

struct MockWriter {
    state: RwLock<WriterState>,
    revalidations: AtomicUsize,
}

impl MockWriter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: RwLock::new(WriterState {
                stream: Uuid::new_v4(),
                ..WriterState::default()
            }),
            revalidations: AtomicUsize::new(0),
        })
    }

    fn set_allowed(&self, org: Uuid, who: Principal, allowed: bool, project: bool) -> Position {
        let mut s = self.state.write().unwrap();
        s.allowed.insert((org, who.clone()), allowed);
        let entry = s.heads.entry((org, Some(who.clone()))).or_insert((0, 0));
        entry.0 += 1;
        let gen = entry.0;
        if project {
            entry.1 = gen;
        }
        let pos = Position {
            stream: s.stream,
            root: Root::Organization(org),
            generation: i64::try_from(gen).unwrap(),
            mutation: Uuid::new_v4(),
        };
        let cursor = i64::try_from(s.notices.len() + 1).unwrap();
        s.notices.push(Notice {
            cursor,
            position: pos,
            audience: Audience::Principal(who),
            phase: if project {
                Phase::Projected
            } else {
                Phase::Committed
            },
        });
        pos
    }
}

#[async_trait]
impl Feed for MockWriter {
    async fn heartbeat(&self) -> Result<Cursor, Error> {
        let s = self.state.read().unwrap();
        Ok(Cursor {
            stream: s.stream,
            offset: i64::try_from(s.notices.len()).unwrap(),
        })
    }

    async fn replay(&self, after: Cursor) -> Result<Page, Error> {
        let s = self.state.read().unwrap();
        let notices = s
            .notices
            .iter()
            .filter(|n| n.cursor > after.offset)
            .cloned()
            .collect();
        Ok(Page {
            through: Cursor {
                stream: s.stream,
                offset: i64::try_from(s.notices.len()).unwrap(),
            },
            notices,
        })
    }
}

#[async_trait]
impl Projection for MockWriter {
    async fn entry(&self, root: Root, generation: i64) -> Result<Entry, Error> {
        let s = self.state.read().unwrap();
        Ok(Entry {
            position: Position {
                stream: s.stream,
                root,
                generation,
                mutation: Uuid::new_v4(),
            },
            audience: Audience::All,
            events: vec![Uuid::new_v4()],
            delta: Delta::default(),
        })
    }

    async fn acknowledge(&self, position: Position) -> Result<(), Error> {
        let mut s = self.state.write().unwrap();
        let target_notice = s
            .notices
            .iter()
            .find(|n| n.position == position)
            .cloned()
            .ok_or(Error::Invalid)?;
        if let Audience::Principal(ref p) = target_notice.audience {
            let entry = s
                .heads
                .entry((position.root.id(), Some(p.clone())))
                .or_insert((0, 0));
            entry.1 = u64::try_from(position.generation).unwrap();
        }
        let cursor = i64::try_from(s.notices.len() + 1).unwrap();
        s.notices.push(Notice {
            cursor,
            position,
            audience: target_notice.audience,
            phase: Phase::Projected,
        });
        drop(s);
        Ok(())
    }

    async fn pending(&self, _after: Option<Uuid>) -> Result<Vec<Position>, Error> {
        Ok(vec![])
    }
}

#[async_trait]
impl PermissionAuthority for MockWriter {
    fn dependencies(&self, request: PermissionRequest<'_>) -> Option<Vec<ResourceRef>> {
        (request.resource.object_type == "organization").then(Vec::new)
    }

    async fn revalidate(
        &self,
        request: PermissionRequest<'_>,
        required: &[ScopeVersion],
        _connected: bool,
    ) -> Result<PermissionProof, DomainError> {
        self.revalidations.fetch_add(1, Ordering::SeqCst);
        let SubjectKind::Principal(ref pr) = request.subject.kind else {
            return Err(DomainError::permission_denied("principal required"));
        };
        let principal = Principal {
            issuer: pr.issuer.clone(),
            subject: pr.subject,
        };
        let (allowed, versions) = {
            let s = self.state.read().unwrap();
            let allowed = s
                .allowed
                .get(&(request.resource.object_id, principal))
                .copied()
                .unwrap_or(false);
            let versions = required
                .iter()
                .map(|floor| {
                    let key = match &floor.scope {
                        PermissionScope::Resource(r) => (r.object_id, None),
                        PermissionScope::Principal {
                            resource,
                            principal,
                        } => (
                            resource.object_id,
                            Some(Principal {
                                issuer: principal.issuer.clone(),
                                subject: principal.subject,
                            }),
                        ),
                        PermissionScope::LegacyPlatform { resource, .. } => {
                            (resource.object_id, None)
                        }
                    };
                    let (committed, projected) = s.heads.get(&key).copied().unwrap_or((0, 0));
                    ScopeVersion {
                        scope: floor.scope.clone(),
                        committed,
                        projected,
                    }
                })
                .collect();
            drop(s);
            (allowed, versions)
        };
        Ok(PermissionProof::new(
            request,
            RevalidatedDecision::Authoritative(allowed),
            versions,
        ))
    }
}

#[test]
fn wake_config_and_notice_translation_reject_invalid_inputs() {
    let dir = TempDir::new().unwrap();
    let bad_cfg = WakeConfig {
        redis_url: "redis://localhost:6379".into(),
        username: WAKE_USER.into(),
        password_file: dir.path().join("missing").to_string_lossy().into_owned(),
        ca_file: dir.path().join("missing").to_string_lossy().into_owned(),
        channel: WAKE_CHANNEL.into(),
    };
    assert_eq!(bad_cfg.build_client().unwrap_err(), Error::Unavailable);
    let pass = dir.path().join("p");
    std::fs::write(&pass, "secret").unwrap();
    let ca = dir.path().join("ca");
    std::fs::write(&ca, "not-a-cert").unwrap();
    let plain = WakeConfig {
        password_file: pass.to_string_lossy().into_owned(),
        ca_file: ca.to_string_lossy().into_owned(),
        ..bad_cfg
    };
    assert_eq!(plain.build_client().unwrap_err(), Error::Invalid);
    assert_eq!(
        WakeConfig {
            channel: "bad channel".into(),
            ..plain.clone()
        }
        .build_client()
        .unwrap_err(),
        Error::Invalid
    );
    assert_eq!(
        WakeConfig {
            redis_url: "rediss://localhost:6379".into(),
            ..plain
        }
        .build_client()
        .unwrap_err(),
        Error::Invalid
    );

    let policy = PrincipalPolicy::new("https://platform.example/iam", true).unwrap();
    let proj_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let notice = Notice {
        cursor: 1,
        position: Position {
            stream: Uuid::new_v4(),
            root: Root::Project(proj_id),
            generation: 1,
            mutation: Uuid::new_v4(),
        },
        audience: Audience::Account(user_id),
        phase: Phase::Committed,
    };
    let notes = notice_notifications(&notice, &policy).unwrap();
    assert_eq!(notes.len(), 3);
}

async fn wait_until_cached(
    checker: &CachedPermissionChecker,
    writer: &MockWriter,
    subject: &Subject,
    org: Uuid,
) {
    for _ in 0..50 {
        let _ = checker
            .check(
                subject.clone(),
                Permission::Read,
                ResourceRef::new("organization", org),
            )
            .await
            .unwrap();
        let before = writer.revalidations.load(Ordering::SeqCst);
        let hit = checker
            .check(
                subject.clone(),
                Permission::Read,
                ResourceRef::new("organization", org),
            )
            .await
            .unwrap();
        if hit && writer.revalidations.load(Ordering::SeqCst) == before {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("replica B must attach and serve steady-state 0-I/O hits");
}

async fn poll_denial_under_100ms(
    checker: &CachedPermissionChecker,
    subject: &Subject,
    org: Uuid,
    started: Instant,
) {
    while started.elapsed() < Duration::from_millis(250) {
        if !checker
            .check(
                subject.clone(),
                Permission::Read,
                ResourceRef::new("organization", org),
            )
            .await
            .unwrap()
        {
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_millis(100),
                "revocation took {elapsed:?}"
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("Alice must be denied on Replica B");
}

async fn assert_steady_cached_hits(
    checker: &CachedPermissionChecker,
    writer: &MockWriter,
    stale_fga: &StaleOpenFga,
    alice: &Subject,
    org_a: Uuid,
    bob: &Subject,
    org_b: Uuid,
) {
    wait_until_cached(checker, writer, alice, org_a).await;
    assert!(checker
        .check(
            bob.clone(),
            Permission::Read,
            ResourceRef::new("organization", org_b)
        )
        .await
        .unwrap());
    let steady_revals = writer.revalidations.load(Ordering::SeqCst);
    for _ in 0..5 {
        assert!(checker
            .check(
                alice.clone(),
                Permission::Read,
                ResourceRef::new("organization", org_a)
            )
            .await
            .unwrap());
        assert!(checker
            .check(
                bob.clone(),
                Permission::Read,
                ResourceRef::new("organization", org_b)
            )
            .await
            .unwrap());
    }
    assert_eq!(writer.revalidations.load(Ordering::SeqCst), steady_revals);
    assert_eq!(stale_fga.calls.load(Ordering::SeqCst), 0);
}

async fn assert_disconnect_revalidates(
    fx: &mut RedisTlsFixture,
    checker: &CachedPermissionChecker,
    writer: &MockWriter,
    alice: Subject,
    org_a: Uuid,
    bob: Subject,
    org_b: Uuid,
) {
    if let Some(container) = fx.container.take() {
        container.stop().await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(80)).await;
    let before_disc = writer.revalidations.load(Ordering::SeqCst);
    assert!(!checker
        .check(
            alice,
            Permission::Read,
            ResourceRef::new("organization", org_a)
        )
        .await
        .unwrap());
    assert!(checker
        .check(
            bob,
            Permission::Read,
            ResourceRef::new("organization", org_b)
        )
        .await
        .unwrap());
    assert!(writer.revalidations.load(Ordering::SeqCst) > before_disc);
}

#[tokio::test]
#[serial]
async fn cross_replica_revocation_under_100ms_and_fail_safe_disconnect() {
    let mut fx = boot_redis_tls().await;
    let writer = MockWriter::new();
    let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();
    let (org_a, org_b) = (Uuid::new_v4(), Uuid::new_v4());
    let alice = Principal {
        issuer: policy.platform_issuer.clone(),
        subject: Uuid::new_v4(),
    };
    let bob = Principal {
        issuer: policy.platform_issuer.clone(),
        subject: Uuid::new_v4(),
    };
    let alice_sub = Subject::from_principal(alice.checked().unwrap(), &policy).unwrap();
    let bob_sub = Subject::from_principal(bob.checked().unwrap(), &policy).unwrap();
    writer.set_allowed(org_a, alice.clone(), true, true);
    writer.set_allowed(org_b, bob.clone(), true, true);

    let stale_fga = Arc::new(StaleOpenFga {
        calls: AtomicUsize::new(0),
        projected_allow: AtomicBool::new(true),
    });
    let (checker, invalidator) = CachedPermissionChecker::with_invalidation(
        stale_fga.clone(),
        Duration::from_secs(30),
        1_000,
        writer.clone(),
    );
    let subscriber = Arc::new(
        WakeSubscriber::new(
            &fx.config,
            vec![FeedSource {
                writer: Writer::Hive,
                feed: writer.clone(),
                channel: WAKE_CHANNEL.into(),
                local_wake: None,
            }],
            policy,
            invalidator,
        )
        .unwrap()
        .with_heartbeat(Duration::from_secs(60)),
    );
    let (stop_tx, stop_rx) = watch::channel(false);
    let sub_task = tokio::spawn({
        let subscriber = subscriber.clone();
        async move { subscriber.run(stop_rx).await }
    });

    assert_steady_cached_hits(
        &checker, &writer, &stale_fga, &alice_sub, org_a, &bob_sub, org_b,
    )
    .await;

    let publisher = WakePublisher::connect(&fx.config).unwrap();
    let started = Instant::now();
    let pos = writer.set_allowed(org_a, alice, false, false);
    publisher.publish_now().await.unwrap();
    poll_denial_under_100ms(&checker, &alice_sub, org_a, started).await;

    let before_bob = writer.revalidations.load(Ordering::SeqCst);
    assert!(checker
        .check(
            bob_sub.clone(),
            Permission::Read,
            ResourceRef::new("organization", org_b)
        )
        .await
        .unwrap());
    assert_eq!(writer.revalidations.load(Ordering::SeqCst), before_bob);

    // Sentinel Sync projects the revocation to OpenFGA BEFORE acknowledging the writer.
    stale_fga.projected_allow.store(false, Ordering::SeqCst);
    NotifyingProjection::new(writer.clone(), publisher.clone())
        .acknowledge(pos)
        .await
        .unwrap();
    publisher.publish_now().await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!checker
        .check(
            alice_sub.clone(),
            Permission::Read,
            ResourceRef::new("organization", org_a)
        )
        .await
        .unwrap());

    assert_disconnect_revalidates(&mut fx, &checker, &writer, alice_sub, org_a, bob_sub, org_b)
        .await;
    let _ = stop_tx.send(true);
    let _ = sub_task.await;
}
