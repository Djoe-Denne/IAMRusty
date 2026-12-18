use async_trait::async_trait;
use hive_domain::port::work_connection::{
    IamWorkConnectionClient, WorkError, WorkReply, WorkRequest,
};
use iam_application::command::work_connection::administration::{
    AdministrationError, WorkAdministration,
};
use rustycog::permission::PrincipalRef;
use uuid::Uuid;

pub struct InProcessWorkAdministration(pub WorkAdministration);

#[async_trait]
impl IamWorkConnectionClient for InProcessWorkAdministration {
    async fn dispatch(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
        correlation_id: Uuid,
        request: &WorkRequest,
    ) -> Result<WorkReply, WorkError> {
        // Apply the same closed request and response projections as the wire
        // adapter, without an HTTP listener, bearer or workload secret.
        let input = serde_json::to_value(request)
            .and_then(serde_json::from_value)
            .map_err(|_| WorkError::Invalid)?;
        let result = self
            .0
            .execute(organization, actor, correlation_id, input)
            .await
            .map_err(|error| match error {
                AdministrationError::Invalid => WorkError::Invalid,
                AdministrationError::Forbidden => WorkError::Forbidden,
                AdministrationError::NotFound => WorkError::NotFound,
                AdministrationError::Conflict => WorkError::Conflict,
                AdministrationError::Unavailable => WorkError::Unavailable,
            })?;
        serde_json::to_value(result)
            .and_then(serde_json::from_value)
            .map_err(|_| WorkError::Unavailable)
    }
}
