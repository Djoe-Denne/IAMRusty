//! Controlled pull orchestration. The reader runs outside the writer transaction.

mod storage;

use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;
use work_connect_domain::provisioning::{
    admit, export_fingerprint, Authority, Cut, DirectoryRevision, Envelope, Facts, Head, Issue,
    Outcome, Position, Reason, Report, SourceKind,
};

use super::{
    claims::{lock_head, observe_head, unavailable},
    publication, Store,
};
use crate::directory::VerifiedOpenLdapCut;
use crate::{OpenLdapExport, SealedExport};

const FINALIZATION_RESERVE_MS: u64 = 5000;

/// Run progress, separate from the last published directory state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum RunOutcome {
    /// There is no live attempt or completed result.
    Ready,
    /// A worker holds a current lease.
    Reading,
    /// The reader did not establish completeness. The same export can retry.
    Incomplete(Issue),
    /// The exact replacement requires an independent administrator decision.
    PendingReview(DirectoryRevision),
    /// A later decision or publication made this review obsolete.
    Superseded,
    /// The captured writer state changed before the pull could publish.
    Stale,
    /// Publication committed, with no assertion about downstream enforcement.
    Published(Report),
}

/// Redacted writer report for an exact run, not the directory or manifest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunReport {
    /// The opaque export and source operation ID.
    pub run: Uuid,
    /// Outcome of this pull, independent of subsequent administrator decisions.
    pub outcome: RunOutcome,
    /// Last confirmed source cursor at report time.
    pub published_cursor: Position,
    /// Last confirmed publication at report time.
    pub published_revision: DirectoryRevision,
}

/// Captured run and writer-issued token. Nothing outside this module can forge it.
pub struct OpenLdapAttempt {
    manifest: SealedExport,
    cursor: Position,
    revision: DirectoryRevision,
    needs_cut: bool,
    token: Uuid,
}

impl OpenLdapAttempt {
    const fn head(&self) -> Head {
        Head {
            binding: self.manifest.binding,
            cursor: self.cursor,
            revision: self.revision,
            needs_cut: self.needs_cut,
        }
    }
}

/// The caller may read only after the attempt was committed.
pub enum OpenLdapWork {
    /// Perform one fresh bounded read from the first page.
    Read(OpenLdapAttempt),
    /// Exact replay of a committed publication or review candidate.
    Settled(RunReport),
}

impl Store {
    /// Process one exact operator-resolved manifest with an already approved reader.
    /// Does not resolve browser input or queue background work.
    ///
    /// # Errors
    /// Refuses invalid, stale or competing work. If commit is unknown, read the
    /// durable report before treating the operation as failed or retrying it.
    pub async fn process_openldap_run(
        &self,
        authority: Authority,
        manifest: &SealedExport,
        reader: &OpenLdapExport,
    ) -> Result<RunReport, Reason> {
        match self.claim_openldap_run(authority, manifest).await? {
            OpenLdapWork::Read(attempt) => {
                self.finish_openldap_run(authority, attempt, reader).await
            }
            OpenLdapWork::Settled(report) => Ok(report),
        }
    }

    /// Capture the immutable run on first admission and claim a fresh attempt.
    /// Does not reserve the source position.
    ///
    /// # Errors
    /// An existing live attempt or changed manifest conflicts. A changed base
    /// or directory revision is stale, not permission to rebase the run.
    pub async fn claim_openldap_run(
        &self,
        authority: Authority,
        manifest: &SealedExport,
    ) -> Result<OpenLdapWork, Reason> {
        check_authority(authority, manifest)?;
        let mut tx = self.pull_transaction(false).await?;
        let mut facts = publication::lock_pull(&mut tx, authority, manifest.binding).await?;
        let existing = storage::find(&mut tx, manifest).await?;
        let base = if let Some(run) = existing {
            if matches!(
                run.outcome,
                Some(RunOutcome::Published(_) | RunOutcome::PendingReview(_))
            ) {
                let outcome = resolve_outcome(&mut tx, &mut facts, manifest, &run).await?;
                tx.commit().await.map_err(unavailable)?;
                return Ok(OpenLdapWork::Settled(report(
                    facts.head,
                    manifest.export_id,
                    outcome,
                )));
            }
            if run.base != facts.head {
                return Err(Reason::Stale);
            }
            if run.lease_ms > 0 {
                return Err(Reason::Conflict);
            }
            run.base
        } else {
            if manifest.position <= facts.head.cursor {
                return Err(Reason::Stale);
            }
            storage::insert(&mut tx, manifest, facts.head).await?;
            facts.head
        };
        if !facts.pending.is_empty() {
            return Err(Reason::Conflict);
        }
        let token = storage::claim(&mut tx, manifest).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(OpenLdapWork::Read(OpenLdapAttempt {
            manifest: *manifest,
            cursor: base.cursor,
            revision: base.revision,
            needs_cut: base.needs_cut,
            token,
        }))
    }

