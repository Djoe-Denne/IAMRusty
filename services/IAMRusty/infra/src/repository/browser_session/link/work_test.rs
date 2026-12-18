use super::{
    storage, BrowserLinkRecency, ConsumedOAuthTransaction, Context, Error,
    PostgresBrowserSessionStore,
};
use crate::repository::{browser_session::statement, SeaOrmWorkConnectionRepository};
use iam_domain::{
    entity::{oauth_transaction::OAuthOperation, work_connection::TestOutcome},
    port::{browser_link::WorkTestStart, repository::work_connection::WriteError},
};
use rustycog::permission::PrincipalRef;
use sea_orm::ConnectionTrait;
use uuid::Uuid;

impl PostgresBrowserSessionStore {
    pub(super) async fn pending_test(
        &self,
        context: &Context,
        test_id: Uuid,
    ) -> Result<WorkTestStart, Error> {
        let principal = PrincipalRef::new(context.session.issuer.clone(), context.user_id)
            .map_err(|_| Error::SessionUnavailable)?;
        let catalogue = self.work_connections.as_deref().ok_or(Error::Unavailable)?;
        let (binding, provider) = SeaOrmWorkConnectionRepository::pending_browser_test(
            &context.tx,
            catalogue,
            &principal,
            test_id,
        )
        .await
        .map_err(|error| match error {
            WriteError::Refused(_) => Error::FlowUnavailable,
            WriteError::Unavailable => Error::Unavailable,
        })?;
        let epoch = context
            .session
            .auth_epoch
            .as_deref()
            .ok_or(Error::SessionUnavailable)?;
        Ok(WorkTestStart {
            provider,
            binding: binding.browser_digest(&context.session.reference_hash, epoch),
            expires_at: binding
                .expires_at()
                .min(context.session.expires_at.timestamp())
                .min(context.session.idle_expires_at.timestamp()),
        })
    }

    pub(super) async fn validate_or_record_test(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        outcome: Option<TestOutcome>,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(), Error> {
        let OAuthOperation::Test { test_id } = *consumed.operation() else {
            return Err(Error::FlowUnavailable);
        };
        let context = self.link_context(reference, policy, None).await?;
        let start = self.pending_test(&context, test_id).await?;
        if consumed.provider() != &start.provider
            || consumed.browser_flow_hash() != Some(start.binding)
            || consumed.expires_at() > start.expires_at
            || consumed.expires_at() <= chrono::Utc::now().timestamp()
        {
            return Err(Error::FlowUnavailable);
        }
        if let Some(result) = outcome {
            let inserted = context
                .tx
                .execute_raw(statement(
                    "INSERT INTO iam_work_connection_test_results(test_id,passed)
                 SELECT $1,$2 WHERE clock_timestamp() < to_timestamp($3::bigint)
                 ON CONFLICT (test_id) DO NOTHING",
                    vec![
                        test_id.into(),
                        (result == TestOutcome::Passed).into(),
                        consumed.expires_at().into(),
                    ],
                ))
                .await
                .map_err(storage)?;
            if inserted.rows_affected() != 1 {
                return Err(Error::FlowUnavailable);
            }
        }
        self.commit_link_context(context).await
    }
}
