//! Organization protection decisions. The selection is immutable and carries
//! neither a provider location nor an authority to use a key.
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustycog::permission::PrincipalRef;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroize as _;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Shared,
    Dedicated,
    Enterprise,
}

impl Mode {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Dedicated => "dedicated",
            Self::Enterprise => "enterprise",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub mode: Mode,
    pub intent: Uuid,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    SetupRequired,
    Ready,
    Withdrawn,
    Unavailable,
    Lost,
}

/// No restoration by retry, reread, key rotation or successful provider health check.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Report,
    Verify {
        generation: i64,
        reference: Option<Uuid>,
    },
    Rotate {
        generation: i64,
        version: i32,
    },
    Withdraw {
        generation: i64,
    },
    Restore {
        generation: i64,
    },
    Advance {
        generation: i64,
    },
    Backup {
        generation: i64,
        snapshot: Uuid,
    },
    CheckBackup {
        generation: i64,
        snapshot: Uuid,
    },
    RewrapBackup {
        generation: i64,
        snapshot: Uuid,
    },
}

impl Action {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Report => "report",
            Self::Verify { .. } => "verify",
            Self::Rotate { .. } => "rotate",
            Self::Withdraw { .. } => "withdraw",
            Self::Restore { .. } => "restore",
            Self::Advance { .. } => "advance",
            Self::Backup { .. } => "backup",
            Self::CheckBackup { .. } => "check_backup",
            Self::RewrapBackup { .. } => "rewrap_backup",
        }
    }

    /// Validate the state the administrator actually reviewed.
    ///
    /// # Errors
    /// Returns a conflict for a stale decision or a disallowed transition.
    pub fn admit(self, phase: Phase, current: i64) -> Result<(), Fault> {
        let (generation, allowed) = match self {
            Self::Report => return Ok(()),
            Self::Verify {
                generation,
                reference,
            } => (
                generation,
                matches!(phase, Phase::SetupRequired | Phase::Ready)
                    && !reference.is_some_and(|id| id.is_nil()),
            ),
            Self::Withdraw { generation } => (
                generation,
                matches!(phase, Phase::Ready | Phase::Unavailable),
            ),
            Self::Restore { generation } => (
                generation,
                matches!(phase, Phase::Withdrawn | Phase::Unavailable),
            ),
            Self::Rotate {
                generation,
                version,
            } => (generation, phase == Phase::Ready && version > 0),
            Self::Advance { generation } => (generation, phase == Phase::Ready),
            Self::Backup {
                generation,
                snapshot,
            }
            | Self::CheckBackup {
                generation,
                snapshot,
            }
            | Self::RewrapBackup {
                generation,
                snapshot,
            } => (generation, phase == Phase::Ready && !snapshot.is_nil()),
        };
        if allowed && generation == current && current > 0 {
            Ok(())
        } else {
            Err(Fault::Conflict)
        }
    }
}

/// Provider bodies and storage diagnostics never cross this boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Denied,
    Conflict,
    Ineligible,
    Refused,
    Unavailable,
    Lost,
    Integrity,
    Storage,
    Limit,
}

impl Fault {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::Conflict => "conflict",
            Self::Ineligible => "binding_required",
            Self::Refused => "provider_refused",
            Self::Unavailable => "provider_unavailable",
            Self::Lost => "version_destroyed",
            Self::Integrity => "verification_failed",
            Self::Storage => "writer_unavailable",
            Self::Limit => "scope_limit",
        }
    }
}

#[derive(Serialize)]
pub struct Dependencies {
    pub version: i32,
    pub live: i64,
    pub historical: i64,
    pub backups: i64,
    pub destroyed: bool,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub id: Uuid,
    pub records: i64,
    /// Recoverable copies and manifests still using an earlier version.
    pub remaining: i64,
    /// Permanently destroyed dependencies, including the manifest.
    pub lost: i64,
    pub created_at: DateTime<Utc>,
    pub verified_at: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
pub struct Observation {
    pub at: DateTime<Utc>,
    pub operation: String,
    pub outcome: String,
    pub reference: Option<Uuid>,
    pub version: Option<i32>,
}

/// Minimal, administration-only view. A ready phase never authorizes a data use.
#[derive(Serialize)]
pub struct Report {
    pub organization: Uuid,
    pub generation: i64,
    pub mode: Mode,
    pub phase: Phase,
    pub reference: Option<Uuid>,
    pub version: Option<i32>,
    pub verified_at: Option<DateTime<Utc>>,
    pub last_outcome: String,
    pub dependencies: Vec<Dependencies>,
    pub snapshots: Vec<Snapshot>,
    pub history: Vec<Observation>,
}

/// The service owning each object supplies the immutable scope after admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Project,
    Message,
    AttachmentChunk,
    AttachmentManifest,
    Draft,
    History,
    SearchIndex,
    Embedding,
    Prompt,
    Generated,
    BackupManifest,
}

impl Purpose {
    /// Only the project data owner may request these records. Project text,
    /// history and backup manifests have separate publication protocols.
    #[must_use]
    pub const fn project_material(self) -> bool {
        matches!(
            self,
            Self::Message
                | Self::Draft
                | Self::AttachmentChunk
                | Self::AttachmentManifest
                | Self::SearchIndex
                | Self::Embedding
                | Self::Prompt
                | Self::Generated
        )
    }
}

/// One private workload input. Never derive Debug or expose in administrator responses.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialPart {
    pub record: Uuid,
    pub purpose: Purpose,
    pub payload: String,
}

impl Drop for MaterialPart {
    fn drop(&mut self) {
        self.payload.zeroize();
    }
}