    /// Read outside the transaction, then atomically finalize the exact result.
    ///
    /// # Errors
    /// Refuses a stale head or lease, and returns unavailable for an unknown commit.
    pub async fn finish_openldap_run(
        &self,
        authority: Authority,
        attempt: OpenLdapAttempt,
        reader: &OpenLdapExport,
    ) -> Result<RunReport, Reason> {
        check_authority(authority, &attempt.manifest)?;
        let started = Instant::now();
        let mut tx = self.pull_transaction(false).await?;
        let facts = publication::lock_pull(&mut tx, authority, attempt.manifest.binding).await?;
        let lease = current_attempt(&mut tx, &facts, &attempt).await?;
        tx.commit().await.map_err(unavailable)?;
        // Take time already spent acquiring the writer and leave time for
        // finalization. A cutover after this check is still fenced at commit.
        let deadline =
            started + Duration::from_millis(lease.saturating_sub(FINALIZATION_RESERVE_MS));
        if Instant::now() >= deadline {
            return Err(Reason::Stale);
        }
        let observed = reader
            .read_verified(attempt.head(), &attempt.manifest, deadline)
            .await;
        self.finish_attempt(authority, attempt, observed).await
    }

    /// Record an interrupted attempt without creating any directory evidence.
    ///
    /// # Errors
    /// Only the current live attempt on the captured base can update the report.
    pub async fn interrupt_openldap_run(
        &self,
        authority: Authority,
        attempt: OpenLdapAttempt,
    ) -> Result<RunReport, Reason> {
        self.finish_attempt(authority, attempt, Err(Issue::Interrupted))
            .await
    }

    /// Read the exact run and last published head on the authoritative writer.
    ///
    /// # Errors
    /// Refuses foreign, stale or changed manifest authority and storage failures.
    pub async fn read_openldap_report(
        &self,
        authority: Authority,
        manifest: &SealedExport,
    ) -> Result<Option<RunReport>, Reason> {
        check_authority(authority, manifest)?;
        let mut tx = self.pull_transaction(true).await?;
        let head = observe_head(&mut tx, manifest.binding.scope.organization)
            .await?
            .ok_or(Reason::Denied)?;
        let mut facts = Facts::new(head, authority);
        admit(&facts, manifest.binding, None)?;
        let report = match storage::find(&mut tx, manifest).await? {
            Some(run) => {
                let outcome = resolve_outcome(&mut tx, &mut facts, manifest, &run).await?;
                Some(report(head, manifest.export_id, outcome))
            }
            None => None,
        };
        tx.commit().await.map_err(unavailable)?;
        Ok(report)
    }

    async fn finish_attempt(
        &self,
        authority: Authority,
        attempt: OpenLdapAttempt,
        observed: Result<VerifiedOpenLdapCut, Issue>,
    ) -> Result<RunReport, Reason> {
        let manifest = &attempt.manifest;
        check_authority(authority, manifest)?;
        if let Ok(verified) = &observed {
            check_cut(&attempt, verified.as_cut())?;
        }
        let mut tx = self.pull_transaction(false).await?;
        let facts = publication::lock_pull(&mut tx, authority, manifest.binding).await?;
        current_attempt(&mut tx, &facts, &attempt).await?;
        let outcome = match observed {
            Err(issue) => RunOutcome::Incomplete(issue),
            Ok(verified) => {
                let expected = verified.as_cut().envelope;
                let receipt = publication::accept_pull(&mut tx, facts, verified).await?;
                if receipt.envelope != expected {
                    return Err(Reason::Conflict);
                }
                match receipt.outcome {
                    Outcome::Published(report) => RunOutcome::Published(report),
                    Outcome::PendingReview(revision) => RunOutcome::PendingReview(revision),
                    Outcome::Superseded => return Err(Reason::Stale),
                    Outcome::PendingGap => return Err(Reason::Unavailable),
                }
            }
        };
        let organization = manifest.binding.scope.organization;
        let (head, _) = lock_head(&mut tx, organization)
            .await?
            .ok_or(Reason::Unavailable)?;
        // Check token AND database time again after staging/publication. A
        // lease that expired during the transaction rolls all effects back.
        storage::finish(&mut tx, &attempt, outcome).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(report(head, manifest.export_id, outcome))
    }

