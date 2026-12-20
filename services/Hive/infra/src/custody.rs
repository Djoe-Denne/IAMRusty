//! Organization custody on the Hive writer. All network operations happen
//! outside transactions. Generation checks fence release and publication.
mod envelope;
mod inventory;
mod maintenance;
#[cfg(test)]
mod tests;
mod transit;
mod writer;

use async_trait::async_trait;
use envelope::{Binding, Record};
use hive_configuration::custody::TransitProfile;
use hive_domain::port::custody::{Action, Custody, Fault, Mode, Phase, Purpose, Report, Scope};
use maintenance::Change;
use rustycog::permission::PrincipalRef;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use transit::{Metadata, Registry, Transit};
use uuid::Uuid;
use writer::storage;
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
}

impl ProtectedStore {
    /// # Errors
    /// Rejects ambiguous key assignments and malformed operator configuration.
    pub fn new(db: Arc<DatabaseConnection>, profiles: &[TransitProfile]) -> Result<Self, Fault> {
        Ok(Self {
            db,
            registry: Registry::new(profiles)?,
        })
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

    async fn prepare(&self, state: &mut Current, action: Action) -> Result<Change, Fault> {
        if matches!(action, Action::Withdraw { .. }) {
            state.policy.phase = Phase::Withdrawn;
            return Ok(Change::None);
        }
        let candidate = match action {
            Action::Verify { reference, .. } => reference,
            _ => None,
        };
        let provider = self.provider(state, candidate)?;
        let meta = provider.metadata().await?;
        state.observe(&meta)?;
        if let Some(binding) = state.policy.active.as_ref() {
            meta.require(binding.version, false)?;
            binding.continuity(state.organization, provider).await?;
        }
        let version = match action {
            Action::Verify { .. } | Action::Restore { .. } => state
                .policy
                .active
                .as_ref()
                .map_or(meta.latest_version, |key| key.version),
            Action::Rotate { version, .. }
                if version == meta.latest_version && version > state.active()?.version =>
            {
                version
            }
            Action::Rotate { .. } => return Err(Fault::Conflict),
            _ => {
                return self
                    .maintenance(state.organization, action, state.active()?, provider, &meta)
                    .await
            }
        };
        meta.require(version, true)?;
        let binding = Binding::verify(state.organization, provider, version).await?;
        state.policy.active = Some(binding);
        state.policy.phase = Phase::Ready;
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
        if !matches!(
            error,
            Fault::Ineligible
                | Fault::Refused
                | Fault::Integrity
                | Fault::Lost
                | Fault::Unavailable
        ) {
            return Ok(());
        }
        let tx = self.fence(state, None).await?;
        state.refused(error);
        state
            .persist(&tx, None, operation, error.label(), false)
            .await?;
        tx.commit().await.map_err(storage)
    }

    async fn write(&self, state: &mut Current, scope: Scope, clear: &[u8]) -> Result<Uuid, Fault> {
        let (provider, meta) = self.data_provider(state).await?;
        let key = state.active()?;
        meta.require(key.version, true)?;
        key.continuity(scope.organization, provider).await?;
        let record = Record::seal(scope, clear, provider, key).await?;
        let id = record.id;
        let tx = self.fence(state, None).await?;
        record.insert(&tx).await?;
        tx.commit().await.map_err(storage)?;
        Ok(id)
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
    fn active(&self) -> Result<&Binding, Fault> {
        if self.policy.phase != Phase::Ready {
            return Err(Fault::Denied);
        }
        self.policy.active.as_ref().ok_or(Fault::Integrity)
    }

    const fn observe(&mut self, metadata: &Metadata) -> Result<(), Fault> {
        if self.policy.minimum_available > metadata.min_available_version {
            return Err(Fault::Integrity);
        }
        self.policy.minimum_available = metadata.min_available_version;
        Ok(())
    }

    fn refused(&mut self, error: Fault) {
        if let Some(key) = &self.policy.active {
            if key.version < self.policy.minimum_available {
                self.policy.phase = Phase::Lost;
            } else if error != Fault::Lost && self.policy.phase != Phase::Withdrawn {
                self.policy.phase = Phase::Unavailable;
            }
        }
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
        action.admit(state.policy.phase, state.generation)?;
        let result = self.prepare(&mut state, action).await;
        let tx = self.fence(&state, Some(actor)).await?;
        let (outcome, verified) = match result {
            Ok(change) => {
                change.commit(&tx, org).await?;
                let tested = matches!(
                    action,
                    Action::Verify { .. } | Action::Restore { .. } | Action::Rotate { .. }
                );
                ("passed", tested)
            }
            Err(error) => {
                // A failed alternative selection never displaces a working key.
                let alternative = matches!(action,Action::Verify {reference:Some(id),..}
                    if state.policy.active.as_ref().is_some_and(|key| key.reference != id));
                if !alternative && !matches!(error, Fault::Conflict | Fault::Limit | Fault::Storage)
                {
                    state.refused(error);
                }
                (error.label(), false)
            }
        };
        state
            .persist(&tx, Some(actor), action.label(), outcome, verified)
            .await?;
        tx.commit().await.map_err(storage)?;
        state.generation = state.generation.checked_add(1).ok_or(Fault::Storage)?;
        self.report(&state, actor).await
    }

    async fn store(&self, scope: Scope, clear: &[u8]) -> Result<Uuid, Fault> {
        if !scope.valid() || scope.purpose == Purpose::BackupManifest {
            return Err(Fault::Denied);
        }
        let mut state = self.current(scope.organization).await?;
        state.active()?;
        let result = self.write(&mut state, scope, clear).await;
        if let Err(error) = result {
            self.fail_use(&mut state, "write", error).await?;
        }
        result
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
}
