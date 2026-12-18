//! IAM writer policy for an operator-registered organization connection.
//!
//! The writer serializes creation by organization and registration, reserves the
//! immutable authority (including tombstones), and locks the policy and operation
//! key before deciding. Persist each new revision, activation, policy CAS, audit
//! and receipt together. A replay returns only the original receipt. Never hold
//! these locks across provider I/O or treat a decision as a committed result.

pub mod view;

use std::collections::BTreeMap;

use rustycog::permission::PrincipalRef;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

type Fingerprint = [u8; 32];

// Keep Test within the IAM browser OAuth transaction window.
pub const MAX_TEST_SECONDS: i64 = 600;
const MAX_LABEL_BYTES: usize = 128;

/// The catalogue pins protocol, canonical slug, exact issuer, upstream identity
/// namespace and client in the immutable authority fingerprint.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub organization_id: Uuid,
    pub registration_id: Uuid,
    pub connection_id: Uuid,
    pub authority_id: Uuid,
    pub authority_fingerprint: Fingerprint,
    /// Independent catalogue digests reserve each name across authorities.
    pub issuer_fingerprint: Fingerprint,
    pub slug_fingerprint: Fingerprint,
}

/// Trusted catalogue projection. Only include versions whose exact material
/// fingerprints agree with the writer and the serving deployment.
#[derive(Clone, Copy)]
pub struct ApprovedSlot<'a> {
    pub registration: Registration,
    pub default_version: u64,
    pub versions: &'a BTreeMap<u64, Fingerprint>,
}

impl ApprovedSlot<'_> {
    fn material(self, version: u64) -> Result<Fingerprint, Refusal> {
        self.versions
            .get(&version)
            .copied()
            .filter(|value| version != 0 && *value != [0; 32])
            .ok_or(Refusal::InvalidConfiguration)
    }
}

/// Fresh Hive organization-admin decision, including the block check.
/// A member, cached allow or unavailable decision is not `Current`.
#[derive(Clone, Copy)]
pub enum Administration<'a> {
    Denied,
    Current {
        organization_id: Uuid,
        principal: &'a PrincipalRef,
    },
}

impl Administration<'_> {
    /// # Errors
    /// Rejects missing authority, invalid principals and unscoped decisions.
    pub fn organization_id(self) -> Result<Uuid, Refusal> {
        let Self::Current {
            organization_id,
            principal,
        } = self
        else {
            return Err(Refusal::Unauthorized);
        };
        if organization_id.is_nil() || principal.validate().is_err() || principal.subject.is_nil() {
            return Err(Refusal::Unauthorized);
        }
        Ok(organization_id)
    }

    /// # Errors
    /// Rejects missing authority, invalid principals and foreign organizations.
    pub fn actor(self, registration: Registration) -> Result<Fingerprint, Refusal> {
        self.organization_actor(registration.organization_id)
    }

    /// # Errors
    /// Rejects missing authority, invalid principals and foreign organizations.
    pub fn organization_actor(self, organization: Uuid) -> Result<Fingerprint, Refusal> {
        let Self::Current {
            organization_id,
            principal,
        } = self
        else {
            return Err(Refusal::Unauthorized);
        };
        if self.organization_id()? != organization {
            return Err(Refusal::Unauthorized);
        }
        Ok(actor_fingerprint(organization_id, principal))
    }
}

fn actor_fingerprint(organization_id: Uuid, principal: &PrincipalRef) -> Fingerprint {
    // The fixed-width subject suffix preserves the exact issuer boundary.
    Sha256::new()
        .chain_update(b"iam/work-connection/actor/v1\0")
        .chain_update(organization_id.as_bytes())
        .chain_update(principal.issuer.as_bytes())
        .chain_update(principal.subject.as_bytes())
        .finalize()
        .into()
}

#[derive(Clone, Copy)]
pub struct Operation {
    pub id: Uuid,
    pub correlation_id: Uuid,
    /// Absent only for creation.
    pub expected_version: Option<u64>,
}

#[derive(Clone, Copy)]
pub enum Change<'a> {
    Create {
        label: &'a str,
    },
    Draft {
        label: &'a str,
        configuration_version: u64,
    },
    Test {
        revision: u64,
        /// Fresh identifier and deadline assigned by IAM, not the caller.
        test_id: Uuid,
        expires_at: i64,
    },
    Finish {
        test_id: Uuid,
        /// Writer evidence from a consumed Test transaction, never a login.
        report: Option<&'a TestReport>,
    },
    Enable {
        revision: u64,
    },
    Suspend,
    Revoke,
    Rollback {
        revision: u64,
        /// The exact historical activation read by the writer.
        source: Option<&'a Activation>,
    },
}

