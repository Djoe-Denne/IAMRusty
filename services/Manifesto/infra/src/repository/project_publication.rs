//! A private transactional outbox for the custody writer. A reservation
//! expires only while its project transaction has not committed.
use async_trait::async_trait;
use manifesto_application::ApplicationError;
use manifesto_domain::{DomainError, Project, ProjectPublication, ProjectPublicationOutbox};
use rustycog::permission::PrincipalRef;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TransactionTrait as _, TryGetable,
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
        let txn = self.0.begin().await.map_err(unavailable)?;
        tenant_vault::set_org_scope(&txn, write.organization)
            .await
            .map_err(unavailable)?;
        txn.execute_raw(Statement::from_sql_and_values(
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
        txn.commit().await.map_err(unavailable)?;
        Ok(())
    }

    async fn discard_uncommitted(&self, record: Uuid) -> Result<bool, DomainError> {
        if record.is_nil() {
            return Ok(false);
        }
        let txn = self.0.begin().await.map_err(unavailable)?;
        tenant_vault::set_rls_setting(&txn, "app.current_record_id", &record.to_string())
            .await
            .map_err(unavailable)?;
        let changed = txn
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE manifesto_custody_deliveries SET committed=false, due_at=clock_timestamp()+interval '10 seconds'
                 WHERE record_id=$1 AND committed IS NULL",
                [record.into()],
            ))
            .await
            .map_err(unavailable)?;
        txn.commit().await.map_err(unavailable)?;
        Ok(changed.rows_affected() == 1)
    }

    async fn due_publications(&self) -> Result<Vec<(ProjectPublication, bool)>, DomainError> {
        // Claims up to 4 due outbox deliveries via the narrow SECURITY DEFINER
        // helper so `manifesto_app` (NOBYPASSRLS) can reconcile pending custody
        // settlements without bypassing RLS on any other table.
        self.0
            .query_all_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT * FROM public.claim_due_manifesto_custody_deliveries()",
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
        if record.is_nil() {
            return Ok(());
        }
        let txn = self.0.begin().await.map_err(unavailable)?;
        tenant_vault::set_rls_setting(&txn, "app.current_record_id", &record.to_string())
            .await
            .map_err(unavailable)?;
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM manifesto_custody_deliveries WHERE record_id=$1 AND committed=$2",
            [record.into(), committed.into()],
        ))
        .await
        .map_err(unavailable)?;
        txn.commit().await.map_err(unavailable)?;
        Ok(())
    }
}

#[cfg(test)]
mod scoped_rls_tests {
    use super::ProjectPublicationWriter;
    use manifesto_domain::{ProjectPublication, ProjectPublicationOutbox};
    use rustycog::permission::PrincipalRef;
    use sea_orm::{DbBackend, MockDatabase, MockExecResult};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn publication_writer_scopes_reserve_discard_ack_and_claims_due(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let org = Uuid::new_v4();
        let proj = Uuid::new_v4();
        let rec = Uuid::new_v4();
        let sub = Uuid::new_v4();
        let pub_item = ProjectPublication {
            organization: org,
            project: proj,
            revision: 1,
            record: rec,
            actor: PrincipalRef::new("https://iam.test", sub)?,
        };
        let rls = |v: String| {
            vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(v),
            )])]
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([rls(org.to_string())])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_results([rls(rec.to_string())])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_results([rls(rec.to_string())])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_results([vec![BTreeMap::from([
                ("organization_id".to_owned(), sea_orm::Value::from(org)),
                ("project_id".to_owned(), sea_orm::Value::from(proj)),
                ("revision".to_owned(), sea_orm::Value::from(1_i64)),
                ("record_id".to_owned(), sea_orm::Value::from(rec)),
                (
                    "actor_issuer".to_owned(),
                    sea_orm::Value::from("https://iam.test".to_owned()),
                ),
                ("actor_subject".to_owned(), sea_orm::Value::from(sub)),
                ("committed".to_owned(), sea_orm::Value::from(true)),
            ])]])
            .into_connection();
        let writer = ProjectPublicationWriter(Arc::new(db));
        writer.reserve_publication(&pub_item).await?;
        assert!(!writer.discard_uncommitted(Uuid::nil()).await?);
        assert!(writer.discard_uncommitted(rec).await?);
        writer.acknowledge_publication(Uuid::nil(), true).await?;
        writer.acknowledge_publication(rec, true).await?;
        let due = writer.due_publications().await?;
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].0.record, rec);
        Ok(())
    }
}
