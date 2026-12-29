//! Map Hive's private close port to the same writer capability used by IAM HTTP.

use async_trait::async_trait;
use hive_domain::port::{
    directory::{DirectoryClient, LinkEvidence, LinkLookup, Reply, Request},
    repository::directory_enrollment::{EnrollmentError, IamFenceAcknowledgement},
    service::directory_enrollment::IamEnrollmentFence,
};
use iam_domain::port::directory_enrollment::{CloseS01, CloseS01Error, DirectoryEnrollmentFence};
use std::sync::Arc;

pub struct InProcessEnrollmentFence(pub(super) Arc<dyn DirectoryEnrollmentFence>);

#[async_trait]
impl IamEnrollmentFence for InProcessEnrollmentFence {
    async fn confirmed_link(
        &self,
        lookup: LinkLookup,
    ) -> Result<Option<LinkEvidence>, EnrollmentError> {
        let request = iam_domain::port::directory_enrollment::LinkLookup {
            organization_id: lookup.organization_id,
            enrollment_id: lookup.enrollment_id,
            connection_id: lookup.connection_id,
            provider_issuer: lookup.provider_issuer,
            issuer: lookup.issuer,
            subject: lookup.subject,
        };
        Ok(self
            .0
            .confirmed_link(request)
            .await
            .map_err(|_| EnrollmentError::Unavailable)?
            .map(|evidence| LinkEvidence {
                subject_digest: evidence.subject_digest,
                revision: evidence.revision,
            }))
    }

    async fn close_s01(
        &self,
        intent: IamFenceAcknowledgement,
    ) -> Result<IamFenceAcknowledgement, EnrollmentError> {
        let ack = self
            .0
            .close_s01(CloseS01 {
                organization_id: intent.organization_id,
                enrollment_id: intent.enrollment_id,
                intent_fingerprint: intent.intent_fingerprint,
            })
            .await
            .map_err(|error| match error {
                CloseS01Error::Conflict => EnrollmentError::Conflict,
                CloseS01Error::Invalid | CloseS01Error::Unavailable => EnrollmentError::Unavailable,
            })?;
        Ok(IamFenceAcknowledgement {
            organization_id: ack.organization_id,
            enrollment_id: ack.enrollment_id,
            intent_fingerprint: ack.intent_fingerprint,
        })
    }
}

/// Run the same closed request through the provider's registered commands.
pub struct InProcessDirectory(pub(super) work_connect_setup::DirectoryControl);

/// Host-provided capability. Only Hive owns the decision and mapping data.
pub struct ProjectDirectory(pub(super) hive_setup::ProjectAccess);

/// Only Manifesto receives this handle. Both deployments execute the same
/// Hive command and validate the same actor, project and content version.
pub struct ProjectProtection(pub(super) Arc<rustycog::command::GenericCommandService>);

fn unavailable_content() -> rustycog::core::error::DomainError {
    rustycog::core::error::DomainError::internal_error("Protected project unavailable")
}

impl ProjectProtection {
    async fn execute(
        &self,
        scope: manifesto_setup::ProjectScope<'_>,
        operation: hive_setup::ProjectOperation,
    ) -> Result<hive_setup::ProjectResult, rustycog::core::error::DomainError> {
        let command = hive_setup::ProjectCommand::new(hive_setup::ProjectRequest {
            organization: scope.organization,
            project: scope.project,
            revision: scope.revision,
            actor: scope.actor.clone(),
            operation,
        });
        tokio::time::timeout(
            manifesto_setup::PROJECT_CUSTODY_TIMEOUT,
            self.0
                .execute_once(command, rustycog::command::CommandContext::new()),
        )
        .await
        .map_err(|_| unavailable_content())?
        .map_err(|_| unavailable_content())
    }
}

const fn material_purpose(kind: manifesto_setup::MaterialPurpose) -> hive_setup::MaterialPurpose {
    use hive_setup::MaterialPurpose as Stored;
    use manifesto_setup::MaterialPurpose as Project;

    match kind {
        Project::Message => Stored::Message,
        Project::Draft => Stored::Draft,
        Project::AttachmentChunk => Stored::AttachmentChunk,
        Project::AttachmentManifest => Stored::AttachmentManifest,
        Project::SearchIndex => Stored::SearchIndex,
        Project::Embedding => Stored::Embedding,
        Project::Prompt => Stored::Prompt,
        Project::Generated => Stored::Generated,
    }
}

