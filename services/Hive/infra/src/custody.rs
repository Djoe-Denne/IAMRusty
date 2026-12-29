//! Organization custody on the Hive writer. All network operations happen
//! outside transactions. Generation checks fence release and publication.
mod envelope;
mod inventory;
mod maintenance;
mod publication;
#[cfg(test)]
mod tests;
mod transit;
mod writer;

use async_trait::async_trait;
use envelope::{Binding, Record};
use hive_configuration::custody::TransitProfile;
use hive_domain::port::custody::{
    Action, Custody, Fault, MaterialPart, Mode, Phase, Purpose, Report, Scope,
};
use hive_domain::service::custody_policy::{ActiveKey, Policy as KeyPolicy, Work};
use maintenance::Change;
use rustycog::permission::PrincipalRef;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use std::{future::Future, sync::Arc, time::Duration};
use tenant_vault::{CustodyInvalidationEvent, DekEvictionBus, InvalidationReason};
#[cfg(feature = "test-utils")]
use tokio::sync::Notify;
use transit::{Metadata, Registry, Transit};
use uuid::Uuid;
use writer::{admit_records, storage};
use zeroize::Zeroizing;

/// State persisted in the custody table, inaccessible to organization updates.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    mode: Mode,
    phase: Phase,
    active: Option<Binding>,
    #[serde(default)]
    minimum_available: i32,
}

struct Current {
    organization: Uuid,
    generation: i64,
    policy: Policy,
}

/// One composition-root capability. No authorization or unwrapped key cache.
pub struct ProtectedStore {
    db: Arc<DatabaseConnection>,
    registry: Registry,
    eviction_bus: Arc<DekEvictionBus>,
    #[cfg(feature = "test-utils")]
    held_batch: Option<(Arc<Notify>, Arc<Notify>)>,
}

/// Bound the entire provider sequence, including the last batch. Dropping
/// the future cancels outstanding work before any publication can start.
async fn bounded_seal(
    work: impl Future<Output = Result<Vec<Record>, Fault>>,
) -> Result<Vec<Record>, Fault> {
    tokio::time::timeout(Duration::from_secs(5), work)
        .await
        .unwrap_or(Err(Fault::Unavailable))
}

impl ProtectedStore {
    /// # Errors
    /// Rejects ambiguous key assignments and malformed operator configuration.
    pub fn new(db: Arc<DatabaseConnection>, profiles: &[TransitProfile]) -> Result<Self, Fault> {
        Ok(Self {
            db,
            registry: Registry::new(profiles)?,
            eviction_bus: Arc::new(DekEvictionBus::new()),
            #[cfg(feature = "test-utils")]
            held_batch: None,
        })
    }

    /// Attach a shared [`DekEvictionBus`] so custody withdrawals, key rotations,
    /// and provider revocations evict in-process DEK caches immediately.
    #[must_use]
    pub fn with_eviction_bus(mut self, bus: Arc<DekEvictionBus>) -> Self {
        self.eviction_bus = bus;
        self
    }

    /// Access the store's [`DekEvictionBus`] for registering per-organization cache listeners.
    #[must_use]
    pub fn eviction_bus(&self) -> Arc<DekEvictionBus> {
        Arc::clone(&self.eviction_bus)
    }

    fn emit_eviction(&self, organization_id: Uuid, reason: InvalidationReason, generation: i64) {
        let custody_generation = u64::try_from(generation).unwrap_or(0);
        let evicted = self.eviction_bus.dispatch(CustodyInvalidationEvent {
            organization_id,
            reason,
            custody_generation,
        });
        tracing::info!(
            event = "custody_dek_eviction_dispatched",
            channel = tenant_vault::CUSTODY_INVALIDATION_CHANNEL,
            organization_id = %organization_id,
            reason = reason.as_wire(),
            custody_generation,
            evicted_caches = evicted,
            "Dispatched immediate DEK cache eviction after custody mutation"
        );
    }

    /// Hold delivery of a complete provider result on this test instance.
    /// Both signals are local to the fixture and carry no record data.
    #[cfg(feature = "test-utils")]
    #[must_use]
    pub fn hold_sealed_batch(mut self, ready: Arc<Notify>, release: Arc<Notify>) -> Self {
        self.held_batch = Some((ready, release));
        self
    }

    fn provider(&self, state: &Current, candidate: Option<Uuid>) -> Result<&Transit, Fault> {
        let active = state.policy.active.as_ref();
        let reference = candidate.or_else(|| active.map(|key| key.reference));
        let provider = self
            .registry
            .select(state.organization, state.policy.mode, reference)?;
        if active.is_some_and(|key| {
            key.reference != provider.reference || key.fingerprint != provider.fingerprint
        }) {
            return Err(Fault::Ineligible);
        }
        Ok(provider)
    }

