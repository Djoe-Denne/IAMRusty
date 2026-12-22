use super::{
    schedule, translate, CheckedWriter, Entry, Grant, JournalLedger, Level, Ordered, Position,
    PrincipalPolicy, Projection, Result, Root, Schedule, Step, TupleDelta, Uuid, Writer,
};
use async_trait::async_trait;
use authorization_journal::{Audience, Delta, Error, Principal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Mutex;

struct WriterReplica {
    entries: Vec<Entry>,
    receipts: Mutex<Vec<Position>>,
    lose_first_reply: AtomicBool,
}

#[async_trait]
impl Projection for WriterReplica {
    async fn pending(&self, _: Option<Uuid>) -> Result<Vec<Position>, Error> {
        let done = self.receipts.lock().await.len();
        Ok(self
            .entries
            .get(done)
            .map(|e| e.position)
            .into_iter()
            .collect())
    }

    async fn entry(&self, root: Root, generation: i64) -> Result<Entry, Error> {
        self.entries
            .iter()
            .find(|e| e.position.root == root && e.position.generation == generation)
            .cloned()
            .ok_or(Error::Gap)
    }

    async fn acknowledge(&self, position: Position) -> Result<(), Error> {
        {
            let mut receipts = self.receipts.lock().await;
            if !receipts.contains(&position) {
                if position.generation != i64::try_from(receipts.len()).unwrap() + 1 {
                    return Err(Error::Gap);
                }
                receipts.push(position);
            }
        }
        if self.lose_first_reply.swap(false, Ordering::SeqCst) {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
}

#[derive(Default)]
struct Ledger(Mutex<Vec<(Position, bool)>>);

#[async_trait]
impl JournalLedger for Ledger {
    async fn settle(
        &self,
        position: Position,
        delta: &TupleDelta,
        sink: &dyn CheckedWriter,
    ) -> Result<Step> {
        let mut log = self.0.lock().await;
        let last = log.last().map(|(p, sent)| (p.generation, *sent));
        match schedule(last, position.generation)? {
            Schedule::Replay(n) => return Ok(Step::Replay(n)),
            Schedule::Duplicate => anyhow::ensure!(log.iter().any(|(p, _)| p == &position)),
            Schedule::Apply => {
                sink.apply(delta).await?;
                log.push((position, false));
            }
        }
        drop(log);
        Ok(Step::Acknowledge)
    }

    async fn sent(&self, position: Position) -> Result<()> {
        let mut log = self.0.lock().await;
        let receipt = log.iter_mut().find(|(p, _)| p == &position).unwrap();
        receipt.1 = true;
        drop(log);
        Ok(())
    }
}

#[derive(Default)]
struct Effects {
    calls: Mutex<Vec<TupleDelta>>,
    fail: AtomicBool,
}

#[async_trait]
impl CheckedWriter for Effects {
    async fn apply(&self, delta: &TupleDelta) -> Result<()> {
        self.calls.lock().await.push(delta.clone());
        anyhow::ensure!(!self.fail.load(Ordering::SeqCst), "unconfirmed effect");
        Ok(())
    }
}

fn fixture() -> (Arc<WriterReplica>, Arc<Ledger>, Arc<Effects>, Ordered) {
    let position = Position {
        root: Root::Organization(Uuid::new_v4()),
        stream: Uuid::new_v4(),
        mutation: Uuid::new_v4(),
        generation: 1,
    };
    let principal = Principal {
        issuer: "https://org.example/iam".into(),
        subject: Uuid::new_v4(),
    };
    let grants = vec![
        Grant::Organization {
            principal: principal.clone(),
            level: Level::Admin,
        },
        Grant::Organization {
            principal: principal.clone(),
            level: Level::Read,
        },
    ];
    let first = Entry {
        position,
        audience: Audience::Principal(principal),
        events: vec![Uuid::new_v4(), Uuid::new_v4()],
        delta: Delta {
            added: grants.clone(),
            removed: vec![],
        },
    };
    let second = Entry {
        position: Position {
            generation: 2,
            mutation: Uuid::new_v4(),
            ..position
        },
        audience: first.audience.clone(),
        events: vec![Uuid::new_v4()],
        delta: Delta {
            removed: grants,
            added: vec![],
        },
    };
    let writer = Arc::new(WriterReplica {
        entries: vec![first, second],
        receipts: Mutex::default(),
        lose_first_reply: AtomicBool::new(false),
    });
    let ledger = Arc::new(Ledger::default());
    let effects = Arc::new(Effects::default());
    let ordered = Ordered::new(
        writer.clone(),
        writer.clone(),
        ledger.clone(),
        effects.clone(),
        PrincipalPolicy::new("https://platform.example/iam", false).unwrap(),
    );
    (writer, ledger, effects, ordered)
}

#[tokio::test]
async fn later_delivery_replays_the_gap_and_delayed_grants_cannot_reappear() {
    let (writer, _, effects, worker) = fixture();
    let first = &writer.entries[0];
    let second = &writer.entries[1];
    worker
        .deliver(second.position, second.events[0])
        .await
        .unwrap();
    worker
        .deliver(first.position, first.events[1])
        .await
        .unwrap();
    let calls = effects.calls.lock().await;
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].writes.len(), 2);
    assert_eq!(calls[1].deletes, calls[0].writes);
    assert!(calls[0].writes[0].user_id.starts_with("p1."));
    drop(calls);
    assert_eq!(
        *writer.receipts.lock().await,
        [first.position, second.position]
    );
}

#[tokio::test]
async fn writer_receipt_lost_after_commit_retries_only_the_acknowledgment() {
    let (writer, ledger, effects, worker) = fixture();
    let first = &writer.entries[0];
    writer.lose_first_reply.store(true, Ordering::SeqCst);
    assert!(worker
        .deliver(first.position, first.events[0])
        .await
        .is_err());
    assert_eq!(*ledger.0.lock().await, [(first.position, false)]);
    worker
        .deliver(first.position, first.events[1])
        .await
        .unwrap();
    assert_eq!(effects.calls.lock().await.len(), 1);
    assert_eq!(*ledger.0.lock().await, [(first.position, true)]);
    assert_eq!(writer.receipts.lock().await.len(), 1);
}

#[tokio::test]
async fn concurrent_siblings_produce_one_complete_projection() {
    let (writer, _, effects, worker) = fixture();
    let first = &writer.entries[0];
    let (one, two) = tokio::join!(
        worker.deliver(first.position, first.events[0]),
        worker.deliver(first.position, first.events[1])
    );
    one.unwrap();
    two.unwrap();
    assert_eq!(effects.calls.lock().await.len(), 1);
    assert_eq!(writer.receipts.lock().await.len(), 1);
}

#[tokio::test]
async fn an_unconfirmed_effect_or_unbound_delivery_cannot_advance_the_writer() {
    let (writer, ledger, effects, worker) = fixture();
    let first = &writer.entries[0];
    let foreign = Position {
        stream: Uuid::new_v4(),
        ..first.position
    };
    assert!(worker.deliver(foreign, first.events[0]).await.is_err());
    assert!(worker
        .deliver(first.position, Uuid::new_v4())
        .await
        .is_err());
    assert!(effects.calls.lock().await.is_empty());
    effects.fail.store(true, Ordering::SeqCst);
    assert!(worker
        .deliver(first.position, first.events[0])
        .await
        .is_err());
    assert!(ledger.0.lock().await.is_empty());
    assert!(writer.receipts.lock().await.is_empty());
    effects.fail.store(false, Ordering::SeqCst);
    worker
        .deliver(first.position, first.events[0])
        .await
        .unwrap();
    assert_eq!(writer.receipts.lock().await.len(), 1);
}

#[test]
fn newer_generation_waits_for_the_previous_receipt_even_after_a_restart() {
    assert_eq!(schedule(Some((3, false)), 4).unwrap(), Schedule::Replay(3));
    assert_eq!(schedule(Some((3, true)), 5).unwrap(), Schedule::Replay(4));
    assert_eq!(schedule(Some((3, true)), 4).unwrap(), Schedule::Apply);
    assert_eq!(schedule(Some((3, true)), 1).unwrap(), Schedule::Duplicate);
    assert!(schedule(None, 0).is_err());
}

#[tokio::test]
async fn committed_but_undelivered_mutations_can_be_repaired_from_the_writer() {
    let (writer, _, effects, worker) = fixture();
    worker.catch_up(Writer::Hive, None).await.unwrap();
    worker.catch_up(Writer::Hive, None).await.unwrap();
    assert_eq!(writer.receipts.lock().await.len(), 2);
    assert_eq!(effects.calls.lock().await.len(), 2);
}

#[test]
fn translate_covers_all_project_component_and_organization_grant_variants() {
    let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();
    let project = Uuid::new_v4();
    let org = Uuid::new_v4();
    let comp = Uuid::new_v4();
    let account = Uuid::new_v4();
    let entry = Entry {
        position: Position {
            stream: Uuid::new_v4(),
            root: Root::Project(project),
            generation: 1,
            mutation: Uuid::new_v4(),
        },
        audience: Audience::All,
        events: vec![Uuid::new_v4()],
        delta: Delta {
            added: vec![
                Grant::Project {
                    account,
                    level: Level::Owner,
                },
                Grant::Project {
                    account,
                    level: Level::Admin,
                },
                Grant::Component {
                    account,
                    component: Some(comp),
                    edit: true,
                },
                Grant::Component {
                    account,
                    component: Some(comp),
                    edit: false,
                },
                Grant::Component {
                    account,
                    component: None,
                    edit: true,
                },
                Grant::Component {
                    account,
                    component: None,
                    edit: false,
                },
                Grant::OrganizationParent(org),
                Grant::OrganizationViewers(org),
                Grant::ComponentParent(comp),
                Grant::Public,
            ],
            removed: vec![],
        },
    };
    let delta = translate(&entry, &policy).unwrap();
    assert_eq!(delta.writes.len(), 10);
    assert_eq!(delta.deletes, Vec::new());
    let relations: Vec<&str> = delta.writes.iter().map(|t| t.relation.as_str()).collect();
    for expected in [
        "owner",
        "admin",
        "editor",
        "viewer",
        "component_editor",
        "component_viewer",
        "organization",
        "project",
    ] {
        assert!(relations.contains(&expected), "missing relation {expected}");
    }
}