/// Bind every caller-controlled input, excluding writer lookups, generated
/// identifiers, clock and per-attempt correlation. Retain no display text.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Request {
    Create(Fingerprint),
    Draft(Fingerprint, u64),
    Test(u64),
    Finish(Uuid),
    Enable(u64),
    Suspend,
    Revoke,
    Rollback(u64),
}

/// # Errors
/// Rejects empty, padded, oversized or multiline connection labels.
pub fn validate_label(label: &str) -> Result<(), Refusal> {
    if label.is_empty()
        || label.len() > MAX_LABEL_BYTES
        || label.trim() != label
        || label.chars().any(char::is_control)
    {
        return Err(Refusal::InvalidConfiguration);
    }
    Ok(())
}

impl Change<'_> {
    fn request(self) -> Result<Request, Refusal> {
        let label_hash = |label: &str| {
            validate_label(label)?;
            Ok::<_, Refusal>(Fingerprint::from(Sha256::digest(label.as_bytes())))
        };
        Ok(match self {
            Self::Create { label } => Request::Create(label_hash(label)?),
            Self::Draft {
                label,
                configuration_version,
            } => Request::Draft(label_hash(label)?, configuration_version),
            Self::Test { revision, .. } => Request::Test(revision),
            Self::Finish { test_id, .. } => Request::Finish(test_id),
            Self::Enable { revision } => Request::Enable(revision),
            Self::Suspend => Request::Suspend,
            Self::Revoke => Request::Revoke,
            Self::Rollback { revision, .. } => Request::Rollback(revision),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestOutcome {
    Passed,
    Failed,
}

/// Private binding issued only for a pending Test. The policy version
/// distinguishes even two consecutive tests of identical material.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TestBinding {
    registration: Registration,
    actor: Fingerprint,
    test_id: Uuid,
    version: u64,
    revision: u64,
    material: Fingerprint,
    expires_at: i64,
}

impl TestBinding {
    /// Pin the exact pending revision and its verified initiator to a single
    /// established session. Only this digest goes into the OAuth transaction.
    #[must_use]
    pub fn browser_digest(&self, reference_hash: &str, epoch: &str) -> [u8; 32] {
        Sha256::new()
            .chain_update(b"iam/work-connection/browser-test/v1\0")
            .chain_update(self.registration.organization_id.as_bytes())
            .chain_update(self.registration.connection_id.as_bytes())
            .chain_update(self.registration.registration_id.as_bytes())
            .chain_update(self.registration.authority_id.as_bytes())
            .chain_update(self.registration.authority_fingerprint)
            .chain_update(self.actor)
            .chain_update(self.test_id.as_bytes())
            .chain_update(self.version.to_be_bytes())
            .chain_update(self.revision.to_be_bytes())
            .chain_update(self.material)
            .chain_update(self.expires_at.to_be_bytes())
            .chain_update(reference_hash.as_bytes())
            .chain_update(epoch.as_bytes())
            .finalize()
            .into()
    }

    #[must_use]
    pub const fn expires_at(&self) -> i64 {
        self.expires_at
    }
}

pub struct TestReport {
    pub binding: TestBinding,
    pub outcome: TestOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Fact {
    Created,
    Drafted,
    TestStarted { test_id: Uuid, expires_at: i64 },
    TestFinished(TestOutcome),
    Enabled,
    Suspended,
    Revoked,
    RolledBack { source: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub organization_id: Uuid,
    pub connection_id: Uuid,
    pub authority_id: Uuid,
    pub actor: Fingerprint,
    pub operation_id: Uuid,
    pub correlation_id: Uuid,
    pub at: i64,
    pub version: u64,
    /// The candidate and the previously serving revision can differ.
    pub revision: u64,
    pub previous_active_revision: Option<u64>,
    pub generation: u64,
    pub fact: Fact,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub audit: Audit,
    registration: Registration,
    expected_version: Option<u64>,
    request: Request,
}

pub struct Decision {
    /// `None` means replay: no policy, history, audit or protocol work.
    pub write: Option<Policy>,
    pub receipt: Receipt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("current organization administration required")]
    Unauthorized,
    #[error("connection registration mismatch")]
    WrongRegistration,
    #[error("work sign-in reference unavailable")]
    EntryReferenceNotFound,
    #[error("invalid connection configuration")]
    InvalidConfiguration,
    #[error("invalid or conflicting operation")]
    OperationConflict,
    #[error("stale policy version")]
    StaleVersion,
    #[error("connection revision unavailable")]
    WrongRevision,
    #[error("test unavailable")]
    InvalidTest,
    #[error("current passing test required")]
    NotVerified,
    #[error("illegal policy transition")]
    InvalidTransition,
    #[error("connection revoked")]
    Revoked,
    #[error("policy counter exhausted")]
    Exhausted,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    number: u64,
    label: String,
    configuration_version: u64,
    material: Fingerprint,
}

impl Revision {
    fn new(
        slot: ApprovedSlot<'_>,
        number: u64,
        label: &str,
        configuration_version: u64,
    ) -> Result<Self, Refusal> {
        Ok(Self {
            number,
            material: slot.material(configuration_version)?,
            configuration_version,
            label: label.to_owned(),
        })
    }

    fn check_material(&self, slot: ApprovedSlot<'_>) -> Result<(), Refusal> {
        if slot.material(self.configuration_version)? != self.material {
            return Err(Refusal::InvalidConfiguration);
        }
        Ok(())
    }

    fn check(&self, slot: ApprovedSlot<'_>, revision: u64) -> Result<(), Refusal> {
        if revision != self.number {
            return Err(Refusal::WrongRevision);
        }
        self.check_material(slot)
    }
}

/// Only an enabled revision can become a rollback source.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activation {
    registration: Registration,
    revision: Revision,
}

impl Activation {
    #[must_use]
    pub fn label(&self) -> &str {
        &self.revision.label
    }
}

/// A fence for an in-flight sign-in, never an identity or access grant.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admission {
    registration: Registration,
    revision: u64,
    generation: u64,
    material: Fingerprint,
}

impl Admission {
    #[must_use]
    pub const fn registration(self) -> Registration {
        self.registration
    }
}

/// The exact reference and active policy selected for one work sign-in.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryAdmission {
    pub reference_id: Uuid,
    pub policy: Admission,
}

