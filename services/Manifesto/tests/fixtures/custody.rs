//! Scripted Hive record capability for Manifesto authorization and serialization
//! tests. This in-memory fixture provides no cryptographic evidence.
use async_trait::async_trait;
use manifesto_domain::{DomainError, MaterialPart, MaterialPurpose, ProjectCustody, ProjectScope};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Mutex, PoisonError,
    },
};
use uuid::Uuid;

struct TestRecord {
    org: Uuid,
    project: Uuid,
    revision: i64,
    payload: String,
}

#[derive(Default)]
struct State {
    pending: HashMap<Uuid, TestRecord>,
    decisions: HashMap<Uuid, bool>,
    rows: HashMap<Uuid, TestRecord>,
    materials: HashMap<Uuid, (MaterialPurpose, TestRecord)>,
}

#[derive(Default)]
pub struct Records {
    state: Mutex<State>,
    pub barrier: Mutex<Option<std::sync::Arc<tokio::sync::Barrier>>>,
    pub lose_receipt: AtomicBool,
    pub offline: AtomicBool,
    pub withdrawn: AtomicBool,
    pub reads: AtomicUsize,
}

fn unavailable() -> DomainError {
    DomainError::internal_error("Scripted custody unavailable")
}

impl Records {
    pub fn seed(&self, org: Uuid, project: Uuid, name: &str) -> Uuid {
        self.insert(TestRecord {
            org,
            project,
            revision: 0,
            payload: serde_json::json!({"name":name,"description":null}).to_string(),
        })
    }

    fn insert(&self, value: TestRecord) -> Uuid {
        let id = Uuid::new_v4();
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .rows
            .insert(id, value);
        id
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (
            state.rows.len(),
            state.pending.len(),
            state.decisions.values().filter(|v| !**v).count(),
        )
    }
}

#[async_trait]
impl ProjectCustody for Records {
    async fn prepare(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        payload: &str,
    ) -> Result<(), DomainError> {
        if self.withdrawn.load(Ordering::SeqCst) {
            return Err(unavailable());
        }
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending
            .insert(
                record,
                TestRecord {
                    org: scope.organization,
                    project: scope.project,
                    revision: scope.revision,
                    payload: payload.to_owned(),
                },
            );
        let barrier = self
            .barrier
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(barrier) = barrier {
            barrier.wait().await;
        }
        Ok(())
    }
    async fn settle(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        committed: bool,
    ) -> Result<(), DomainError> {
        if self.offline.load(Ordering::SeqCst) {
            return Err(unavailable());
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(decision) = state.decisions.get(&record) {
            return (*decision == committed)
                .then_some(())
                .ok_or_else(unavailable);
        }
        if let Some(row) = state.pending.remove(&record) {
            if (scope.organization, scope.project, scope.revision)
                != (row.org, row.project, row.revision)
            {
                return Err(unavailable());
            }
            if committed {
                state.rows.insert(record, row);
            }
        } else if committed {
            return Err(unavailable());
        }
        state.decisions.insert(record, committed);
        drop(state);
        if self.lose_receipt.swap(false, Ordering::SeqCst) {
            return Err(unavailable());
        }
        Ok(())
    }
    async fn recover(&self, scope: ProjectScope<'_>, record: Uuid) -> Result<String, DomainError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.withdrawn.load(Ordering::SeqCst) {
            return Err(unavailable());
        }
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .rows
            .get(&record)
            .filter(|value| {
                (value.org, value.project, value.revision)
                    == (scope.organization, scope.project, scope.revision)
            })
            .map(|value| value.payload.clone())
            .ok_or_else(unavailable)
    }

    async fn append(
        &self,
        scope: ProjectScope<'_>,
        parts: &[MaterialPart<'_>],
    ) -> Result<(), DomainError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if self.withdrawn.load(Ordering::SeqCst)
            || parts
                .iter()
                .any(|part| state.materials.contains_key(&part.record))
        {
            return Err(unavailable());
        }
        for part in parts {
            state.materials.insert(
                part.record,
                (
                    part.purpose,
                    TestRecord {
                        org: scope.organization,
                        project: scope.project,
                        revision: scope.revision,
                        payload: part.payload.to_owned(),
                    },
                ),
            );
        }
        drop(state);
        Ok(())
    }

    async fn read_part(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        purpose: MaterialPurpose,
    ) -> Result<String, DomainError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.withdrawn.load(Ordering::SeqCst) {
            return Err(unavailable());
        }
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (kind, value) = state.materials.get(&record).ok_or_else(unavailable)?;
        if *kind != purpose
            || (value.org, value.project, value.revision)
                != (scope.organization, scope.project, scope.revision)
        {
            return Err(unavailable());
        }
        let payload = value.payload.clone();
        drop(state);
        Ok(payload)
    }
}