#[async_trait]
impl manifesto_setup::ProjectCustody for ProjectProtection {
    async fn prepare(
        &self,
        scope: manifesto_setup::ProjectScope<'_>,
        record: uuid::Uuid,
        payload: &str,
    ) -> Result<(), rustycog::core::error::DomainError> {
        let action = hive_setup::ProjectOperation::Prepare {
            record,
            payload: payload.to_owned(),
        };
        match self.execute(scope, action).await? {
            hive_setup::ProjectResult::Prepared { record: id }
                if !record.is_nil() && id == record =>
            {
                Ok(())
            }
            _ => Err(unavailable_content()),
        }
    }

    async fn settle(
        &self,
        scope: manifesto_setup::ProjectScope<'_>,
        record: uuid::Uuid,
        committed: bool,
    ) -> Result<(), rustycog::core::error::DomainError> {
        let action = hive_setup::ProjectOperation::Settle { record, committed };
        match self.execute(scope, action).await? {
            hive_setup::ProjectResult::Settled {
                record: id,
                committed: decision,
            } if !record.is_nil() && id == record && decision == committed => Ok(()),
            _ => Err(unavailable_content()),
        }
    }

    async fn recover(
        &self,
        scope: manifesto_setup::ProjectScope<'_>,
        record: uuid::Uuid,
    ) -> Result<String, rustycog::core::error::DomainError> {
        match self
            .execute(scope, hive_setup::ProjectOperation::Recover { record })
            .await?
        {
            hive_setup::ProjectResult::Recovered { payload } => Ok(payload),
            _ => Err(unavailable_content()),
        }
    }

    async fn append(
        &self,
        scope: manifesto_setup::ProjectScope<'_>,
        parts: &[manifesto_setup::MaterialPart<'_>],
    ) -> Result<(), rustycog::core::error::DomainError> {
        let action = hive_setup::ProjectOperation::Append {
            parts: parts
                .iter()
                .map(|part| hive_setup::MaterialPart {
                    record: part.record,
                    purpose: material_purpose(part.purpose),
                    payload: part.payload.to_owned(),
                })
                .collect(),
        };
        match self.execute(scope, action).await? {
            hive_setup::ProjectResult::Appended { records }
                if !records.is_empty()
                    && records.iter().all(|id| !id.is_nil())
                    && records
                        .iter()
                        .copied()
                        .eq(parts.iter().map(|part| part.record)) =>
            {
                Ok(())
            }
            _ => Err(unavailable_content()),
        }
    }

    async fn read_part(
        &self,
        scope: manifesto_setup::ProjectScope<'_>,
        record: uuid::Uuid,
        purpose: manifesto_setup::MaterialPurpose,
    ) -> Result<String, rustycog::core::error::DomainError> {
        let purpose = material_purpose(purpose);
        let action = hive_setup::ProjectOperation::ReadPart { record, purpose };
        match self.execute(scope, action).await? {
            hive_setup::ProjectResult::Part {
                record: id,
                purpose: kind,
                payload,
            } if !record.is_nil() && record == id && purpose == kind => Ok(payload),
            _ => Err(unavailable_content()),
        }
    }

    async fn erase_records(
        &self,
        scope: manifesto_setup::ProjectScope<'_>,
        records: &[uuid::Uuid],
    ) -> Result<usize, rustycog::core::error::DomainError> {
        if records.is_empty() {
            return Ok(0);
        }
        let mut total = 0usize;
        for chunk in records.chunks(64) {
            let action = hive_setup::ProjectOperation::EraseRecords {
                records: chunk.to_vec(),
            };
            match self.execute(scope, action).await? {
                hive_setup::ProjectResult::Erased { count } => {
                    total = total.saturating_add(count);
                }
                _ => return Err(unavailable_content()),
            }
        }
        Ok(total)
    }
}

#[async_trait]
impl manifesto_setup::OrganizationDirectory for ProjectDirectory {
    async fn project_reads(
        &self,
        organization: uuid::Uuid,
        actor: &rustycog::permission::PrincipalRef,
    ) -> Result<Option<std::collections::BTreeSet<uuid::Uuid>>, rustycog::core::error::DomainError>
    {
        self.0
            .reads(hive_setup::ProjectReadQuery {
                organization,
                actor: actor.clone(),
            })
            .await
            .map_err(|_| {
                rustycog::core::error::DomainError::internal_error("Directory decision unavailable")
            })
    }

