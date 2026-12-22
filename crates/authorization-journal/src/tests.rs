use super::{
    Advance, Audience, Cursor, Delta, Entry, Grant, Head, Level, Notice, Page, Phase, Position,
    Principal, Root, Uuid, Writer,
};
use std::collections::BTreeSet;

fn organization(issuer: &str, level: Level) -> Grant {
    Grant::Organization {
        principal: Principal {
            issuer: issuer.to_owned(),
            subject: Uuid::from_u128(10),
        },
        level,
    }
}

fn position(root: Root, generation: i64) -> Position {
    Position {
        stream: Uuid::from_u128(11),
        root,
        generation,
        mutation: Uuid::new_v4(),
    }
}

fn entry() -> Entry {
    Entry {
        position: position(Root::Organization(Uuid::from_u128(1)), 4),
        audience: Audience::Principal(Principal {
            issuer: "https://one.example/iam".to_owned(),
            subject: Uuid::from_u128(10),
        }),
        events: vec![Uuid::from_u128(12), Uuid::from_u128(13)],
        delta: Delta::between(
            &BTreeSet::from([
                organization("https://one.example/iam", Level::Read),
                organization("https://one.example/iam", Level::Admin),
            ]),
            &BTreeSet::from([organization("https://one.example/iam", Level::Read)]),
        ),
    }
}

#[test]
fn demotion_removes_only_the_disappearing_relation() {
    let change = entry();
    assert!(change.validate().is_ok());
    assert_eq!(
        change.delta.removed,
        [organization("https://one.example/iam", Level::Admin)]
    );
    assert_eq!(change.delta.added, Vec::new());
}

#[test]
fn equal_uuid_different_issuer_cannot_be_substituted() {
    let mut change = entry();
    change.delta.removed = vec![organization("https://two.example/iam", Level::Admin)];
    assert!(change.validate().is_err());
    change.delta.removed = vec![organization("", Level::Admin)];
    assert!(change.validate().is_err());
    change.delta.removed = vec![Grant::Project {
        account: Uuid::from_u128(10),
        level: Level::Admin,
    }];
    assert!(change.validate().is_err());
}

#[test]
fn a_projection_unit_cannot_be_unbound_or_have_conflicting_effects() {
    let mut change = entry();
    change.events.clear();
    assert!(change.validate().is_err());
    change.events = vec![Uuid::from_u128(1); 2];
    assert!(change.validate().is_err());
    change.events.pop();
    change.delta.added.clone_from(&change.delta.removed);
    assert!(change.validate().is_err());
    change.delta.added.clear();
    change.position.generation = 0;
    assert!(change.validate().is_err());
}

#[test]
fn visibility_narrowing_preserves_independent_and_inherited_grants() {
    let owner = Grant::Project {
        account: Uuid::from_u128(2),
        level: Level::Owner,
    };
    let parent = Grant::OrganizationParent(Uuid::from_u128(3));
    let mut before = BTreeSet::from([owner, parent, Grant::Public]);
    let mut after = before.clone();
    after.remove(&Grant::Public);
    assert_eq!(Delta::between(&before, &after).removed, [Grant::Public]);
    before.remove(&Grant::Public);
    before.insert(Grant::OrganizationViewers(Uuid::from_u128(3)));
    let delta = Delta::between(&before, &after);
    assert_eq!(
        delta.removed,
        [Grant::OrganizationViewers(Uuid::from_u128(3))]
    );
    assert_eq!(delta.added, Vec::new());
}

#[test]
fn only_the_exact_successor_can_advance_a_contiguous_projection() {
    let head = Head {
        committed: 5,
        projected: 2,
    };
    assert_eq!(head.advance(2), Ok(Advance::Duplicate));
    assert_eq!(head.advance(1), Ok(Advance::Duplicate));
    assert_eq!(head.advance(3), Ok(Advance::Next));
    for generation in [-1, 0, 4, 5, 6] {
        assert!(head.advance(generation).is_err());
    }
    assert!(Head {
        committed: 1,
        projected: 2
    }
    .advance(1)
    .is_err());
}

#[test]
fn feed_rejects_missing_reordered_foreign_and_regressing_evidence() {
    let change = entry();
    let cursor = Cursor {
        stream: change.position.stream,
        offset: 18,
    };
    let notice = Notice {
        cursor: 19,
        position: change.position,
        audience: change.audience,
        phase: Phase::Committed,
    };
    let mut page = Page {
        through: Cursor {
            offset: 20,
            ..cursor
        },
        notices: vec![notice.clone()],
    };
    assert_eq!(page.validate(Writer::Hive, cursor).unwrap().offset, 19);
    assert!(page.validate(Writer::Manifesto, cursor).is_err());
    page.notices.push(notice);
    assert!(page.validate(Writer::Hive, cursor).is_err());
    page.notices[1].cursor = 20;
    page.notices[1].position.stream = Uuid::new_v4();
    assert!(page.validate(Writer::Hive, cursor).is_err());
    page.notices.remove(0);
    page.notices[0].position.stream = cursor.stream;
    assert!(page.validate(Writer::Hive, cursor).is_err());
    page.notices.clear();
    assert!(page.validate(Writer::Hive, cursor).is_err());
    page.through.offset = 17;
    assert!(page.validate(Writer::Hive, cursor).is_err());
}

