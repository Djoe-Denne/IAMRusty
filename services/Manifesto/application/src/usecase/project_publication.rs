//! Deliver the project writer's decision without holding a SQL lock over a peer call.
use crate::ApplicationError;
use manifesto_domain::{ProjectCustody, ProjectPublication, ProjectPublicationOutbox};
use std::sync::Arc;

#[derive(Clone)]
pub struct ProjectPublications {
    writer: Arc<dyn ProjectPublicationOutbox>,
    pub(super) custody: Arc<dyn ProjectCustody>,
}

impl ProjectPublications {
    #[must_use]
    pub fn new(
        writer: Arc<dyn ProjectPublicationOutbox>,
        custody: Arc<dyn ProjectCustody>,
    ) -> Self {
        Self { writer, custody }
    }

    pub(super) async fn prepare(
        &self,
        write: &ProjectPublication,
        payload: &str,
    ) -> Result<(), ApplicationError> {
        self.writer.reserve_publication(write).await?;
        if self
            .custody
            .prepare(write.scope(), write.record, payload)
            .await
            .is_err()
        {
            self.cancel(write).await;
            return Err(ApplicationError::ProtectedContentUnavailable);
        }
        Ok(())
    }

    pub(super) async fn cancel(&self, write: &ProjectPublication) {
        // A failed COMMIT acknowledgement does not prove rollback. Only a
        // conditional transition on the writer can authorize cancellation.
        if matches!(
            self.writer.discard_uncommitted(write.record).await,
            Ok(true)
        ) {
            let _ = self.deliver(write, false).await;
        }
    }

    pub(super) async fn deliver(
        &self,
        write: &ProjectPublication,
        committed: bool,
    ) -> Result<(), ApplicationError> {
        self.custody
            .settle(write.scope(), write.record, committed)
            .await
            .map_err(|_| ApplicationError::ProtectedContentUnavailable)?;
        // Losing this acknowledgement can only replay the identical receipt.
        self.writer
            .acknowledge_publication(write.record, committed)
            .await?;
        Ok(())
    }

    /// Retry a bounded batch of decisions, including timeouts before the writer commit.
    ///
    /// # Errors
    /// A failed claim or delivery remains recoverable on the writer. Independent
    /// receipts in the same batch still get a delivery attempt.
    pub async fn reconcile(&self) -> Result<(), ApplicationError> {
        let mut result = Ok(());
        for (write, committed) in self.writer.due_publications().await? {
            if let Err(error) = self.deliver(&write, committed).await {
                result = Err(error);
            }
        }
        result
    }
}
