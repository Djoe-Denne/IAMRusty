//! Scripted Hive record capability for Manifesto authorization and serialization
//! tests. This in-memory fixture provides no cryptographic evidence.
use async_trait::async_trait;
use manifesto_domain::{DomainError, ProjectCustody, ProjectScope};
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
pub struct Records {
    rows: Mutex<HashMap<Uuid, TestRecord>>,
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
        self.rows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, value);
        id
    }
}

#[async_trait]
impl ProjectCustody for Records {
    async fn store(&self, scope: ProjectScope<'_>, payload: &str) -> Result<Uuid, DomainError> {
        if self.withdrawn.load(Ordering::SeqCst) {
            return Err(unavailable());
        }
        Ok(self.insert(TestRecord {
            org: scope.organization,
            project: scope.project,
            revision: scope.revision,
            payload: payload.to_owned(),
        }))
    }
    async fn recover(&self, scope: ProjectScope<'_>, record: Uuid) -> Result<String, DomainError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.withdrawn.load(Ordering::SeqCst) {
            return Err(unavailable());
        }
        self.rows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&record)
            .filter(|value| {
                (value.org, value.project, value.revision)
                    == (scope.organization, scope.project, scope.revision)
            })
            .map(|value| value.payload.clone())
            .ok_or_else(unavailable)
    }
}
