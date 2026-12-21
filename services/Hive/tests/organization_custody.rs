//! Native TLS provider, real Hive writer, outbox, browser gateway and `OpenFGA`.
//! The hosted campaign independently exercises the Manifesto service boundary.
mod common;
#[path = "fixtures/transit.rs"]
mod transit;

use common::{browser_subject, BrowserRequest as _, Permission, ResourceRef, PLATFORM_ISSUER};
use futures::FutureExt;
use hive_domain::port::custody::{
    Action, Custody, Fault, MaterialPart, Phase, Purpose, Report, Scope,
};
use hive_infra::custody::ProtectedStore;
use reqwest::{Client, StatusCode};
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use serde_json::{json, Value};
use std::{panic::AssertUnwindSafe, sync::Arc};
use uuid::Uuid;

const PRIVATE: &[u8] = b"private-application-sentinel";

async fn create(
    base: &str,
    client: &Client,
    owner: Uuid,
    mode: &str,
    db: &DatabaseConnection,
) -> Uuid {
    let path = format!("{base}/api/organizations");
    let slug = format!("custody-{}", Uuid::new_v4());
    let mut body = json!({"name":"Public label","slug":slug,
        "protection":{"mode":mode,"intent":Uuid::new_v4()}});
    let post = |user: Uuid, value: &Value| client.post(&path).browser_as(user).json(value);
    let (a, b) = tokio::join!(post(owner, &body).send(), post(owner, &body).send());
    let first = a.unwrap();
    let second = b.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(second.status(), StatusCode::OK);
    for response in [&first, &second] {
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    let org: Value = first.json().await.unwrap();
    let id: Uuid = serde_json::from_value(org["id"].clone()).unwrap();
    assert_eq!(second.json::<Value>().await.unwrap(), org);
    assert_eq!(org["owner_user_id"], owner.to_string());
    assert_eq!(org["is_owner"], true);
    assert_eq!(org["settings"]["visibility"], "Private");
    assert_eq!(org["settings"]["protection"], mode);
    assert_eq!(
        post(Uuid::new_v4(), &body).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    body["protection"]["mode"] = json!(if mode == "dedicated" {
        "shared"
    } else {
        "dedicated"
    });
    body["slug"] = json!(format!("different-{}", Uuid::new_v4()));
    assert_eq!(
        post(owner, &body).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let row = db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
        "SELECT (SELECT count(*) FROM hive_custody WHERE organization_id=$1) AS policies,
                (SELECT count(*) FROM rustycog_outbox_events WHERE aggregate_id=$1 AND event_type='organization_created') AS events",
        [id.into()])).await.unwrap().unwrap();
    assert_eq!(row.try_get::<i64>("", "policies").unwrap(), 1);
    assert_eq!(row.try_get::<i64>("", "events").unwrap(), 1);
    id
}

fn project(organization: Uuid) -> Scope {
    Scope {
        organization,
        object: Uuid::new_v4(),
        purpose: Purpose::Project,
        revision: 0,
    }
}

async fn browser_setup(base: &str, client: &Client, owner: Uuid, scope: Scope, reference: Uuid) {
    let url = format!("{base}/api/organizations/{}/protection", scope.organization);
    let verify = |user: Uuid, generation: i64, id: Uuid| {
        client
            .post(&url)
            .browser_as(user)
            .json(&json!({"action":"verify","generation":generation,"reference":id}))
    };
    let before = client.get(&url).browser_as(owner).send().await.unwrap();
    assert_eq!(before.status(), StatusCode::OK);
    assert_eq!(before.headers()["cache-control"], "no-store");
    assert_eq!(
        before.json::<Value>().await.unwrap()["phase"],
        "setup_required"
    );
    assert_eq!(
        verify(Uuid::new_v4(), 1, reference)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let wrong = verify(owner, 1, Uuid::new_v4())
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(wrong["phase"], "setup_required");
    assert_eq!(wrong["last_outcome"], "binding_required");
    let confirmed = verify(owner, 2, reference)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(confirmed["phase"], "ready");
    assert_eq!(confirmed["version"], 1);
    assert!(confirmed["verified_at"].is_string());
    let failed = verify(owner, 3, Uuid::new_v4())
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(failed["reference"], reference.to_string());
    assert_eq!(failed["phase"], "ready");
    assert_eq!(failed["last_outcome"], "binding_required");
    assert_eq!(
        verify(owner, 3, reference).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let public = failed.to_string();
    for private in [
        "private-application-sentinel",
        "127.0.0.1",
        "vault:v",
        "token",
        "ciphertext",
        "wrapped",
        "probe",
    ] {
        assert!(!public.contains(private));
    }
}

struct TestScope {
    store: Arc<ProtectedStore>,
    actor: PrincipalRef,
    org: Uuid,
}

impl TestScope {
    async fn write(&self, scope: Scope) -> Result<Uuid, Fault> {
        if scope.purpose != Purpose::Project {
            return self.store.store(scope, PRIVATE).await;
        }
        let id = Uuid::new_v4();
        self.store
            .prepare_project(scope, &self.actor, id, PRIVATE)
            .await?;
        self.store
            .settle_project(scope, &self.actor, id, true)
            .await?;
        Ok(id)
    }

    async fn check_publication(&self, delayed: ProtectedStore) {
        let scope = project(self.org);
        let store = &self.store;
        let actor = &self.actor;
        let [cancelled, winner, loser] = std::array::from_fn(|_| Uuid::new_v4());
        assert!(matches!(
            store.store(scope, PRIVATE).await,
            Err(Fault::Denied)
        ));
        store
            .settle_project(scope, actor, cancelled, false)
            .await
            .unwrap();
        assert_eq!(
            store
                .prepare_project(scope, actor, cancelled, PRIVATE)
                .await,
            Err(Fault::Conflict)
        );
        for id in [winner, loser] {
            store
                .prepare_project(scope, actor, id, PRIVATE)
                .await
                .unwrap();
            assert!(matches!(store.recover(scope, id).await, Err(Fault::Denied)));
        }
        let report = self.run(Action::Report).await;
        assert!(report.dependencies.is_empty());
        let foreign = PrincipalRef::new("https://other.invalid/iam", actor.subject).unwrap();
        assert_eq!(
            store.settle_project(scope, &foreign, winner, true).await,
            Err(Fault::Conflict)
        );
        let changed = Scope {
            revision: 1,
            ..scope
        };
        assert_eq!(
            store.settle_project(changed, actor, winner, true).await,
            Err(Fault::Conflict)
        );
        for _ in 0..2 {
            store
                .settle_project(scope, actor, winner, true)
                .await
                .unwrap();
        }
        assert_eq!(
            store.settle_project(scope, actor, winner, false).await,
            Err(Fault::Conflict)
        );
        assert_eq!(
            store.settle_project(scope, actor, loser, true).await,
            Err(Fault::Conflict)
        );
        let snapshot = Uuid::new_v4();
        let captured = self
            .apply(|generation| Action::Backup {
                generation,
                snapshot,
            })
            .await;
        assert_eq!(captured.snapshots[0].records, 1);
        assert_eq!(captured.dependencies[0].live, 1);
        assert_eq!(captured.dependencies[0].historical, 0);
        for _ in 0..2 {
            store
                .settle_project(scope, actor, loser, false)
                .await
                .unwrap();
        }
        assert_eq!(
            store.settle_project(scope, actor, loser, true).await,
            Err(Fault::Conflict)
        );
        assert!(matches!(
            store.recover(scope, loser).await,
            Err(Fault::Denied)
        ));
        assert!(
            matches!(store.recover(scope, winner).await, Ok(data) if data.as_slice() == PRIVATE)
        );
        self.atomic_materials(scope, winner).await;
        self.delayed_append(scope, delayed).await;
    }

    async fn delayed_append(&self, parent: Scope, delayed: ProtectedStore) {
        use tokio::{sync::Notify, time::Duration};

        let parts = [Purpose::SearchIndex, Purpose::Embedding, Purpose::Message].map(|purpose| {
            MaterialPart {
                record: Uuid::new_v4(),
                purpose,
                payload: "private-application-sentinel".into(),
            }
        });
        let ready = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let delayed = delayed.hold_sealed_batch(ready.clone(), release.clone());
        // Wait for the real OpenBao round trips as well as the inner timeout.
        // If the append bypasses that deadline, the outer deadline fails this test.
        let outcome = tokio::time::timeout(Duration::from_secs(8), async {
            let (result, ()) =
                tokio::join!(delayed.append_materials(parent, &parts), ready.notified());
            result
        })
        .await;
        release.notify_one();
        assert_eq!(outcome.unwrap(), Err(Fault::Unavailable));
        let failed = self.run(Action::Report).await;
        assert_eq!(failed.phase, Phase::Unavailable);
        assert_eq!(failed.last_outcome, "provider_unavailable");
        let restored = self
            .apply(|generation| Action::Restore { generation })
            .await;
        assert_eq!(restored.phase, Phase::Ready);
        assert_eq!(restored.dependencies[0].live, 4);
        for item in &parts {
            let scope = Scope {
                purpose: item.purpose,
                ..parent
            };
            assert!(matches!(
                self.store.recover(scope, item.record).await,
                Err(Fault::Denied)
            ));
        }
        // Reusing the same record IDs also detects any late or partial commit.
        self.store.append_materials(parent, &parts).await.unwrap();
        assert_eq!(self.run(Action::Report).await.dependencies[0].live, 7);
    }

    async fn atomic_materials(&self, parent: Scope, occupied: Uuid) {
        let part = |purpose| MaterialPart {
            record: Uuid::new_v4(),
            purpose,
            payload: "private-application-sentinel".into(),
        };
        let mut parts = [
            part(Purpose::SearchIndex),
            part(Purpose::Embedding),
            part(Purpose::Message),
        ];
        let unconfirmed = Scope {
            revision: parent.revision + 1,
            ..parent
        };
        assert_eq!(
            self.store.append_materials(unconfirmed, &parts).await,
            Err(Fault::Conflict)
        );
        let message = parts[2].record;
        // Force a real final-row uniqueness failure after two successful inserts.
        parts[2].record = occupied;
        assert!(self.store.append_materials(parent, &parts).await.is_err());
        for item in &parts[..2] {
            let scope = Scope {
                purpose: item.purpose,
                ..parent
            };
            assert!(matches!(
                self.store.recover(scope, item.record).await,
                Err(Fault::Denied)
            ));
        }
        parts[2].record = message;
        self.store.append_materials(parent, &parts).await.unwrap();
        for item in &parts {
            let scope = Scope {
                purpose: item.purpose,
                ..parent
            };
            assert!(
                matches!(self.store.recover(scope, item.record).await, Ok(data) if data.as_slice() == PRIVATE)
            );
            assert!(matches!(
                self.store.recover(parent, item.record).await,
                Err(Fault::Denied)
            ));
        }
        let copy = Uuid::new_v4();
        let capture = self
            .apply(|generation| Action::Backup {
                generation,
                snapshot: copy,
            })
            .await;
        assert!(capture
            .snapshots
            .iter()
            .any(|s| s.id == copy && s.records == 4));
        let checked = self
            .apply(|generation| Action::CheckBackup {
                generation,
                snapshot: copy,
            })
            .await;
        assert!(checked
            .snapshots
            .iter()
            .any(|s| s.id == copy && s.verified_at.is_some()));
    }

    async fn independent_messages(&self) -> Scope {
        let parent = project(self.org);
        self.write(parent).await.unwrap();
        let part = |purpose| MaterialPart {
            record: Uuid::new_v4(),
            purpose,
            payload: "private-application-sentinel".into(),
        };
        let post = || {
            [
                part(Purpose::SearchIndex),
                part(Purpose::Embedding),
                part(Purpose::Message),
            ]
        };
        let before = post();
        self.store.append_materials(parent, &before).await.unwrap();
        let updated = Scope {
            revision: 1,
            ..parent
        };
        self.write(updated).await.unwrap();
        let after = post();
        self.store.append_materials(updated, &after).await.unwrap();
        for (project, message) in [(parent, &before[2]), (updated, &after[2])] {
            let scope = Scope {
                purpose: Purpose::Message,
                ..project
            };
            assert!(
                matches!(self.store.recover(scope,message.record).await, Ok(data) if data.as_slice() == PRIVATE)
            );
        }
        let report = self.run(Action::Report).await;
        // Two independent messages and their four derivatives are current.
        // Only the original project record has been superseded.
        assert_eq!(report.dependencies[0].live, 7);
        assert_eq!(report.dependencies[0].historical, 1);
        updated
    }

    async fn reserve_snapshot_space(&self) {
        let updated = self.independent_messages().await;
        let full_message = [
            Purpose::AttachmentChunk,
            Purpose::AttachmentChunk,
            Purpose::AttachmentChunk,
            Purpose::AttachmentChunk,
            Purpose::AttachmentManifest,
            Purpose::SearchIndex,
            Purpose::Embedding,
            Purpose::Message,
        ]
        .map(|purpose| MaterialPart {
            record: Uuid::new_v4(),
            purpose,
            payload: "A".repeat(1024),
        });
        self.store
            .append_materials(updated, &full_message)
            .await
            .unwrap();
        let draft = || MaterialPart {
            record: Uuid::new_v4(),
            purpose: Purpose::Draft,
            payload: "private-application-sentinel".into(),
        };
        for _ in 16..63 {
            self.store
                .append_materials(updated, &[draft()])
                .await
                .unwrap();
        }
        let next = Scope {
            revision: 2,
            ..updated
        };
        let pending = Uuid::new_v4();
        self.store
            .prepare_project(next, &self.actor, pending, PRIVATE)
            .await
            .unwrap();
        assert_eq!(
            self.store.append_materials(updated, &[draft()]).await,
            Err(Fault::Limit)
        );
        assert_eq!(
            self.store
                .prepare_project(next, &self.actor, Uuid::new_v4(), PRIVATE)
                .await,
            Err(Fault::Limit)
        );
        self.store
            .settle_project(next, &self.actor, pending, false)
            .await
            .unwrap();
        // Cancellation releases the reservation; settlement must never need a second slot.
        self.write(next).await.unwrap();
        let full = Scope {
            revision: 3,
            ..updated
        };
        assert_eq!(
            self.store
                .prepare_project(full, &self.actor, Uuid::new_v4(), PRIVATE)
                .await,
            Err(Fault::Limit)
        );
        assert_eq!(
            self.store
                .store(
                    Scope {
                        purpose: Purpose::Draft,
                        ..next
                    },
                    PRIVATE
                )
                .await,
            Err(Fault::Limit)
        );
        let snapshot = Uuid::new_v4();
        let captured = self
            .apply(|generation| Action::Backup {
                generation,
                snapshot,
            })
            .await;
        assert_eq!(captured.snapshots[0].records, 64);
        let checked = self
            .apply(|generation| Action::CheckBackup {
                generation,
                snapshot,
            })
            .await;
        assert!(checked.snapshots[0].verified_at.is_some());
    }

    async fn run(&self, action: Action) -> Report {
        self.store
            .administer(self.org, &self.actor, action)
            .await
            .unwrap()
    }

    async fn apply(&self, change: impl FnOnce(i64) -> Action) -> Report {
        let current = self.run(Action::Report).await;
        let report = self.run(change(current.generation)).await;
        assert_eq!(report.last_outcome, "passed");
        report
    }

    async fn populate(&self) -> Vec<(Scope, Uuid)> {
        let first = project(self.org);
        let mut records = Vec::new();
        for (i, purpose) in [
            Purpose::Project,
            Purpose::Message,
            Purpose::AttachmentChunk,
            Purpose::AttachmentManifest,
            Purpose::Draft,
            Purpose::History,
            Purpose::SearchIndex,
            Purpose::Embedding,
            Purpose::Prompt,
            Purpose::Generated,
            Purpose::Project,
        ]
        .into_iter()
        .enumerate()
        {
            let scope = Scope {
                purpose,
                revision: i64::try_from(i).unwrap(),
                ..first
            };
            let id = self.write(scope).await.unwrap();
            assert!(
                matches!(self.store.recover(scope, id).await, Ok(data) if data.as_slice() == PRIVATE)
            );
            records.push((scope, id));
        }
        records
    }

    async fn withdraw(&self, records: &[(Scope, Uuid)], authority: &mut transit::Authority) {
        let (scope, id) = records[0];
        let (start, wait) = tokio::sync::oneshot::channel::<()>();
        let store = self.store.clone();
        let queued = tokio::spawn(async move {
            wait.await.unwrap();
            store.recover(scope, id).await
        });
        self.apply(|generation| Action::Withdraw { generation })
            .await;
        start.send(()).unwrap();
        assert!(matches!(queued.await.unwrap(), Err(Fault::Denied)));
        for &(scope, id) in records {
            assert!(matches!(
                self.store.recover(scope, id).await,
                Err(Fault::Denied)
            ));
            assert!(matches!(self.write(scope).await, Err(Fault::Denied)));
        }
        authority.apply("refuse:enterprise");
        let state = self.run(Action::Report).await;
        let refused = self
            .run(Action::Restore {
                generation: state.generation,
            })
            .await;
        assert_eq!(refused.phase, Phase::Withdrawn);
        assert_eq!(refused.last_outcome, "provider_refused");
        authority.apply("allow:enterprise");
        assert!(self.store.recover(scope, id).await.is_err());
        self.apply(|generation| Action::Restore { generation })
            .await;
        authority.apply("refuse:enterprise");
        assert!(matches!(
            self.store.recover(scope, id).await,
            Err(Fault::Refused)
        ));
        authority.apply("allow:enterprise");
        assert_eq!(self.run(Action::Report).await.phase, Phase::Unavailable);
        assert!(self.store.recover(scope, id).await.is_err());
        self.apply(|generation| Action::Restore { generation })
            .await;
        assert!(
            matches!(self.store.recover(scope, id).await, Ok(data) if data.as_slice() == PRIVATE)
        );
    }

    async fn rotate_survivors(&self, authority: &mut transit::Authority) {
        let mut oldest = Vec::new();
        let mut surviving = Vec::new();
        for batch in [&mut oldest, &mut surviving] {
            for _ in 0..5 {
                let scope = project(self.org);
                let record = self.write(scope).await.unwrap();
                batch.push((scope, record));
            }
            if self.run(Action::Report).await.version == Some(1) {
                authority.apply("rotate:shared");
                self.apply(|generation| Action::Rotate {
                    generation,
                    version: 2,
                })
                .await;
            }
        }
        let snapshot = Uuid::new_v4();
        self.apply(|generation| Action::Backup {
            generation,
            snapshot,
        })
        .await;
        authority.apply("rotate:shared");
        self.apply(|generation| Action::Rotate {
            generation,
            version: 3,
        })
        .await;
        authority.apply("trim-first:shared");
        let first = self
            .apply(|generation| Action::Advance { generation })
            .await;
        assert_eq!(first.phase, Phase::Ready);
        assert!(first
            .dependencies
            .iter()
            .any(|d| d.version == 1 && d.destroyed && d.live == 5 && d.backups == 5));
        assert!(first
            .dependencies
            .iter()
            .any(|d| d.version == 2 && d.live == 1));
        assert!(first
            .dependencies
            .iter()
            .any(|d| d.version == 3 && d.live == 4));
        self.apply(|generation| Action::Advance { generation })
            .await;
        for remaining in [2, 0] {
            let report = self
                .apply(|generation| Action::RewrapBackup {
                    generation,
                    snapshot,
                })
                .await;
            assert_eq!(report.snapshots[0].remaining, remaining);
            assert_eq!(report.snapshots[0].lost, 5);
            assert!(report.snapshots[0].verified_at.is_none());
        }
        let current = self.run(Action::Report).await;
        let checked = self
            .run(Action::CheckBackup {
                generation: current.generation,
                snapshot,
            })
            .await;
        assert_eq!(checked.last_outcome, "version_destroyed");
        assert_eq!(checked.phase, Phase::Ready);
        assert!(checked.snapshots[0].verified_at.is_none());
        for (scope, id) in surviving {
            assert!(
                matches!(self.store.recover(scope, id).await, Ok(data) if data.as_slice() == PRIVATE)
            );
        }
        assert!(matches!(
            self.store.recover(oldest[0].0, oldest[0].1).await,
            Err(Fault::Lost)
        ));
    }

    async fn rotation(&self, records: &[(Scope, Uuid)], authority: &mut transit::Authority) {
        let before = Uuid::new_v4();
        let after = Uuid::new_v4();
        self.apply(|generation| Action::Backup {
            generation,
            snapshot: before,
        })
        .await;
        authority.apply("rotate:enterprise");
        let stale = self.run(Action::Report).await;
        let scope = project(self.org);
        let (write, change) = tokio::join!(
            self.write(scope),
            self.run(Action::Rotate {
                generation: stale.generation,
                version: 2
            })
        );
        assert_eq!(change.version, Some(2));
        assert!(write.is_ok() || matches!(write, Err(Fault::Conflict)));
        let scope = Scope {
            revision: 1,
            ..scope
        };
        let latest = self.write(scope).await.unwrap();
        let switched = self.run(Action::Report).await;
        assert!(switched
            .dependencies
            .iter()
            .any(|d| d.version == 2 && d.live > 0));
        assert!(switched
            .dependencies
            .iter()
            .any(|d| d.version == 1 && d.historical > 0 && d.backups > 0));
        self.apply(|generation| Action::Backup {
            generation,
            snapshot: after,
        })
        .await;
        for snapshot in [before, after] {
            let checked = self
                .apply(|generation| Action::CheckBackup {
                    generation,
                    snapshot,
                })
                .await;
            assert!(checked
                .snapshots
                .iter()
                .any(|s| s.id == snapshot && s.verified_at.is_some()));
        }
        self.resume_records(records).await;
        self.verify_archives(before, after, authority).await;
        assert!(
            matches!(self.store.recover(scope, latest).await, Ok(data) if data.as_slice() == PRIVATE)
        );
    }

    async fn resume_records(&self, records: &[(Scope, Uuid)]) {
        let first = self
            .apply(|generation| Action::Advance { generation })
            .await;
        assert!(first
            .dependencies
            .iter()
            .any(|d| d.version == 1 && d.live > 0));
        self.apply(|generation| Action::Withdraw { generation })
            .await;
        self.apply(|generation| Action::Restore { generation })
            .await;
        for _ in 0..3 {
            self.apply(|generation| Action::Advance { generation })
                .await;
        }
        for &(scope, id) in records {
            assert!(
                matches!(self.store.recover(scope, id).await, Ok(data) if data.as_slice() == PRIVATE)
            );
        }
        let live = self.run(Action::Report).await;
        assert!(live
            .dependencies
            .iter()
            .any(|d| d.version == 1 && d.live + d.historical == 0 && d.backups > 0));
    }

    async fn verify_archives(&self, before: Uuid, after: Uuid, authority: &mut transit::Authority) {
        for _ in 0..4 {
            self.apply(|generation| Action::RewrapBackup {
                generation,
                snapshot: after,
            })
            .await;
        }
        self.apply(|generation| Action::CheckBackup {
            generation,
            snapshot: after,
        })
        .await;
        authority.apply("trim-first:enterprise");
        let current = self.run(Action::Report).await;
        let lost = self
            .run(Action::CheckBackup {
                generation: current.generation,
                snapshot: before,
            })
            .await;
        assert_eq!(lost.last_outcome, "version_destroyed");
        assert!(lost
            .dependencies
            .iter()
            .any(|d| d.version == 1 && d.destroyed && d.backups > 0));
        self.apply(|generation| Action::CheckBackup {
            generation,
            snapshot: after,
        })
        .await;
    }
}

async fn unavailable_after_warm_read(
    test: &TestScope,
    dedicated: Uuid,
    authority: transit::Authority,
) {
    let scope = project(dedicated);
    let record = test.write(scope).await.unwrap();
    assert!(
        matches!(test.store.recover(scope, record).await, Ok(data) if data.as_slice() == PRIVATE)
    );
    let store = test.store.clone();
    let (release, queued) = tokio::sync::oneshot::channel::<()>();
    let work = tokio::spawn(async move {
        queued.await.unwrap();
        store.recover(scope, record).await
    });
    // Close only the fixture-owned in-memory provider and its credential
    // directory. The store, connection pool and previously read record stay live.
    drop(authority);
    release.send(()).unwrap();
    assert!(matches!(work.await.unwrap(), Err(Fault::Unavailable)));
    assert!(matches!(test.write(scope).await, Err(Fault::Denied)));
    let recovery = TestScope {
        store: test.store.clone(),
        actor: test.actor.clone(),
        org: dedicated,
    };
    let status = recovery.run(Action::Report).await;
    assert_eq!(status.phase, Phase::Unavailable);
    assert_eq!(status.last_outcome, "provider_unavailable");
    assert!(status.dependencies.iter().all(|entry| !entry.destroyed));
    let refused = recovery
        .run(Action::Restore {
            generation: status.generation,
        })
        .await;
    assert_eq!(refused.phase, Phase::Unavailable);
    assert_eq!(refused.last_outcome, "provider_unavailable");
}

async fn check_storage(db: &DatabaseConnection, scope: Scope) {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT count(*) AS records, count(DISTINCT nonce) AS nonces,
        count(DISTINCT wrapped) AS keys, bool_and(position($2 in ciphertext)=0) AS sealed
        FROM hive_protected_records WHERE organization_id=$1",
            [scope.organization.into(), PRIVATE.to_vec().into()],
        ))
        .await
        .unwrap()
        .unwrap();
    let count = row.try_get::<i64>("", "records").unwrap();
    assert!(count >= 11);
    assert_eq!(row.try_get::<i64>("", "nonces").unwrap(), count);
    assert_eq!(row.try_get::<i64>("", "keys").unwrap(), count);
    assert!(row.try_get::<bool>("", "sealed").unwrap());
}

#[tokio::test]
#[ignore = "native TLS OpenBao 2.6.2: ops/tests/it-native.ps1 -Suite hive -TestBinary organization_custody"]
async fn scoped_creation_current_authority_rotation_and_restore() {
    let (fixture, _, _, fga) = common::setup_direct_test_server().await.unwrap();
    let result = AssertUnwindSafe(async {
        let db = fixture.db();
        let schema = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT to_regclass('public.hive_creation_intents') IS NOT NULL
             AND to_regclass('public.hive_custody') IS NOT NULL
             AND to_regclass('public.hive_protected_records') IS NOT NULL AS ready",
        )).await.unwrap().unwrap();
        assert!(schema.try_get::<bool>("", "ready").unwrap(),
            "Hive custody schema missing: check the migration build for this worktree");
        let owner = Uuid::new_v4();
        let (initial, base, client) = common::browser_listener_for(&fixture).await.unwrap();
        let shared = create(&base, &client, owner, "shared", &db).await;
        let capacity = create(&base, &client, owner, "shared", &db).await;
        let dedicated = create(&base, &client, owner, "dedicated", &db).await;
        let org = create(&base, &client, owner, "enterprise", &db).await;
        let actor = PrincipalRef::new(PLATFORM_ISSUER, owner).unwrap();
        let mut authority = transit::Authority::start();
        let profiles = [
            authority.profile("shared", None),
            authority.profile("dedicated", Some(dedicated)),
            authority.profile("enterprise", Some(org)),
        ];
        let store = Arc::new(ProtectedStore::new(db.clone(), &profiles).unwrap());
        let organization = project(org);
        assert!(matches!(
            store.prepare_project(organization, &actor, Uuid::new_v4(), PRIVATE).await,
            Err(Fault::Denied)
        ));
        fga.allow(
            browser_subject(owner),
            Permission::Admin,
            ResourceRef::new("organization", org),
        )
        .await
        .unwrap();
        let reference = profiles[2].reference.parse().unwrap();
        let (_configured, url, client) =
            common::browser_listener_with_peers(&fixture, None, profiles.to_vec())
                .await
                .unwrap();
        browser_setup(&url, &client, owner, organization, reference).await;
        for id in [shared, dedicated, capacity] {
            let state = store
                .administer(
                    id,
                    &actor,
                    Action::Verify {
                        generation: 1,
                        reference: None,
                    },
                )
                .await
                .unwrap();
            assert_eq!(state.phase, Phase::Ready);
        }
        let test = TestScope { store, actor, org };
        TestScope { store: test.store.clone(), actor: test.actor.clone(), org: capacity }.reserve_snapshot_space().await;
        let delayed = ProtectedStore::new(db.clone(), &profiles).unwrap();
        TestScope { store: test.store.clone(), actor: test.actor.clone(), org: dedicated }.check_publication(delayed).await;
        let records = test.populate().await;
        let (scope, id) = records[0];
        assert!(test
            .store
            .recover(
                Scope {
                    organization: shared,
                    ..scope
                },
                id
            )
            .await
            .is_err());
        test.withdraw(&records, &mut authority).await;
        test.rotation(&records, &mut authority).await;
        let mixed = TestScope { store: test.store.clone(), actor: test.actor.clone(), org: shared };
        mixed.rotate_survivors(&mut authority).await;
        check_storage(&db, scope).await;
        authority.apply("refuse:enterprise");
        assert!(test.write(scope).await.is_err());
        for id in [shared, dedicated] {
            let other = project(id);
            let record = test.write(other).await.unwrap();
            assert!(matches!(test.store.recover(other, record).await, Ok(data) if data.as_slice() == PRIVATE));
        }
        unavailable_after_warm_read(&test, dedicated, authority).await;
        drop(initial);
    })
    .catch_unwind()
    .await;
    common::cleanup_test_servers(&fixture).await.unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
