use super::{
    attempt::{self, Attempt},
    business, crypto, session_error, BrowserLinkRecency, BrowserLinkStart, BrowserOperation,
    Context, EnterpriseSelection, Error, PostgresBrowserSessionStore, WorkLinkPreview,
};
use crate::repository::SeaOrmWorkConnectionRepository;
use iam_domain::{
    entity::{provider::Provider, work_connection::EntryAdmission},
    port::repository::work_connection::WorkConnectionRepository,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Only the verified identity binding is staged. No upstream credential is retained.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PreparedWorkLink {
    pub connection_id: Uuid,
    pub provider: String,
    pub subject: String,
}

impl PostgresBrowserSessionStore {
    pub(super) async fn begin_work_link(
        &self,
        reference: &str,
        proof: &str,
        selection: EnterpriseSelection,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<(BrowserLinkStart, Provider), Error> {
        self.cleanup()
            .await
            .map_err(|error| session_error(&error))?;
        let catalogue = self.work_connections.as_ref().ok_or(Error::Unavailable)?;
        let org = SeaOrmWorkConnectionRepository::new(self.writer.clone())
            .organization_for_entry_reference(selection.entry_digest)
            .await
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::FlowUnavailable)?;
        let (slot, provider) = catalogue
            .browser_slot(org, selection.connection_id)
            .map_err(|_| Error::FlowUnavailable)?;
        let context = self
            .authorized_link_context(
                BrowserOperation::EnterpriseLinkStart,
                reference,
                proof,
                policy,
            )
            .await?;
        let admission = SeaOrmWorkConnectionRepository::capture_entry_admission(
            &context.tx,
            slot,
            selection.entry_digest,
        )
        .await
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::FlowUnavailable)?;
        let snapshot = serde_json::to_string(&admission).map_err(|_| Error::Unavailable)?;
        let start = attempt::create(&context, provider.as_str(), Some(snapshot)).await?;
        self.commit_link_context(context).await?;
        Ok((start, provider.clone()))
    }

    pub(super) async fn verify_work_link(
        &self,
        context: &Context,
        attempt: &Attempt,
    ) -> Result<WorkLinkPreview, Error> {
        let snapshot = attempt
            .work_admission
            .as_deref()
            .ok_or(Error::FlowUnavailable)?;
        let admission: EntryAdmission =
            serde_json::from_str(snapshot).map_err(|_| Error::Unavailable)?;
        let registration = admission.policy.registration();
        let catalogue = self.work_connections.as_ref().ok_or(Error::Unavailable)?;
        let (slot, provider) = catalogue
            .browser_slot(registration.organization_id, registration.connection_id)
            .map_err(|_| Error::FlowUnavailable)?;
        if provider.as_str() != attempt.provider {
            return Err(Error::FlowUnavailable);
        }
        let current = SeaOrmWorkConnectionRepository::admitted_policy(&context.tx, slot, admission)
            .await
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::FlowUnavailable)?;
        Ok(WorkLinkPreview {
            connection_id: registration.connection_id,
            attempt_id: attempt.id,
            label: current
                .active()
                .ok_or(Error::FlowUnavailable)?
                .label()
                .to_owned(),
        })
    }

    pub(super) async fn prepare_work_link(
        &self,
        context: Context,
        attempt: &Attempt,
        reference: &str,
        transaction: Uuid,
        subject: String,
    ) -> Result<(), Error> {
        let connection_id = self
            .verify_work_link(&context, attempt)
            .await?
            .connection_id;
        if let Err(error) = business::check_work(&context, &attempt.provider, &subject).await {
            if error == Error::ProviderAlreadyLinked {
                attempt::fail(&context, attempt.id, &error).await?;
                self.commit_link_context(context).await?;
            }
            return Err(error);
        }
        let value = PreparedWorkLink {
            connection_id,
            provider: attempt.provider.clone(),
            subject,
        };
        crypto::prepare(&context, attempt, reference, transaction, &value).await?;
        self.commit_link_context(context).await
    }
}