impl MaterialPart {
    /// A complete message consists of its index, embedding and message,
    /// optionally preceded by a bounded attachment and its manifest.
    #[must_use]
    pub fn valid_batch(parts: &[Self]) -> bool {
        if !(1..=8).contains(&parts.len())
            || parts.iter().enumerate().any(|(i, item)| {
                item.record.is_nil()
                    || !(1..=6144).contains(&item.payload.len())
                    || parts[..i]
                        .iter()
                        .any(|previous| previous.record == item.record)
            })
            || parts.iter().map(|p| p.payload.len()).sum::<usize>() > 12288
        {
            return false;
        }
        let purposes: Vec<_> = parts.iter().map(|item| item.purpose).collect();
        match purposes.as_slice() {
            [Purpose::Draft | Purpose::Prompt | Purpose::Generated]
            | [Purpose::SearchIndex, Purpose::Embedding, Purpose::Message] => true,
            [chunks @ .., Purpose::AttachmentManifest, Purpose::SearchIndex, Purpose::Embedding, Purpose::Message] => {
                !chunks.is_empty() && chunks.iter().all(|kind| *kind == Purpose::AttachmentChunk)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub organization: Uuid,
    pub object: Uuid,
    pub purpose: Purpose,
    pub revision: i64,
}

impl Scope {
    #[must_use]
    pub const fn valid(self) -> bool {
        !self.organization.is_nil() && !self.object.is_nil() && self.revision >= 0
    }
}

/// Immutable records behind the owning service's private capability.
#[async_trait]
pub trait Custody: Send + Sync {
    async fn administer(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
        action: Action,
    ) -> Result<Report, Fault>;
    async fn store(&self, scope: Scope, clear: &[u8]) -> Result<Uuid, Fault>;
    /// Publish an immutable group of material records under one confirmed project.
    async fn append_materials(&self, project: Scope, parts: &[MaterialPart]) -> Result<(), Fault>;
    /// Stage an encrypted project version outside the readable inventory.
    async fn prepare_project(
        &self,
        scope: Scope,
        actor: &PrincipalRef,
        record: Uuid,
        clear: &[u8],
    ) -> Result<(), Fault>;
    /// Record the owner's durable transaction outcome. Never releases data.
    async fn settle_project(
        &self,
        scope: Scope,
        actor: &PrincipalRef,
        record: Uuid,
        committed: bool,
    ) -> Result<(), Fault>;
    async fn recover(
        &self,
        scope: Scope,
        record: Uuid,
    ) -> Result<zeroize::Zeroizing<Vec<u8>>, Fault>;
    /// Permanently purge specific encrypted material records owned by an erased user
    /// for `(organization, project)` across live records, preparations, and snapshot copies,
    /// then evict in-process DEK caches (`STORY-016` / ADR 0425).
    async fn erase_records(
        &self,
        organization: Uuid,
        project: Uuid,
        records: &[Uuid],
    ) -> Result<usize, Fault>;
}

#[cfg(test)]
mod tests {
    use super::{Action, Fault, MaterialPart, Phase, Purpose, Uuid};

    #[test]
    fn project_materials_require_a_complete_bounded_bundle_with_distinct_identities() {
        let part = |purpose| MaterialPart {
            purpose,
            record: Uuid::new_v4(),
            payload: "value".into(),
        };
        for kind in [Purpose::BackupManifest, Purpose::Project, Purpose::History] {
            assert!(!kind.project_material());
            assert!(!MaterialPart::valid_batch(&[part(kind)]));
        }
        let mut complete = vec![
            part(Purpose::AttachmentChunk),
            part(Purpose::AttachmentManifest),
            part(Purpose::SearchIndex),
            part(Purpose::Embedding),
            part(Purpose::Message),
        ];
        assert!(MaterialPart::valid_batch(&complete));
        assert!(MaterialPart::valid_batch(&complete[2..]));
        assert!(!MaterialPart::valid_batch(&complete[1..]));
        assert!(!MaterialPart::valid_batch(&complete[..4]));
        complete[3].record = complete[2].record;
        assert!(!MaterialPart::valid_batch(&complete));
        complete[3].record = Uuid::nil();
        assert!(!MaterialPart::valid_batch(&complete));
        complete[3].record = Uuid::new_v4();
        complete[4].payload.clear();
        assert!(!MaterialPart::valid_batch(&complete));
        complete[4].payload = "x".repeat(6145);
        assert!(!MaterialPart::valid_batch(&complete));
        for item in &mut complete {
            item.payload = "x".repeat(3000);
        }
        assert!(!MaterialPart::valid_batch(&complete));
    }

    #[test]
    fn no_other_operation_can_resume_a_withdrawn_or_unavailable_binding() {
        for phase in [Phase::Withdrawn, Phase::Unavailable] {
            for operation in [
                Action::Verify {
                    generation: 2,
                    reference: None,
                },
                Action::Advance { generation: 2 },
                Action::Rotate {
                    generation: 2,
                    version: 2,
                },
                Action::Backup {
                    generation: 2,
                    snapshot: Uuid::new_v4(),
                },
            ] {
                assert_eq!(operation.admit(phase, 2), Err(Fault::Conflict));
            }
            let restore = Action::Restore { generation: 2 };
            assert!(restore.admit(phase, 2).is_ok());
            assert!(restore.admit(phase, 3).is_err());
            assert!(restore.admit(Phase::Lost, 2).is_err());
        }
        assert!(serde_json::from_str::<Action>(
            r#"{"action":"verify","generation":1,"key":"forbidden"}"#
        )
        .is_err());
    }
}
