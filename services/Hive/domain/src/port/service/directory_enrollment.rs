//! Hive-owned outbound capability for the private IAM S01 fence.

use async_trait::async_trait;

use crate::port::directory::{LinkEvidence, LinkLookup};
use crate::port::repository::directory_enrollment::{EnrollmentError, IamFenceAcknowledgement};

/// Close the exact durable IAM latch, without forwarding browser credentials.
#[async_trait]
pub trait IamEnrollmentFence: Send + Sync {
    /// The successful reply is the tuple committed at IAM's writer.
    async fn close_s01(
        &self,
        intent: IamFenceAcknowledgement,
    ) -> Result<IamFenceAcknowledgement, EnrollmentError>;

    /// Fetch current issuer-qualified link evidence under the committed latch.
    async fn confirmed_link(
        &self,
        lookup: LinkLookup,
    ) -> Result<Option<LinkEvidence>, EnrollmentError>;
}