#[cfg(feature = "redis-wake")]
mod wake_unit_tests {
    use crate::wake::{
        notice_notifications, NotifyingProjection, WakeConfig, WakePublisher, WakeSubscriber,
    };
    use crate::{Audience, Entry, Error, Notice, Phase, Position, Projection, Root};
    use async_trait::async_trait;
    use rustycog::permission::{
        CachedPermissionChecker, Permission, PermissionAuthority, PermissionChecker,
        PermissionNotification, PermissionProof, PermissionRequest, PrincipalPolicy, ResourceRef,
        RevalidatedDecision, ScopeVersion, Subject,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::Duration;
    use tokio::sync::watch;
    use uuid::Uuid;

    struct StubProjection {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl Projection for StubProjection {
        async fn entry(&self, _root: Root, _generation: i64) -> Result<Entry, Error> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(Error::Gap)
        }

        async fn acknowledge(&self, _position: Position) -> Result<(), Error> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn pending(&self, _after: Option<Uuid>) -> Result<Vec<Position>, Error> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![])
        }
    }

    struct StubChecker;

    #[async_trait]
    impl PermissionChecker for StubChecker {
        async fn check(
            &self,
            _: Subject,
            _: Permission,
            _: ResourceRef,
        ) -> Result<bool, rustycog::core::error::DomainError> {
            Ok(false)
        }
    }

    struct StubAuthority;

    #[async_trait]
    impl PermissionAuthority for StubAuthority {
        fn dependencies(&self, _: PermissionRequest<'_>) -> Option<Vec<ResourceRef>> {
            Some(vec![])
        }

        async fn revalidate(
            &self,
            req: PermissionRequest<'_>,
            _: &[ScopeVersion],
            _: bool,
        ) -> Result<PermissionProof, rustycog::core::error::DomainError> {
            Ok(PermissionProof::new(
                req,
                RevalidatedDecision::Authoritative(false),
                vec![],
            ))
        }
    }

    #[tokio::test]
    async fn local_wake_publisher_and_notifying_projection_forward_and_signal() {
        let wake = WakePublisher::local_only();
        wake.signal();
        wake.signal_and_await_local(std::time::Duration::from_millis(50))
            .await;
        wake.publish_now().await.unwrap();
        let local = wake.local_notifier();
        let default_local = crate::wake::LocalWake::default();
        assert_eq!(default_local.requested(), 0);
        let connected = local.connect();
        let drainer = tokio::spawn({
            let local = local.clone();
            async move {
                local.notified().await;
                let seq = local.requested();
                local.mark_drained(seq);
                local.mark_drained(seq);
            }
        });
        tokio::task::yield_now().await;
        wake.signal_and_await_local(std::time::Duration::from_secs(1))
            .await;
        drainer.await.unwrap();
        let before = local.requested();
        wake.signal();
        local.mark_drained(before);
        drop(connected);
        let (tx, rx) = watch::channel(false);
        let pump = tokio::spawn({
            let wake = wake.clone();
            async move { wake.run_pump(rx).await }
        });
        tx.send(true).unwrap();
        pump.await.unwrap();

        let inner = Arc::new(StubProjection {
            calls: AtomicUsize::new(0),
        });
        let notifying = NotifyingProjection::new(inner.clone(), wake);
        let pos = Position {
            stream: Uuid::new_v4(),
            root: Root::Organization(Uuid::new_v4()),
            generation: 1,
            mutation: Uuid::new_v4(),
        };
        assert!(notifying.entry(pos.root, 1).await.is_err());
        assert_eq!(notifying.pending(None).await.unwrap(), Vec::new());
        notifying.acknowledge(pos).await.unwrap();
        assert_eq!(inner.calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn notice_notifications_and_wake_config_validation_cover_edges() {
        let policy = PrincipalPolicy::new("https://platform.example/iam", true).unwrap();
        let uid = Uuid::new_v4();
        let mut notice = Notice {
            cursor: 1,
            position: Position {
                stream: Uuid::new_v4(),
                root: Root::Project(Uuid::new_v4()),
                generation: 2,
                mutation: Uuid::new_v4(),
            },
            audience: Audience::Account(uid),
            phase: Phase::Projected,
        };
        let notes = notice_notifications(&notice, &policy).unwrap();
        assert_eq!(notes.len(), 3);
        assert!(matches!(notes[0], PermissionNotification::Projected { .. }));

        notice.audience = Audience::All;
        assert_eq!(notice_notifications(&notice, &policy).unwrap().len(), 1);
        notice.audience = Audience::Account(Uuid::nil());
        assert!(notice_notifications(&notice, &policy).is_err());
        notice.audience = Audience::All;
        notice.position.generation = 0;
        assert!(notice_notifications(&notice, &policy).is_err());

        let bad_cfg = WakeConfig {
            redis_url: "redis://127.0.0.1:6379".into(),
            username: "authz-hive".into(),
            password_file: "missing".into(),
            ca_file: "missing".into(),
            channel: "authz:v1:wake:hive".into(),
        };
        assert!(WakePublisher::connect(&bad_cfg).is_err());
        let (_, invalidator) = CachedPermissionChecker::with_invalidation(
            Arc::new(StubChecker),
            Duration::from_secs(15),
            16,
            Arc::new(StubAuthority),
        );
        assert!(WakeSubscriber::new(&bad_cfg, vec![], policy, invalidator).is_err());
    }

    struct ScriptedChecker {
        epoch: Arc<std::sync::atomic::AtomicU64>,
        calls: AtomicUsize,
        steps: Vec<(Result<bool, &'static str>, bool)>,
    }

    #[async_trait]
    impl PermissionChecker for ScriptedChecker {
        async fn check(
            &self,
            _: Subject,
            _: Permission,
            _: ResourceRef,
        ) -> Result<bool, rustycog::core::error::DomainError> {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst);
            let (outcome, bump) = self.steps.get(idx).copied().unwrap_or((Ok(false), false));
            if bump {
                self.epoch.fetch_add(1, Ordering::Release);
            }
            outcome.map_err(rustycog::core::error::DomainError::internal_error)
        }
    }

    #[tokio::test]
    async fn epoch_retry_checker_retries_only_when_epoch_advances_during_denial() {
        use crate::wake::EpochRetryChecker;
        use std::sync::atomic::AtomicU64;

        let subject = Subject::new(Uuid::new_v4());
        let resource = ResourceRef::new("project", Uuid::new_v4());

        // 1. Steady-state denial does not retry.
        let epoch = Arc::new(AtomicU64::new(0));
        let inner = Arc::new(ScriptedChecker {
            epoch: epoch.clone(),
            calls: AtomicUsize::new(0),
            steps: vec![(Ok(false), false), (Ok(true), false)],
        });
        let checker = EpochRetryChecker::new(inner.clone(), epoch);
        assert!(!checker
            .check(subject.clone(), Permission::Admin, resource)
            .await
            .unwrap());
        assert_eq!(inner.calls.load(Ordering::SeqCst), 1);

        // 2. Denial racing a concurrent Projected transition retries and succeeds.
        let epoch = Arc::new(AtomicU64::new(0));
        let inner = Arc::new(ScriptedChecker {
            epoch: epoch.clone(),
            calls: AtomicUsize::new(0),
            steps: vec![(Ok(false), true), (Ok(true), false)],
        });
        let checker = EpochRetryChecker::new(inner.clone(), epoch);
        assert!(checker
            .check(subject.clone(), Permission::Admin, resource)
            .await
            .unwrap());
        assert_eq!(inner.calls.load(Ordering::SeqCst), 2);

        // 3. Denial racing a real revocation re-evaluates and remains denied.
        let epoch = Arc::new(AtomicU64::new(0));
        let inner = Arc::new(ScriptedChecker {
            epoch: epoch.clone(),
            calls: AtomicUsize::new(0),
            steps: vec![(Ok(false), true), (Ok(false), false)],
        });
        let checker = EpochRetryChecker::new(inner.clone(), epoch);
        assert!(!checker
            .check(subject.clone(), Permission::Admin, resource)
            .await
            .unwrap());
        assert_eq!(inner.calls.load(Ordering::SeqCst), 2);

        // 4. Continuous churn is strictly bounded at 3 attempts.
        let epoch = Arc::new(AtomicU64::new(0));
        let inner = Arc::new(ScriptedChecker {
            epoch: epoch.clone(),
            calls: AtomicUsize::new(0),
            steps: vec![(Ok(false), true), (Ok(false), true), (Ok(false), true)],
        });
        let checker = EpochRetryChecker::new(inner.clone(), epoch);
        assert!(!checker
            .check(subject.clone(), Permission::Admin, resource)
            .await
            .unwrap());
        assert_eq!(inner.calls.load(Ordering::SeqCst), 3);

        // 5. Errors propagate immediately without retrying.
        let epoch = Arc::new(AtomicU64::new(0));
        let inner = Arc::new(ScriptedChecker {
            epoch: epoch.clone(),
            calls: AtomicUsize::new(0),
            steps: vec![(Err("boom"), true), (Ok(true), false)],
        });
        let checker = EpochRetryChecker::new(inner.clone(), epoch);
        assert!(checker
            .check(subject, Permission::Admin, resource)
            .await
            .is_err());
        assert_eq!(inner.calls.load(Ordering::SeqCst), 1);
    }
}