#[derive(Clone, Serialize, Deserialize)]
enum State {
    Inactive,
    Enabled(Box<Activation>),
    Suspended,
    Revoked,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Evidence {
    Untested,
    Pending {
        test_id: Uuid,
        actor: Fingerprint,
        expires_at: i64,
    },
    Verified {
        expires_at: i64,
    },
    Failed,
}

/// Only the working candidate and current activation are resident. History
/// and idempotency records are append-only writer data, not growing vectors.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    registration: Registration,
    version: u64,
    generation: u64,
    candidate: Revision,
    evidence: Evidence,
    state: State,
}

impl Policy {
    /// The writer pins this version to the same material for all revisions.
    #[must_use]
    pub const fn configuration(&self) -> (u64, Fingerprint) {
        (
            self.candidate.configuration_version,
            self.candidate.material,
        )
    }

    /// A persisted snapshot must agree with the immutable registration,
    /// receipt and journal coordinates before it can enter a writer decision.
    #[must_use]
    pub fn matches_record(&self, registration: Registration, receipt: &Receipt) -> bool {
        let audit = &receipt.audit;
        self.registration == registration
            && receipt.registration == registration
            && audit.organization_id == registration.organization_id
            && audit.connection_id == registration.connection_id
            && audit.authority_id == registration.authority_id
            && audit.version == self.version
            && audit.revision == self.revision()
            && audit.generation == self.generation
            && self.version >= self.revision()
            && self.revision() > 0
            && self.generation < self.version
            && receipt.expected_version
                == (self.version > 1).then_some(self.version.saturating_sub(1))
            && self.active().is_none_or(|active| {
                active.registration == registration
                    && active.revision.number <= self.revision()
                    && self.generation != 0
            })
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.candidate.number
    }

    #[must_use]
    pub fn active(&self) -> Option<&Activation> {
        match &self.state {
            State::Enabled(active) => Some(active.as_ref()),
            _ => None,
        }
    }

    /// Capture at START. Require equality with `Some(captured)` under the
    /// writer lock at consumption, recording and every final commit.
    #[must_use]
    pub fn admission(&self, slot: ApprovedSlot<'_>) -> Option<Admission> {
        let active = self.active()?;
        if slot.registration != self.registration {
            return None;
        }
        let revision = &active.revision;
        revision.check_material(slot).ok()?;
        Some(Admission {
            registration: self.registration,
            revision: revision.number,
            generation: self.generation,
            material: revision.material,
        })
    }