    async fn project_reads_batch(
        &self,
        organizations: &[uuid::Uuid],
        actor: &rustycog::permission::PrincipalRef,
    ) -> Result<
        std::collections::BTreeMap<uuid::Uuid, std::collections::BTreeSet<uuid::Uuid>>,
        rustycog::core::error::DomainError,
    > {
        if organizations.is_empty() {
            return Ok(std::collections::BTreeMap::new());
        }
        self.0
            .reads_batch(hive_setup::ProjectReadBatchQuery {
                organizations: organizations.to_vec(),
                actor: actor.clone(),
            })
            .await
            .map_err(|_| {
                rustycog::core::error::DomainError::internal_error("Directory decision unavailable")
            })
    }

    async fn decision(
        &self,
        organization: uuid::Uuid,
        actor: &rustycog::permission::PrincipalRef,
        project: Option<uuid::Uuid>,
        action: rustycog::permission::Permission,
    ) -> Result<manifesto_setup::DirectoryVerdict, rustycog::core::error::DomainError> {
        use hive_domain::port::directory::Verdict;
        use manifesto_setup::DirectoryVerdict;
        let result = self
            .0
            .resolve(hive_setup::ProjectDecision {
                organization,
                actor: actor.clone(),
                project,
                action,
            })
            .await
            .map_err(|_| {
                rustycog::core::error::DomainError::internal_error("Directory decision unavailable")
            })?;
        Ok(match result {
            Verdict::Denied => DirectoryVerdict::Denied,
            Verdict::Mapped => DirectoryVerdict::Mapped,
            Verdict::Independent => DirectoryVerdict::Independent,
        })
    }

    async fn is_organization_archived(
        &self,
        organization: uuid::Uuid,
    ) -> Result<bool, rustycog::core::error::DomainError> {
        self.0
            .is_organization_archived(organization)
            .await
            .map_err(|_| {
                rustycog::core::error::DomainError::internal_error(
                    "Organization archive status unavailable",
                )
            })
    }

    async fn list_active_admins(
        &self,
        organization: uuid::Uuid,
    ) -> Result<Vec<manifesto_setup::OrgAdminCandidate>, rustycog::core::error::DomainError> {
        let admins = self.0.list_active_admins(organization).await.map_err(|_| {
            rustycog::core::error::DomainError::internal_error(
                "Organization admins lookup unavailable",
            )
        })?;
        Ok(admins
            .into_iter()
            .map(|c| manifesto_setup::OrgAdminCandidate {
                user_id: c.user_id,
                issuer: c.issuer,
                display_label: c.display_label,
                is_organization_admin: c.is_organization_admin,
            })
            .collect())
    }
}

#[async_trait]
impl DirectoryClient for InProcessDirectory {
    async fn execute(&self, request: &Request) -> Result<Reply, EnrollmentError> {
        use work_connect_setup::DirectoryFailure;
        let input = serde_json::to_value(request)
            .and_then(serde_json::from_value)
            .map_err(|_| EnrollmentError::Unavailable)?;
        let reply = self
            .0
            .execute(input)
            .await
            .map_err(|outcome| match outcome {
                DirectoryFailure::Denied => EnrollmentError::Denied,
                DirectoryFailure::Conflict | DirectoryFailure::Stale => EnrollmentError::Conflict,
                DirectoryFailure::Unavailable
                | DirectoryFailure::Invalid(_)
                | DirectoryFailure::Incomplete(_) => EnrollmentError::Unavailable,
            })?;
        serde_json::to_value(reply)
            .and_then(serde_json::from_value)
            .map_err(|_| EnrollmentError::Unavailable)
    }
}

#[cfg(test)]
mod project_directory_batch_tests {
    use super::ProjectDirectory;
    use manifesto_setup::OrganizationDirectory;
    use rustycog::command::{CommandRegistry, GenericCommandService};
    use rustycog::permission::PrincipalRef;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn project_directory_batch_short_circuits_empty_and_surfaces_unavailable_command() {
        let commands = Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new())));
        let dir = ProjectDirectory(hive_setup::ProjectAccess::new(commands));
        let actor = PrincipalRef::new("https://iam.test", Uuid::new_v4()).expect("actor");
        let empty = dir
            .project_reads_batch(&[], &actor)
            .await
            .expect("empty batch");
        assert_eq!(empty.keys().next(), None);
        assert!(dir
            .project_reads_batch(&[Uuid::new_v4()], &actor)
            .await
            .is_err());
    }
}
