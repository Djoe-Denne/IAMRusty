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
