use super::{
    history, lock_scope, storage, writer_time, Lookup, Refusal, SeaOrmWorkConnectionRepository,
    WriteError, CONNECTION_LOCK,
};
use crate::repository::browser_session::statement;
use iam_application::usecase::work_connection::WorkConnectionCatalogue;
use iam_domain::entity::{provider::Provider, work_connection::TestBinding};
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use uuid::Uuid;

impl SeaOrmWorkConnectionRepository {
    pub(crate) async fn pending_browser_test(
        tx: &DatabaseTransaction,
        catalogue: &WorkConnectionCatalogue,
        principal: &PrincipalRef,
        test_id: Uuid,
    ) -> Result<(TestBinding, Provider), WriteError> {
        let (org, connection) = Self::lock_browser_admin_test(tx, test_id).await?;
        let (slot, provider) = catalogue.browser_slot(org, connection)?;
        let current = history::load(tx, slot.registration, Lookup::Current)
            .await?
            .ok_or(Refusal::InvalidTest)?;
        let binding = current.policy.browser_test_binding(
            slot,
            principal,
            test_id,
            writer_time(tx).await?,
        )?;
        Ok((binding, provider.clone()))
    }

    /// Keep the organization's fence through the Test state or result write.
    pub(crate) async fn lock_browser_admin_test(
        tx: &DatabaseTransaction,
        test_id: Uuid,
    ) -> Result<(Uuid, Uuid), WriteError> {
        // The start record and the connection reservation are immutable.
        let row = tx
            .query_one_raw(statement(
                "SELECT c.organization_id,c.connection_id FROM iam_work_connection_history h
             JOIN iam_work_connections c USING(connection_id) WHERE h.test_id=$1",
                vec![test_id.into()],
            ))
            .await
            .map_err(storage)?
            .ok_or(Refusal::InvalidTest)?;
        let org = row.try_get("", "organization_id").map_err(storage)?;
        let connection = row.try_get("", "connection_id").map_err(storage)?;
        super::enrollment::require_open(tx, org).await?;
        lock_scope(tx, CONNECTION_LOCK, connection).await?;
        // Recheck the exact Test-to-organization evidence under the gate.
        // The caller keeps this transaction through the reservation or result.
        if tx
            .query_one_raw(statement(
                "SELECT 1 FROM iam_work_connection_history h
                 JOIN iam_work_connections c USING(connection_id)
                 WHERE h.test_id=$1 AND c.organization_id=$2 AND c.connection_id=$3
                   AND NOT EXISTS (SELECT 1 FROM iam_work_connection_test_results
                                   WHERE test_id=$1)",
                vec![test_id.into(), org.into(), connection.into()],
            ))
            .await
            .map_err(storage)?
            .is_none()
        {
            return Err(Refusal::InvalidTest.into());
        }
        Ok((org, connection))
    }
}
