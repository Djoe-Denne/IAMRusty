//! Map Hive's private close port to the same writer capability used by IAM HTTP.

use async_trait::async_trait;
use hive_domain::port::{
    repository::directory_enrollment::{EnrollmentError, IamFenceAcknowledgement},
    service::directory_enrollment::IamEnrollmentFence,
};
use iam_domain::port::directory_enrollment::{CloseS01, CloseS01Error, DirectoryEnrollmentFence};
use std::sync::Arc;

pub struct InProcessEnrollmentFence(pub(super) Arc<dyn DirectoryEnrollmentFence>);

#[async_trait]
impl IamEnrollmentFence for InProcessEnrollmentFence {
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