    fn cutover(&mut self, state: State) -> Result<(), Refusal> {
        self.generation = increment(self.generation)?;
        self.state = state;
        self.evidence = Evidence::Untested;
        Ok(())
    }

    fn enable(&mut self, slot: ApprovedSlot<'_>, revision: u64, now: i64) -> Result<Fact, Refusal> {
        self.candidate.check(slot, revision)?;
        if !matches!(self.evidence, Evidence::Verified { expires_at } if now < expires_at) {
            return Err(Refusal::NotVerified);
        }
        self.cutover(State::Enabled(Box::new(Activation {
            registration: self.registration,
            revision: self.candidate.clone(),
        })))?;
        Ok(Fact::Enabled)
    }

    fn rollback(
        &mut self,
        slot: ApprovedSlot<'_>,
        revision: u64,
        source: Option<&Activation>,
    ) -> Result<Fact, Refusal> {
        let source = source.ok_or(Refusal::WrongRevision)?;
        if source.registration != self.registration || revision >= self.revision() {
            return Err(Refusal::WrongRevision);
        }
        source.revision.check(slot, revision)?;
        self.candidate = Revision {
            number: increment(self.revision())?,
            ..source.revision.clone()
        };
        self.evidence = Evidence::Untested;
        Ok(Fact::RolledBack { source: revision })
    }
}

fn increment(value: u64) -> Result<u64, Refusal> {
    value.checked_add(1).ok_or(Refusal::Exhausted)
}

/// One consistent post-lock read. `None` means confirmed absence, never an
/// unavailable writer. Look up the operation before applying version CAS.
#[derive(Clone, Copy)]
pub struct WriterSnapshot<'a> {
    pub slot: ApprovedSlot<'a>,
    pub authorization: Administration<'a>,
    /// Writer time in Unix seconds, shared with the Test deadline.
    pub now: i64,
    pub current: Option<&'a Policy>,
    pub receipt: Option<&'a Receipt>,
}

impl Policy {
    /// Match an existing administrator-initiated test. This grants no
    /// administrative authority: Finish and Enable still require fresh checks.
    ///
    /// # Errors
    /// Rejects a different initiator, registration, material, or stale candidate.
    pub fn browser_test_binding(
        &self,
        slot: ApprovedSlot<'_>,
        principal: &PrincipalRef,
        test_id: Uuid,
        now: i64,
    ) -> Result<TestBinding, Refusal> {
        if self.registration != slot.registration
            || principal.validate().is_err()
            || principal.subject.is_nil()
        {
            return Err(Refusal::InvalidTest);
        }
        let actor = actor_fingerprint(self.registration.organization_id, principal);
        self.pending_binding(slot, actor, test_id, now)
    }

    fn pending_binding(
        &self,
        slot: ApprovedSlot<'_>,
        actor: Fingerprint,
        test_id: Uuid,
        now: i64,
    ) -> Result<TestBinding, Refusal> {
        let Evidence::Pending {
            test_id: pending,
            actor: initiator,
            expires_at,
        } = self.evidence
        else {
            return Err(Refusal::InvalidTest);
        };
        if pending != test_id || initiator != actor || now >= expires_at {
            return Err(Refusal::InvalidTest);
        }
        self.candidate.check_material(slot)?;
        Ok(TestBinding {
            registration: self.registration,
            actor,
            test_id,
            version: self.version,
            revision: self.revision(),
            material: self.candidate.material,
            expires_at,
        })
    }
}