    async fn prepare(&self, state: &mut Current, work: Work) -> Result<Change, Fault> {
        let candidate = match work {
            Work::Withdraw => return Ok(Change::None),
            Work::Verify { reference } => reference,
            _ => None,
        };
        let provider = self.provider(state, candidate)?;
        let meta = provider.metadata().await?;
        state.observe(&meta)?;
        if let Some(binding) = state.policy.active.as_ref() {
            meta.require(binding.version, false)?;
            binding.continuity(state.organization, provider).await?;
        }
        if !matches!(work, Work::Verify { .. } | Work::Rotate { .. }) {
            return self.maintenance(state, work, provider, &meta).await;
        }
        let version = state
            .key_policy()
            .verification_version(work, meta.latest_version)?;
        meta.require(version, true)?;
        let binding = Binding::verify(state.organization, provider, version).await?;
        state.policy.active = Some(binding);
        Ok(Change::None)
    }

    async fn data_provider(&self, state: &mut Current) -> Result<(&Transit, Metadata), Fault> {
        let provider = self.provider(state, None)?;
        let meta = provider.metadata().await?;
        state.observe(&meta)?;
        Ok((provider, meta))
    }

    async fn fail_use(
        &self,
        state: &mut Current,
        operation: &str,
        error: Fault,
    ) -> Result<(), Fault> {
        let Some(phase) = state.key_policy().failure(error) else {
            return Ok(());
        };
        let tx = self.fence(state, None).await?;
        state.policy.phase = phase;
        state
            .persist(&tx, None, operation, error.label(), false)
            .await?;
        tx.commit().await.map_err(storage)?;
        if matches!(error, Fault::Refused | Fault::Lost) {
            self.emit_eviction(
                state.organization,
                InvalidationReason::ProviderRevoked,
                state.generation.saturating_add(1),
            );
        }
        Ok(())
    }

    async fn write(
        &self,
        state: &mut Current,
        scope: Scope,
        clear: &[u8],
        id: Uuid,
        project_actor: Option<&PrincipalRef>,
    ) -> Result<(), Fault> {
        admit_records(self.db.as_ref(), scope.organization, 1).await?;
        let (provider, meta) = self.data_provider(state).await?;
        let key = state.active()?;
        meta.require(key.version, true)?;
        key.continuity(scope.organization, provider).await?;
        let record = Record::seal_record(scope, id, clear, provider, key).await?;
        let tx = self.fence(state, None).await?;
        admit_records(&tx, scope.organization, 1).await?;
        if let Some(actor) = project_actor {
            publication::reserve(&tx, scope, actor, id).await?;
        }
        record.insert(&tx).await?;
        tx.commit().await.map_err(storage)
    }

    async fn seal_materials(
        &self,
        state: &mut Current,
        project: Scope,
        parts: &[MaterialPart],
    ) -> Result<Vec<Record>, Fault> {
        let mut records = Vec::with_capacity(parts.len());
        // Keep version observations ordered. Each record still requires its
        // own provider authorization, continuity check, wrap and round trip.
        // Cancel outstanding work on the first failure; never spawn a task.
        for batch in parts.chunks(4) {
            for _ in batch {
                let (_, meta) = self.data_provider(state).await?;
                meta.require(state.active()?.version, true)?;
            }
            let provider = self.provider(state, None)?;
            let key = state.active()?;
            let sealed = futures::future::try_join_all(batch.iter().map(|part| async move {
                let scope = Scope {
                    purpose: part.purpose,
                    ..project
                };
                key.continuity(project.organization, provider).await?;
                Record::seal_record(scope, part.record, part.payload.as_bytes(), provider, key)
                    .await
            }))
            .await?;
            records.extend(sealed);
        }
        #[cfg(feature = "test-utils")]
        if let Some((ready, release)) = &self.held_batch {
            ready.notify_one();
            release.notified().await;
        }
        Ok(records)
    }

    async fn read(
        &self,
        state: &mut Current,
        record: &Record,
    ) -> Result<Zeroizing<Vec<u8>>, Fault> {
        let (provider, meta) = self.data_provider(state).await?;
        let key = state.active()?;
        if record.reference != key.reference || record.version > key.version {
            return Err(Fault::Integrity);
        }
        meta.require(record.version, false)?;
        let clear = record.open(provider).await?;
        let tx = self.fence(state, None).await?;
        tx.commit().await.map_err(storage)?;
        Ok(clear)
    }
}

impl Current {
    fn key_policy(&self) -> KeyPolicy {
        KeyPolicy {
            phase: self.policy.phase,
            key: self.policy.active.as_ref().map(|key| ActiveKey {
                reference: key.reference,
                version: key.version,
            }),
            minimum_available: self.policy.minimum_available,
        }
    }

    fn active(&self) -> Result<&Binding, Fault> {
        if self.policy.phase != Phase::Ready {
            return Err(Fault::Denied);
        }
        self.policy.active.as_ref().ok_or(Fault::Integrity)
    }

    fn observe(&mut self, metadata: &Metadata) -> Result<(), Fault> {
        self.policy.minimum_available =
            self.key_policy().observe(metadata.min_available_version)?;
        Ok(())
    }
}

const fn eviction_reason_for(work: Work, error: Option<Fault>) -> Option<InvalidationReason> {
    match (work, error) {
        (Work::Withdraw, _) => Some(InvalidationReason::Withdrawal),
        (Work::Rotate { .. }, None) => Some(InvalidationReason::KeyRotation),
        (_, Some(Fault::Refused | Fault::Lost)) => Some(InvalidationReason::ProviderRevoked),
        _ => None,
    }
}

