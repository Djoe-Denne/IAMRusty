use iam_domain::{
    entity::{provider::Provider, work_connection::EntryAdmission},
    port::browser_session::{
        BrowserGrant, BrowserOperation, BrowserSessionError, EnterpriseSelection, EnterpriseStart,
    },
    port::repository::work_connection::WorkConnectionRepository,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use uuid::Uuid;

use super::{decode_hash, statement, unavailable, PostgresBrowserSessionStore, StateRow};
use crate::repository::work_connection::SeaOrmWorkConnectionRepository;

impl PostgresBrowserSessionStore {
    pub(super) async fn begin_work_provider_flow(
        &self,
        grant: &BrowserGrant,
        selection: EnterpriseSelection,
        return_to: &str,
    ) -> Result<EnterpriseStart, BrowserSessionError> {
        if grant.operation != BrowserOperation::EnterpriseStart {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let catalogue = self
            .work_connections
            .as_ref()
            .ok_or(BrowserSessionError::FlowUnavailable)?;
        let organization = SeaOrmWorkConnectionRepository::new(self.writer.clone())
            .organization_for_entry_reference(selection.entry_digest)
            .await
            .map_err(|_| BrowserSessionError::Unavailable)?
            .ok_or(BrowserSessionError::FlowUnavailable)?;
        let (slot, provider) = catalogue
            .browser_slot(organization, selection.connection_id)
            .map_err(|_| BrowserSessionError::FlowUnavailable)?;
        let tx = self.transaction().await?;
        let pending = self
            .locked_state(
                &tx,
                &grant.reference_hash,
                BrowserOperation::EnterpriseStart,
            )
            .await?;
        let flow_hash =
            decode_hash(&pending.reference_hash).ok_or(BrowserSessionError::Unavailable)?;
        let admission = SeaOrmWorkConnectionRepository::capture_entry_admission(
            &tx,
            slot,
            selection.entry_digest,
        )
        .await
        .map_err(|_| BrowserSessionError::Unavailable)?
        .ok_or(BrowserSessionError::FlowUnavailable)?;
        self.lock_login_generation(&tx, &pending).await?;
        let snapshot =
            serde_json::to_string(&admission).map_err(|_| BrowserSessionError::Unavailable)?;
        tx.execute_raw(statement(
            "INSERT INTO iam_browser_work_attempts
                (reference_hash, organization_id, entry_reference_id, connection_id, admission)
             VALUES ($1,$2,$3,$4,$5)",
            vec![
                pending.reference_hash.clone().into(),
                organization.into(),
                admission.reference_id.into(),
                selection.connection_id.into(),
                snapshot.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='provider_pending', return_to=$2, work_bound=true
             WHERE reference_hash=$1",
            vec![pending.reference_hash.into(), return_to.into()],
        ))
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(EnterpriseStart {
            provider: provider.clone(),
            flow_hash,
        })
    }

    // The caller holds the browser state row lock. The reference and policy
    // locks must survive until that writer transaction commits.
    pub(super) async fn verified_work_provider(
        &self,
        tx: &DatabaseTransaction,
        state: &StateRow,
    ) -> Result<Option<Provider>, BrowserSessionError> {
        if !state.work_bound {
            return Ok(None);
        }
        let catalogue = self
            .work_connections
            .as_ref()
            .ok_or(BrowserSessionError::FlowUnavailable)?;
        let attempt = tx
            .query_one_raw(statement(
                "SELECT organization_id, entry_reference_id, connection_id, admission
                 FROM iam_browser_work_attempts WHERE reference_hash=$1 FOR UPDATE",
                vec![state.reference_hash.clone().into()],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(BrowserSessionError::FlowUnavailable)?;
        let organization: Uuid = attempt
            .try_get("", "organization_id")
            .map_err(unavailable)?;
        let reference: Uuid = attempt
            .try_get("", "entry_reference_id")
            .map_err(unavailable)?;
        let connection: Uuid = attempt.try_get("", "connection_id").map_err(unavailable)?;
        let snapshot: String = attempt.try_get("", "admission").map_err(unavailable)?;
        let captured: EntryAdmission =
            serde_json::from_str(&snapshot).map_err(|_| BrowserSessionError::Unavailable)?;
        if captured.reference_id != reference {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let (slot, provider) = catalogue
            .browser_slot(organization, connection)
            .map_err(|_| BrowserSessionError::FlowUnavailable)?;
        if !SeaOrmWorkConnectionRepository::check_entry_admission(tx, slot, captured)
            .await
            .map_err(|_| BrowserSessionError::Unavailable)?
        {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        Ok(Some(provider.clone()))
    }
}