    async fn pull_transaction(&self, read_only: bool) -> Result<Transaction<'_, Postgres>, Reason> {
        let mut tx = self.0.begin().await.map_err(unavailable)?;
        // The run row is read after the organization lock, not from a snapshot
        // taken before a previous holder's commit (including an unknown reply).
        let settings = if read_only {
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY;
             SET LOCAL lock_timeout = '2000ms'; SET LOCAL statement_timeout = '2500ms'"
        } else {
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED;
             SET LOCAL lock_timeout = '2000ms'; SET LOCAL statement_timeout = '2500ms'"
        };
        sqlx::raw_sql(settings)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        Ok(tx)
    }
}

async fn current_attempt(
    db: &mut sqlx::PgConnection,
    facts: &Facts,
    attempt: &OpenLdapAttempt,
) -> Result<u64, Reason> {
    let row = storage::find(db, &attempt.manifest)
        .await?
        .ok_or(Reason::Stale)?;
    if row.base != attempt.head()
        || row.base != facts.head
        || row.lease_ms == 0
        || row.token != Some(attempt.token)
    {
        return Err(Reason::Stale);
    }
    Ok(row.lease_ms)
}

async fn resolve_outcome(
    db: &mut sqlx::PgConnection,
    facts: &mut Facts,
    manifest: &SealedExport,
    run: &storage::StoredRun,
) -> Result<RunOutcome, Reason> {
    match run.outcome {
        Some(outcome @ RunOutcome::Published(_)) => Ok(outcome),
        Some(RunOutcome::PendingReview(revision)) => {
            let current =
                publication::pull_review(db, facts, envelope(manifest), run.base.cursor).await?;
            match current {
                Outcome::Published(report) => Ok(RunOutcome::Published(report)),
                Outcome::PendingReview(review_revision) if review_revision == revision => {
                    if run.base == facts.head {
                        Ok(RunOutcome::PendingReview(revision))
                    } else {
                        Ok(RunOutcome::Superseded)
                    }
                }
                Outcome::Superseded => Ok(RunOutcome::Superseded),
                _ => Err(Reason::Unavailable),
            }
        }
        _ if run.base != facts.head => Ok(RunOutcome::Stale),
        outcome => Ok(outcome.unwrap_or(if run.lease_ms > 0 {
            RunOutcome::Reading
        } else {
            RunOutcome::Ready
        })),
    }
}

fn check_authority(authority: Authority, manifest: &SealedExport) -> Result<(), Reason> {
    if authority != Authority::Workload(manifest.binding)
        || !matches!(manifest.binding.kind, SourceKind::Ldap | SourceKind::Ad)
        || !manifest.binding.enabled
    {
        return Err(Reason::Denied);
    }
    if manifest.export_id.is_nil() || manifest.position.0 == 0 {
        return Err(Reason::Conflict);
    }
    Ok(())
}

fn check_cut(attempt: &OpenLdapAttempt, cut: &Cut) -> Result<(), Reason> {
    let manifest = &attempt.manifest;
    if cut.envelope != envelope(manifest)
        || cut.run != manifest.export_id
        || cut.base != attempt.cursor
        || export_fingerprint(manifest.binding, manifest.position, &cut.snapshot)
            != manifest.projection
    {
        return Err(Reason::Conflict);
    }
    Ok(())
}

const fn envelope(manifest: &SealedExport) -> Envelope {
    Envelope {
        binding: manifest.binding,
        operation: manifest.export_id,
        position: manifest.position,
    }
}

const fn report(head: Head, run: Uuid, outcome: RunOutcome) -> RunReport {
    RunReport {
        run,
        outcome,
        published_cursor: head.cursor,
        published_revision: head.revision,
    }
}