#[async_trait]
impl Custody for ProtectedStore {
    async fn administer(
        &self,
        org: Uuid,
        actor: &PrincipalRef,
        action: Action,
    ) -> Result<Report, Fault> {
        actor.validate().map_err(|_| Fault::Denied)?;
        let mut state = self.current(org).await?;
        if action == Action::Report {
            return self.report(&state, actor).await;
        }
        self.fence(&state, Some(actor))
            .await?
            .commit()
            .await
            .map_err(storage)?;
        let work = state.key_policy().plan(action, state.generation)?;
        let result = self.prepare(&mut state, work).await;
        let result_err = result.as_ref().err().copied();
        let tx = self.fence(&state, Some(actor)).await?;
        let outcome = state.key_policy().complete(work, result_err);
        if let Ok(change) = result {
            change.commit(&tx, org).await?;
        }
        state.policy.phase = outcome.phase;
        state
            .persist(
                &tx,
                Some(actor),
                action.label(),
                outcome.reason,
                outcome.verified,
            )
            .await?;
        tx.commit().await.map_err(storage)?;
        state.generation = state.generation.checked_add(1).ok_or(Fault::Storage)?;
        if let Some(reason) = eviction_reason_for(work, result_err) {
            self.emit_eviction(org, reason, state.generation);
        }
        self.report(&state, actor).await
    }

    async fn store(&self, scope: Scope, clear: &[u8]) -> Result<Uuid, Fault> {
        if !scope.valid() || matches!(scope.purpose, Purpose::BackupManifest | Purpose::Project) {
            return Err(Fault::Denied);
        }
        let mut state = self.current(scope.organization).await?;
        state.active()?;
        let id = Uuid::new_v4();
        let result = self.write(&mut state, scope, clear, id, None).await;
        if let Err(error) = result {
            self.fail_use(&mut state, "write", error).await?;
        }
        result.map(|()| id)
    }

    async fn append_materials(&self, project: Scope, parts: &[MaterialPart]) -> Result<(), Fault> {
        if !project.valid()
            || project.purpose != Purpose::Project
            || !MaterialPart::valid_batch(parts)
        {
            return Err(Fault::Denied);
        }
        let mut state = self.current(project.organization).await?;
        state.active()?;
        admit_records(self.db.as_ref(), project.organization, parts.len()).await?;
        // Leave time for the writer fence and receipt within the peer's
        // eight-second budget. No insertion starts after a sealing timeout.
        let sealed = bounded_seal(self.seal_materials(&mut state, project, parts)).await;
        match sealed {
            Ok(records) => self.publish_materials(&state, project, records).await,
            Err(fault) => {
                self.fail_use(&mut state, "write", fault).await?;
                Err(fault)
            }
        }
    }

    async fn prepare_project(
        &self,
        scope: Scope,
        actor: &PrincipalRef,
        record: Uuid,
        clear: &[u8],
    ) -> Result<(), Fault> {
        publication::validate(scope, actor, record)?;
        let mut state = self.current(scope.organization).await?;
        state.active()?;
        let result = self
            .write(&mut state, scope, clear, record, Some(actor))
            .await;
        if let Err(error) = result {
            self.fail_use(&mut state, "write", error).await?;
        }
        result
    }

    async fn settle_project(
        &self,
        scope: Scope,
        actor: &PrincipalRef,
        record: Uuid,
        committed: bool,
    ) -> Result<(), Fault> {
        publication::validate(scope, actor, record)?;
        publication::settle(&self.db, scope, actor, record, committed).await
    }

    async fn recover(&self, scope: Scope, id: Uuid) -> Result<Zeroizing<Vec<u8>>, Fault> {
        if !scope.valid() || id.is_nil() || scope.purpose == Purpose::BackupManifest {
            return Err(Fault::Denied);
        }
        let mut state = self.current(scope.organization).await?;
        state.active()?;
        let record = self.find(scope, id).await?;
        let result = self.read(&mut state, &record).await;
        if let Err(error) = result {
            self.fail_use(&mut state, "read", error).await?;
        }
        result
    }

    async fn erase_records(
        &self,
        organization: Uuid,
        project: Uuid,
        records: &[Uuid],
    ) -> Result<usize, Fault> {
        if organization.is_nil() || project.is_nil() || records.iter().any(Uuid::is_nil) {
            return Err(Fault::Denied);
        }
        if records.is_empty() {
            return Ok(0);
        }
        let state = match self.current(organization).await {
            Ok(state) => state,
            Err(Fault::Denied) => return Ok(0),
            Err(err) => return Err(err),
        };
        let tx = self.fence(&state, None).await?;
        let erased = self.purge_project_records(&tx, project, records).await?;
        tx.commit().await.map_err(storage)?;
        if erased > 0 {
            self.emit_eviction(
                organization,
                InvalidationReason::Withdrawal,
                state.generation,
            );
        }
        Ok(erased)
    }
}
