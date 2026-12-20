//! A private transactional outbox for the custody writer. A reservation
//! expires only while its project transaction has not committed.
use async_trait::async_trait;
use manifesto_application::ApplicationError;
use manifesto_domain::{DomainError, Project, ProjectPublication, ProjectPublicationOutbox};
use rustycog::permission::PrincipalRef;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TryGetable,
};
use std::sync::Arc;
use uuid::Uuid;

pub struct ProjectPublicationWriter(pub Arc<DatabaseConnection>);

fn unavailable<T>(_: T) -> DomainError {
    DomainError::internal_error("Custody publication writer unavailable")
}

pub(crate) async fn confirm(
    tx: &DatabaseTransaction,
    project: &Project,
) -> Result<(), ApplicationError> {
    let Some(key) = project.protected else {
        return Ok(());
    };
    if key.revision != project.revision {
        // Lifecycle changes retain an already committed content revision.
        return Ok(());
    }
    let result = tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE manifesto_custody_deliveries SET committed=true, due_at=clock_timestamp()+interval '10 seconds'
         WHERE record_id=$1 AND organization_id=$2 AND project_id=$3 AND revision=$4
           AND committed IS NULL AND due_at>clock_timestamp()",
        [key.record.into(), project.owner_id.into(), project.id.into(), key.revision.into()],
    )).await.map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(ApplicationError::Conflict(
            "Project preparation expired or changed".into(),
        ));
    }
    Ok(())
}

fn field<T: TryGetable>(row: &QueryResult, column: &str) -> Result<T, DomainError> {
    row.try_get("", column).map_err(unavailable)
}

fn delivery(row: &QueryResult) -> Result<(ProjectPublication, bool), DomainError> {
    let issuer: String = field(row, "actor_issuer")?;
    let actor = PrincipalRef::new(issuer, field(row, "actor_subject")?).map_err(unavailable)?;
    let write = ProjectPublication {
        organization: field(row, "organization_id")?,
        project: field(row, "project_id")?,
        revision: field(row, "revision")?,
        record: field(row, "record_id")?,
        actor,
    };
    Ok((write, field(row, "committed")?))
}

#[async_trait]
impl ProjectPublicationOutbox for ProjectPublicationWriter {
    async fn reserve_publication(&self, write: &ProjectPublication) -> Result<(), DomainError> {
        self.0
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO manifesto_custody_deliveries
             (record_id,organization_id,project_id,revision,actor_issuer,actor_subject)
             VALUES ($1,$2,$3,$4,$5,$6)",
                [
                    write.record.into(),
                    write.organization.into(),
                    write.project.into(),
                    write.revision.into(),
                    write.actor.issuer.clone().into(),
                    write.actor.subject.into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn discard_uncommitted(&self, record: Uuid) -> Result<bool, DomainError> {
        let changed = self.0.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE manifesto_custody_deliveries SET committed=false, due_at=clock_timestamp()+interval '10 seconds'
             WHERE record_id=$1 AND committed IS NULL",
            [record.into()],
        )).await.map_err(unavailable)?;
        Ok(changed.rows_affected() == 1)
    }

    async fn due_publications(&self) -> Result<Vec<(ProjectPublication, bool)>, DomainError> {
        // A single statement arbitrates expiry against confirm(). The writer
        // lock is released before either transport is called.
        self.0
            .query_all_raw(Statement::from_string(
                DbBackend::Postgres,
                "WITH due AS (
                SELECT record_id FROM manifesto_custody_deliveries WHERE due_at<=clock_timestamp()
                ORDER BY due_at,record_id LIMIT 4 FOR UPDATE SKIP LOCKED
             )
             UPDATE manifesto_custody_deliveries d
             SET committed=coalesce(d.committed,false), due_at=clock_timestamp()+interval '1 minute'
             FROM due WHERE d.record_id=due.record_id RETURNING d.*",
            ))
            .await
            .map_err(unavailable)?
            .into_iter()
            .map(|row| delivery(&row))
            .collect()
    }

    async fn acknowledge_publication(
        &self,
        record: Uuid,
        committed: bool,
    ) -> Result<(), DomainError> {
        self.0
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "DELETE FROM manifesto_custody_deliveries WHERE record_id=$1 AND committed=$2",
                [record.into(), committed.into()],
            ))
            .await
            .map_err(unavailable)?;
        Ok(())
    }
}
