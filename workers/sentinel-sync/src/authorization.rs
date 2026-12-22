//! The live authorization path never translates a broker-supplied grant.
//! A delivery wakes the durable, ordered projection of its writer mutation.
use crate::fga_client::{OpenFgaWriteClient, Tuple};
use crate::idempotency::{DurableProjection, PostgresEventLedger};
use crate::translator::TupleDelta;
use anyhow::{ensure, Result};
use async_trait::async_trait;
use authorization_journal::{
    private::projection_client, Binding, Entry, Grant, Level, Position, Projection, Root, Writer,
    PAGE_SIZE,
};
use rustycog::permission::{PrincipalPolicy, Subject};
use std::sync::Arc;
use uuid::Uuid;

#[cfg(test)]
mod tests;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Schedule {
    Apply,
    Replay(i64),
    Duplicate,
}

pub(crate) fn schedule(last: Option<(i64, bool)>, incoming: i64) -> Result<Schedule> {
    let (generation, sent) = last.unwrap_or((0, true));
    ensure!(
        incoming > 0 && generation >= 0,
        "invalid projection generation"
    );
    if incoming <= generation {
        return Ok(Schedule::Duplicate);
    }
    if !sent {
        return Ok(Schedule::Replay(generation));
    }
    if incoming - generation == 1 {
        Ok(Schedule::Apply)
    } else {
        Ok(Schedule::Replay(generation + 1))
    }
}

pub(crate) enum Step {
    Replay(i64),
    Acknowledge,
}

#[async_trait]
pub(crate) trait CheckedWriter: Send + Sync {
    async fn apply(&self, delta: &TupleDelta) -> Result<()>;
}

/// Implemented only by the durable worker ledger and isolated unit fixtures.
#[async_trait]
pub(crate) trait JournalLedger: Send + Sync {
    async fn settle(
        &self,
        position: Position,
        delta: &TupleDelta,
        sink: &dyn CheckedWriter,
    ) -> Result<Step>;
    async fn sent(&self, position: Position) -> Result<()>;
}

pub struct Ordered {
    hive: Arc<dyn Projection>,
    manifesto: Arc<dyn Projection>,
    ledger: Arc<dyn JournalLedger>,
    sink: Arc<dyn CheckedWriter>,
    policy: PrincipalPolicy,
}

impl Ordered {
    fn new(
        hive: Arc<dyn Projection>,
        manifesto: Arc<dyn Projection>,
        ledger: Arc<dyn JournalLedger>,
        sink: Arc<dyn CheckedWriter>,
        policy: PrincipalPolicy,
    ) -> Self {
        Self {
            hive,
            manifesto,
            ledger,
            sink,
            policy,
        }
    }

    fn writer(&self, root: Root) -> &dyn Projection {
        match root.writer() {
            Writer::Hive => self.hive.as_ref(),
            Writer::Manifesto => self.manifesto.as_ref(),
        }
    }

    async fn checked_entry(&self, target: Position, generation: i64) -> Result<Entry> {
        let entry = self
            .writer(target.root)
            .entry(target.root, generation)
            .await?;
        entry.validate()?;
        ensure!(
            entry.position.root == target.root
                && entry.position.stream == target.stream
                && entry.position.generation == generation,
            "foreign authorization journal entry"
        );
        Ok(entry)
    }

    pub(crate) async fn deliver(&self, target: Position, event_id: Uuid) -> Result<()> {
        ensure!(target.valid(), "invalid authorization pointer");
        let original = self.checked_entry(target, target.generation).await?;
        ensure!(
            original.position == target && original.events.contains(&event_id),
            "unbound authorization event"
        );
        let mut replay = None;
        // A single late event can repair its missing predecessors. Bound the
        // work per delivery; completed steps survive another queue retry.
        for _ in 0..PAGE_SIZE {
            let entry = replay.as_ref().unwrap_or(&original);
            let delta = translate(entry, &self.policy)?;
            match self
                .ledger
                .settle(entry.position, &delta, self.sink.as_ref())
                .await?
            {
                Step::Replay(generation) => {
                    ensure!(
                        generation > 0 && generation < target.generation,
                        "invalid gap"
                    );
                    replay = Some(self.checked_entry(target, generation).await?);
                }
                Step::Acknowledge => {
                    self.resend(entry.position).await?;
                    if entry.position == target {
                        return Ok(());
                    }
                    replay = None;
                }
            }
        }
        anyhow::bail!("authorization replay requires another page")
    }

    pub(crate) async fn resend(&self, position: Position) -> Result<()> {
        self.writer(position.root).acknowledge(position).await?;
        self.ledger.sent(position).await
    }

    async fn catch_up(&self, writer: Writer, mut after: Option<Uuid>) -> Result<Option<Uuid>> {
        let source = match writer {
            Writer::Hive => &self.hive,
            Writer::Manifesto => &self.manifesto,
        };
        let page = source.pending(after).await?;
        ensure!(page.len() <= PAGE_SIZE, "oversize recovery page");
        let more = page.len() == PAGE_SIZE;
        for position in page {
            ensure!(
                position.valid()
                    && position.root.writer() == writer
                    && after.is_none_or(|id| id < position.root.id()),
                "invalid recovery cursor"
            );
            after = Some(position.root.id());
            if self.repair(position).await.is_err() {
                tracing::warn!(?writer, "Authorization projection still pending");
            }
        }
        Ok(if more { after } else { None })
    }

