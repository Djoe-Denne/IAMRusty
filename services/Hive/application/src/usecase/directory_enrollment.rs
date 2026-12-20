//! Internal resume of a durable reservation and retrieval of IAM-owned link evidence.

use hive_domain::port::{
    repository::directory_enrollment::{
        DirectoryEnrollmentRepository, EnrollmentError, EnrollmentPhase, EnrollmentReceipt,
        IamFenceAcknowledgement,
    },
    service::directory_enrollment::IamEnrollmentFence,
};
use std::{sync::Arc, time::Duration};

const RESUME_TIMEOUT: Duration = Duration::from_secs(25);

/// Resumes only the exact tuple already reserved on Hive's writer.
pub struct DirectoryEnrollmentCoordinator {
    pub(super) writer: Arc<dyn DirectoryEnrollmentRepository>,
    pub(super) iam: Arc<dyn IamEnrollmentFence>,
}

impl DirectoryEnrollmentCoordinator {
    #[must_use]
    pub fn new(
        writer: Arc<dyn DirectoryEnrollmentRepository>,
        iam: Arc<dyn IamEnrollmentFence>,
    ) -> Self {
        Self { writer, iam }
    }

    /// Reconcile a previously reserved tuple, without taking any new authority.
    ///
    /// # Errors
    /// Refuses unreserved or changed intents, and leaves uncertain closes Pending.
    pub async fn resume(
        &self,
        expected: IamFenceAcknowledgement,
    ) -> Result<EnrollmentReceipt, EnrollmentError> {
        tokio::time::timeout(RESUME_TIMEOUT, self.resume_once(expected))
            .await
            .map_err(|_| EnrollmentError::Unavailable)?
    }

    async fn resume_once(
        &self,
        expected: IamFenceAcknowledgement,
    ) -> Result<EnrollmentReceipt, EnrollmentError> {
        let original = self.writer.pending_enrollment(expected).await?;
        if original.fence != expected {
            return Err(EnrollmentError::Conflict);
        }
        if original.phase == EnrollmentPhase::IamFenced {
            return Ok(original);
        }
        // The writer's read is over before reaching the peer.
        let ack = self.iam.close_s01(original.fence).await?;
        if ack != original.fence {
            return Err(EnrollmentError::Conflict);
        }
        self.writer.acknowledge_iam_fence(ack).await
    }
}