impl WriterSnapshot<'_> {
    fn actor(&self) -> Result<Fingerprint, Refusal> {
        let registration = self.slot.registration;
        let actor = self.authorization.actor(registration)?;
        if registration.connection_id.is_nil()
            || registration.registration_id.is_nil()
            || registration.authority_id.is_nil()
            || registration.authority_fingerprint == [0; 32]
            || registration.issuer_fingerprint == [0; 32]
            || registration.slug_fingerprint == [0; 32]
            || self.current.is_some_and(|p| p.registration != registration)
        {
            return Err(Refusal::WrongRegistration);
        }
        Ok(actor)
    }

    /// Bind a distinct browser Test to the authorized initiator and candidate.
    ///
    /// # Errors
    /// Refuses stale, foreign, expired or superseded tests and unapproved material.
    pub fn test_binding(&self, test_id: Uuid) -> Result<TestBinding, Refusal> {
        let actor = self.actor()?;
        let policy = self.current.ok_or(Refusal::InvalidTest)?;
        policy.pending_binding(self.slot, actor, test_id, self.now)
    }

    /// Decide a single authorized mutation or recover its original receipt.
    ///
    /// # Errors
    /// Refuses scope, replay, version, configuration and lifecycle conflicts.
    pub fn decide(&self, operation: Operation, change: Change<'_>) -> Result<Decision, Refusal> {
        let actor = self.actor()?;
        if operation.id.is_nil() || operation.correlation_id.is_nil() {
            return Err(Refusal::OperationConflict);
        }
        let registration = self.slot.registration;
        let request = change.request()?;
        if let Some(receipt) = self.receipt {
            if receipt.audit.operation_id != operation.id
                || receipt.audit.actor != actor
                || receipt.registration != registration
                || receipt.expected_version != operation.expected_version
                || receipt.request != request
            {
                return Err(Refusal::OperationConflict);
            }
            return Ok(Decision {
                write: None,
                receipt: *receipt,
            });
        }
        if operation.expected_version != self.current.map(Policy::version) {
            return Err(Refusal::StaleVersion);
        }
        let (policy, fact) = self.transition(actor, change)?;
        let audit = Audit {
            organization_id: registration.organization_id,
            connection_id: registration.connection_id,
            authority_id: registration.authority_id,
            actor,
            operation_id: operation.id,
            correlation_id: operation.correlation_id,
            at: self.now,
            version: policy.version,
            revision: policy.revision(),
            previous_active_revision: self
                .current
                .and_then(Policy::active)
                .map(|a| a.revision.number),
            generation: policy.generation,
            fact,
        };
        Ok(Decision {
            write: Some(policy),
            receipt: Receipt {
                audit,
                registration,
                expected_version: operation.expected_version,
                request,
            },
        })
    }

    fn transition(
        &self,
        actor: Fingerprint,
        change: Change<'_>,
    ) -> Result<(Policy, Fact), Refusal> {
        let Some(current) = self.current else {
            let Change::Create { label } = change else {
                return Err(Refusal::InvalidTransition);
            };
            let policy = Policy {
                registration: self.slot.registration,
                version: 1,
                generation: 0,
                candidate: Revision::new(self.slot, 1, label, self.slot.default_version)?,
                evidence: Evidence::Untested,
                state: State::Inactive,
            };
            return Ok((policy, Fact::Created));
        };
        if matches!(current.state, State::Revoked) {
            return Err(Refusal::Revoked);
        }
        let mut next = current.clone();
        next.version = increment(current.version)?;
        let fact = match change {
            Change::Draft {
                label,
                configuration_version,
            } => {
                next.candidate = Revision::new(
                    self.slot,
                    increment(current.revision())?,
                    label,
                    configuration_version,
                )?;
                next.evidence = Evidence::Untested;
                Fact::Drafted
            }
            Change::Rollback { revision, source } => next.rollback(self.slot, revision, source)?,
            Change::Test {
                revision,
                test_id,
                expires_at,
            } => {
                current.candidate.check(self.slot, revision)?;
                if test_id.is_nil()
                    || expires_at <= self.now
                    || expires_at > self.now.saturating_add(MAX_TEST_SECONDS)
                {
                    return Err(Refusal::InvalidTest);
                }
                next.evidence = Evidence::Pending {
                    test_id,
                    actor,
                    expires_at,
                };
                Fact::TestStarted {
                    test_id,
                    expires_at,
                }
            }
            Change::Finish { test_id, report } => {
                let binding = self.test_binding(test_id)?;
                let report = report
                    .filter(|r| r.binding == binding)
                    .ok_or(Refusal::InvalidTest)?;
                next.evidence = match report.outcome {
                    TestOutcome::Passed => Evidence::Verified {
                        expires_at: binding.expires_at,
                    },
                    TestOutcome::Failed => Evidence::Failed,
                };
                Fact::TestFinished(report.outcome)
            }
            Change::Enable { revision } => next.enable(self.slot, revision, self.now)?,
            Change::Suspend if current.active().is_some() => {
                next.cutover(State::Suspended)?;
                Fact::Suspended
            }
            Change::Create { .. } | Change::Suspend => return Err(Refusal::InvalidTransition),
            Change::Revoke => {
                next.cutover(State::Revoked)?;
                Fact::Revoked
            }
        };
        Ok((next, fact))
    }
}

#[cfg(test)]
mod tests;