    async fn repair(&self, position: Position) -> Result<()> {
        let entry = self.checked_entry(position, position.generation).await?;
        ensure!(entry.position == position, "inconsistent recovery entry");
        let delta = translate(&entry, &self.policy)?;
        match self
            .ledger
            .settle(position, &delta, self.sink.as_ref())
            .await?
        {
            Step::Acknowledge => self.resend(position).await,
            Step::Replay(_) => self.deliver(position, entry.events[0]).await,
        }
    }
}

/// Live consumer and recovery paths share the very same durable ledger.
pub struct Recovery {
    pub projection: Arc<Ordered>,
    pub events: Arc<PostgresEventLedger>,
    receipts: Arc<DurableProjection>,
}

impl Recovery {
    /// # Errors
    /// Refuses unconfigured peers, missing store identity and volatile ledgers.
    pub async fn open(
        config: &crate::config::SentinelSyncConfig,
        fga: OpenFgaWriteClient,
    ) -> Result<Self> {
        ensure!(
            config.idempotency.backend == "postgres",
            "live projection requires Postgres"
        );
        let peer = config
            .authorization
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing private authorization writers"))?;
        let connection = config
            .idempotency
            .database_url
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("missing durable ledger URL"))?;
        let binding = Binding {
            store_id: config.openfga.store_id.clone(),
            model_id: config.openfga.authorization_model_id.clone(),
            principal: config.principal.clone(),
        };
        let hive = projection_client(&peer.hive, Writer::Hive, binding.clone())?;
        let manifesto = projection_client(&peer.manifesto, Writer::Manifesto, binding.clone())?;
        let events = Arc::new(PostgresEventLedger::connect(connection).await?);
        let receipts = Arc::new(DurableProjection::new(events.clone(), &binding)?);
        let projection = Arc::new(Ordered::new(
            hive,
            manifesto,
            receipts.clone(),
            Arc::new(fga),
            config.principal.clone(),
        ));
        Ok(Self {
            projection,
            events,
            receipts,
        })
    }

    /// Run under the consumer's cancellation scope. Recovery is a backstop;
    /// the request path is fenced independently of queue or worker latency.
    pub async fn run(&self) {
        tokio::join!(
            self.retry_receipts(),
            self.repair_writer(Writer::Hive),
            self.repair_writer(Writer::Manifesto),
        );
    }

    /// Retry one bounded batch of unacknowledged durable receipts.
    ///
    /// # Errors
    /// Returns an error when the durable receipt ledger cannot be queried.
    pub async fn retry_outstanding_once(&self) -> Result<usize> {
        let positions = self.receipts.outstanding().await?;
        let mut acknowledged = 0usize;
        for position in positions {
            if self.projection.resend(position).await.is_ok() {
                acknowledged += 1;
            } else {
                tracing::warn!("Authorization acknowledgment still pending");
            }
        }
        Ok(acknowledged)
    }

    /// Repair one page of pending writer roots starting after `after`.
    ///
    /// # Errors
    /// Returns an error if the writer's pending page is unavailable or invalid.
    pub async fn catch_up_once(&self, writer: Writer, after: Option<Uuid>) -> Result<Option<Uuid>> {
        self.projection.catch_up(writer, after).await
    }

    async fn retry_receipts(&self) {
        loop {
            if self.retry_outstanding_once().await.is_err() {
                tracing::warn!("Authorization receipt ledger unavailable");
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    async fn repair_writer(&self, writer: Writer) {
        let mut after = None;
        loop {
            if let Ok(next) = self.catch_up_once(writer, after).await {
                after = next;
            } else {
                tracing::warn!(?writer, "Authorization recovery unavailable");
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }
}

const fn relation(level: Level) -> &'static str {
    match level {
        Level::Read => "viewer",
        Level::Write => "member",
        Level::Admin => "admin",
        Level::Owner => "owner",
    }
}

fn tuple(root: Root, grant: &Grant, policy: &PrincipalPolicy) -> Result<Tuple> {
    let id = root.id();
    Ok(match grant {
        Grant::Organization { principal, level } => {
            let subject = Subject::from_principal(principal.checked()?, policy)?;
            Tuple::for_subject("organization", id, relation(*level), &subject)?
        }
        Grant::Project { account, level } => Tuple::user("project", id, relation(*level), *account),
        Grant::Component {
            account,
            component: Some(component),
            edit,
        } => Tuple::user(
            "component",
            *component,
            if *edit { "editor" } else { "viewer" },
            *account,
        ),
        Grant::Component {
            account,
            component: None,
            edit,
        } => Tuple::user(
            "project",
            id,
            if *edit {
                "component_editor"
            } else {
                "component_viewer"
            },
            *account,
        ),
        Grant::OrganizationParent(org) => {
            Tuple::object("project", id, "organization", "organization", *org)
        }
        Grant::OrganizationViewers(org) => {
            Tuple::userset("project", id, "viewer", "organization", *org, "viewer")
        }
        Grant::ComponentParent(component) => {
            Tuple::object("component", *component, "project", "project", id)
        }
        Grant::Public => Tuple::wildcard_user("project", id, "viewer"),
    })
}

fn translate(entry: &Entry, policy: &PrincipalPolicy) -> Result<TupleDelta> {
    let convert = |grant: &Grant| tuple(entry.position.root, grant, policy);
    let delta = TupleDelta {
        deletes: entry
            .delta
            .removed
            .iter()
            .map(convert)
            .collect::<Result<_>>()?,
        writes: entry
            .delta
            .added
            .iter()
            .map(convert)
            .collect::<Result<_>>()?,
    };
    let count = delta.writes.len() + delta.deletes.len();
    let distinct = delta
        .writes
        .iter()
        .chain(&delta.deletes)
        .collect::<std::collections::HashSet<_>>();
    ensure!(distinct.len() == count, "ambiguous projection identity");
    Ok(delta)
}
