//! Serialize local grant changes with directory approval. No network I/O in a transaction.
use super::{
    decode_receipt, lock_grant, lock_organization, read_reservation, reserve, unavailable,
    EnrollmentError as Error, EnrollmentPhase, EnrollmentRequest, WriterAdministration,
};
use async_trait::async_trait;
use hive_domain::port::{
    directory::{
        Access, Association, Managed, Management, Mapping, RecoveryTarget, Rule, RuleChange,
        TargetEvidence,
    },
    repository::directory_enrollment::DirectoryPolicyRepository,
};
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, QueryResult, Statement, Value};
use uuid::Uuid;

fn query(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

fn principal(org: Uuid, actor: &PrincipalRef) -> Vec<Value> {
    vec![
        org.into(),
        actor.issuer.clone().into(),
        actor.subject.into(),
    ]
}

fn rule(row: &QueryResult) -> Result<Rule, Error> {
    let revision: i64 = row.try_get("", "revision").map_err(unavailable)?;
    let name: String = row.try_get("", "permission").map_err(unavailable)?;
    Ok(Rule {
        id: row.try_get("", "id").map_err(unavailable)?,
        revision: u64::try_from(revision).map_err(unavailable)?,
        confirmed: row.try_get("", "enabled").map_err(unavailable)?,
        mapping: Mapping {
            group_id: row.try_get("", "group_id").map_err(unavailable)?,
            project_id: row.try_get("", "project_id").map_err(unavailable)?,
            access: match name.as_str() {
                "read" => Access::Read,
                "write" => Access::Write,
                _ => return Err(Error::Unavailable),
            },
        },
    })
}

async fn change_rule(
    tx: &DatabaseTransaction,
    actor: &PrincipalRef,
    org: Uuid,
    revision: u64,
    change: RuleChange,
) -> Result<Rule, Error> {
    let sql = match change {
        RuleChange::Preview(mapping) => {
            if mapping.group_id.is_nil() || mapping.project_id.is_some_and(|id| id.is_nil()) {
                return Err(Error::Conflict);
            }
            let mut values = principal(org, actor);
            values.extend([
                Uuid::new_v4().into(),
                mapping.group_id.into(),
                mapping.project_id.into(),
                mapping.access.name().into(),
                i64::try_from(revision).map_err(unavailable)?.into(),
            ]);
            query("INSERT INTO hive_directory_rules
                (organization_id,actor_issuer,actor_subject,id,group_id,project_id,permission,revision)
                VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
                RETURNING id,group_id,project_id,permission,revision,false AS enabled", values)
        }
        RuleChange::Confirm(id) => {
            let mut values = principal(org, actor);
            values.extend([
                id.into(),
                i64::try_from(revision).map_err(unavailable)?.into(),
            ]);
            query("UPDATE hive_directory_rules SET confirmed_at=COALESCE(confirmed_at,clock_timestamp())
                WHERE organization_id=$1 AND actor_issuer=$2 AND actor_subject=$3 AND id=$4
                  AND revision=$5 AND revoked_at IS NULL
                  AND previewed_at>clock_timestamp()-interval '5 minutes'
                RETURNING id,group_id,project_id,permission,revision,true AS enabled", values)
        }
        RuleChange::Revoke(id) => query(
            "UPDATE hive_directory_rules SET revoked_at=COALESCE(revoked_at,clock_timestamp())
             WHERE organization_id=$1 AND id=$2
             RETURNING id,group_id,project_id,permission,revision,false AS enabled",
            vec![org.into(), id.into()],
        ),
    };
    let row = tx
        .query_one_raw(sql)
        .await
        .map_err(unavailable)?
        .ok_or(Error::Conflict)?;
    rule(&row)
}

#[async_trait]
impl DirectoryPolicyRepository for WriterAdministration {
    async fn management(&self, org: Uuid) -> Result<Management, Error> {
        if org.is_nil() {
            return Ok(Management::Missing);
        }
        let scoped =
            crate::repository::organization_repository::begin_org_read_txn(self.0.as_ref(), org)
                .await
                .map_err(unavailable)?;
        let row = scoped
            .transaction()
            .query_one_raw(query(
                "SELECT o.directory_managed,e.enrollment_id,e.intent_fingerprint,e.phase,
                 e.profile_id,e.binding_id,b.receipt::text AS receipt
             FROM organizations o LEFT JOIN hive_directory_enrollments e ON e.organization_id=o.id
             LEFT JOIN hive_directory_bindings b ON b.organization_id=o.id WHERE o.id=$1",
                vec![org.into()],
            ))
            .await
            .map_err(unavailable);
        let row = match row {
            Ok(row) => {
                scoped.commit().await.map_err(unavailable)?;
                row
            }
            Err(err) => {
                let _ = scoped.rollback().await;
                return Err(err);
            }
        };
        let Some(row) = row else {
            return Ok(Management::Missing);
        };
        let managed: Option<bool> = row.try_get("", "directory_managed").map_err(unavailable)?;
        let receipt: Option<String> = row.try_get("", "receipt").map_err(unavailable)?;
        let id: Option<Uuid> = row.try_get("", "enrollment_id").map_err(unavailable)?;
        match (managed, id, receipt) {
            (Some(false), None, None) => Ok(Management::Local),
            (None, Some(enrollment_id), None) => Ok(Management::Pending(
                hive_domain::port::directory::Reservation {
                    enrollment_id,
                    profile_id: row.try_get("", "profile_id").map_err(unavailable)?,
                    binding_id: row.try_get("", "binding_id").map_err(unavailable)?,
                },
            )),
            (Some(true), Some(_), Some(json)) => {
                let receipt: Managed = serde_json::from_str(&json).map_err(unavailable)?;
                let source = receipt.binding.scope;
                let durable = decode_receipt(&row, org)?;
                if !receipt.binding.enabled
                    || source.organization != org
                    || durable.phase != EnrollmentPhase::IamFenced
                    || durable.fence.enrollment_id != receipt.intent.enrollment_id
                    || durable.fence.intent_fingerprint != receipt.intent.intent_fingerprint
                    || source.source
                        != row.try_get::<Uuid>("", "profile_id").map_err(unavailable)?
                    || source.population
                        != row.try_get::<Uuid>("", "binding_id").map_err(unavailable)?
                {
                    return Err(Error::Unavailable);
                }
                Ok(Management::Managed(receipt))
            }
            _ => Err(Error::Denied),
        }
    }

    async fn finish(
        &self,
        actor: &PrincipalRef,
        request: EnrollmentRequest,
        receipt: &Managed,
    ) -> Result<(), Error> {
        let org = request.organization_id;
        let scope = receipt.binding.scope;
        if scope.organization != org
            || scope.source != request.profile_id
            || scope.population != request.binding_id
            || request.enrollment_id != receipt.intent.enrollment_id
            || request.expected_revision != 0
            || !receipt.binding.enabled
            || receipt.binding.config != 1
            || receipt.binding.epoch != 1
        {
            return Err(Error::Conflict);
        }
        let tx = self.enrollment_transaction(org).await?;
        let managed = lock_organization(&tx, org).await?;
        lock_grant(&tx, org, actor).await?;
        if managed.is_some() || read_reservation(&tx, org).await?.is_none() {
            return Err(Error::Conflict);
        }
        let existing = reserve(&tx, request, actor, 0, managed).await?;
        if existing.phase != EnrollmentPhase::IamFenced
            || existing.fence.intent_fingerprint != receipt.intent.intent_fingerprint
        {
            return Err(Error::Conflict);
        }
        let json = serde_json::to_string(receipt).map_err(unavailable)?;
        tx.execute_raw(query(
            "INSERT INTO hive_directory_bindings (organization_id,receipt) VALUES ($1,$2::jsonb)",
            vec![org.into(), json.into()],
        ))
        .await
        .map_err(unavailable)?;
        let result = tx
            .execute_raw(query(
                "UPDATE organizations SET directory_managed=true
            WHERE id=$1 AND directory_managed IS NULL",
                vec![org.into()],
            ))
            .await
            .map_err(unavailable)?;
        if result.rows_affected() != 1 {
            return Err(Error::Unavailable);
        }
        tx.commit().await.map_err(unavailable)
    }

    async fn admin(&self, actor: &PrincipalRef, org: Uuid) -> Result<(), Error> {
        let tx = self.enrollment_transaction(org).await?;
        lock_organization(&tx, org).await?;
        lock_grant(&tx, org, actor).await?;
        tx.commit().await.map_err(unavailable)
    }

    async fn save_review(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        review: Uuid,
        target: Option<RecoveryTarget>,
    ) -> Result<(), Error> {
        let revision = target
            .map(|t| i32::try_from(t.association.association_revision))
            .transpose()
            .map_err(unavailable)?;
        let mut values = principal(org, actor);
        values.extend([
            review.into(),
            target.map(|t| t.association.reference).into(),
            revision.into(),
            target.map(|t| t.person).into(),
        ]);
        self.0.execute_raw(query(
            "INSERT INTO hive_directory_reviews
             (organization_id,actor_issuer,actor_subject,review_id,target_reference,target_revision,target_person)
             VALUES ($1,$2,$3,$4,$5,$6,$7)
             ON CONFLICT (organization_id,actor_issuer,actor_subject) DO UPDATE SET
               review_id=EXCLUDED.review_id,target_reference=EXCLUDED.target_reference,
               target_revision=EXCLUDED.target_revision,target_person=EXCLUDED.target_person",
            values,
        )).await.map_err(unavailable)?;
        Ok(())
    }

    async fn review_target(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        review: Uuid,
    ) -> Result<Option<(PrincipalRef, RecoveryTarget)>, Error> {
        let mut values = principal(org, actor);
        values.push(review.into());
        let row = self.0.query_one_raw(query(
            "SELECT r.target_reference,s.issuer,s.subject,s.reference,s.link_revision,s.person
             FROM hive_directory_reviews r LEFT JOIN hive_directory_subjects s
               ON s.organization_id=r.organization_id AND s.reference=r.target_reference
               AND s.link_revision=r.target_revision AND s.person=r.target_person
             WHERE r.organization_id=$1 AND r.actor_issuer=$2 AND r.actor_subject=$3 AND r.review_id=$4
               AND (r.target_reference IS NULL OR s.reference IS NOT NULL)",
            values,
        )).await.map_err(unavailable)?.ok_or(Error::Conflict)?;
        if row
            .try_get::<Option<Uuid>>("", "target_reference")
            .map_err(unavailable)?
            .is_none()
        {
            return Ok(None);
        }
        let issuer: String = row.try_get("", "issuer").map_err(unavailable)?;
        let target = PrincipalRef::new(issuer, row.try_get("", "subject").map_err(unavailable)?)
            .map_err(unavailable)?;
        let link = association(&row)?;
        Ok(Some((
            target,
            RecoveryTarget {
                person: link.person.ok_or(Error::Conflict)?,
                association: link.target,
            },
        )))
    }

    async fn reserve_permit(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        review: Uuid,
    ) -> Result<Uuid, Error> {
        let tx = self.enrollment_transaction(org).await?;
        if review.is_nil() || lock_organization(&tx, org).await? != Some(true) {
            return Err(Error::Denied);
        }
        lock_grant(&tx, org, actor).await?;
        let permit = Uuid::new_v4();
        let mut values = principal(org, actor);
        values.extend([permit.into(), review.into()]);
        let inserted = tx.execute_raw(query(
            "INSERT INTO hive_directory_permits
              (organization_id,permit,review_id,member_id,actor_issuer,actor_subject,status,
               assignment_id,role_id,resource_id,permission_id)
             SELECT m.organization_id,$4,$5,m.id,m.issuer,m.user_id,m.status,
                    g.id,p.id,p.resource_id,p.permission_id
            FROM organization_members m
            JOIN hive_directory_reviews r ON r.organization_id=m.organization_id
              AND r.actor_issuer=m.issuer AND r.actor_subject=m.user_id AND r.review_id=$5
            JOIN organization_member_role_permissions g ON g.member_id=m.id
             JOIN role_permissions p ON p.id=g.role_permission_id AND p.organization_id=m.organization_id
            WHERE m.organization_id=$1 AND m.issuer=$2 AND m.user_id=$3 AND m.status='active'
            AND (r.target_reference IS NULL OR EXISTS (
              SELECT 1 FROM hive_directory_subjects s WHERE s.organization_id=r.organization_id
              AND s.reference=r.target_reference AND s.link_revision=r.target_revision AND s.person=r.target_person))
               AND p.resource_id='organization' AND p.permission_id IN ('owner','admin')
             ORDER BY g.id LIMIT 1 ON CONFLICT (organization_id) DO NOTHING", values
        )).await.map_err(unavailable)?;
        if inserted.rows_affected() != 1 {
            return Err(Error::Conflict);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(permit)
    }

    async fn outstanding_permit(&self, org: Uuid) -> Result<Option<Uuid>, Error> {
        self.0
            .query_one_raw(query(
                "SELECT permit FROM hive_directory_permits WHERE organization_id=$1",
                vec![org.into()],
            ))
            .await
            .map_err(unavailable)?
            .map(|row| row.try_get("", "permit").map_err(unavailable))
            .transpose()
    }

    async fn release_permit(&self, org: Uuid, permit: Uuid) -> Result<(), Error> {
        self.0
            .execute_raw(query(
                "DELETE FROM hive_directory_permits WHERE organization_id=$1 AND permit=$2",
                vec![org.into(), permit.into()],
            ))
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn association(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        revision: Option<i32>,
    ) -> Result<Option<Association>, Error> {
        let current = self
            .0
            .query_one_raw(query(
                "SELECT reference,person,link_revision FROM hive_directory_subjects
                 WHERE organization_id=$1 AND issuer=$2 AND subject=$3",
                principal(org, actor),
            ))
            .await
            .map_err(unavailable)?;
        let row = if let Some(revision) = revision {
            if revision <= 0 {
                return Err(Error::Denied);
            }
            if let Some(row) = &current {
                let last: i32 = row.try_get("", "link_revision").map_err(unavailable)?;
                if last == revision {
                    return association(row).map(Some);
                }
            }
            let mut values = principal(org, actor);
            values.push(revision.into());
            self.0.query_one_raw(query(
                "INSERT INTO hive_directory_subjects AS prior (organization_id,issuer,subject,link_revision)
                 VALUES ($1,$2,$3,$4)
                 ON CONFLICT (organization_id,issuer,subject) DO UPDATE SET link_revision=EXCLUDED.link_revision
                 WHERE prior.link_revision<=EXCLUDED.link_revision
                 RETURNING reference,person,link_revision", values
            )).await.map_err(unavailable)?.ok_or(Error::Denied)?
        } else if let Some(current) = current {
            current
        } else {
            return Ok(None);
        };
        association(&row).map(Some)
    }

    async fn remember(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        person: Uuid,
        revision: i32,
    ) -> Result<(), Error> {
        let mut values = principal(org, actor);
        values.extend([person.into(), revision.into()]);
        let result = self
            .0
            .execute_raw(query(
                "UPDATE hive_directory_subjects SET person=$4
             WHERE organization_id=$1 AND issuer=$2 AND subject=$3 AND link_revision=$5
               AND (person IS NULL OR person=$4)",
                values,
            ))
            .await
            .map_err(unavailable)?;
        if result.rows_affected() != 1 {
            return Err(Error::Denied);
        }
        Ok(())
    }

    async fn rules(&self, org: Uuid) -> Result<Vec<Rule>, Error> {
        let rows = self.0.query_all_raw(query(
            "SELECT id,group_id,project_id,permission,revision,true AS enabled FROM hive_directory_rules
             WHERE organization_id=$1 AND confirmed_at IS NOT NULL AND revoked_at IS NULL
             ORDER BY id LIMIT 1025", vec![org.into()]
        )).await.map_err(unavailable)?;
        if rows.len() > 1024 {
            return Err(Error::Unavailable);
        }
        rows.iter().map(rule).collect()
    }

    async fn change(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        revision: u64,
        change: RuleChange,
    ) -> Result<Rule, Error> {
        let tx = self.enrollment_transaction(org).await?;
        if lock_organization(&tx, org).await? != Some(true) {
            return Err(Error::Denied);
        }
        lock_grant(&tx, org, actor).await?;
        if matches!(change, RuleChange::Confirm(_)) {
            let full = tx
                .query_one_raw(query(
                    "SELECT 1 FROM hive_directory_rules WHERE organization_id=$1
                AND confirmed_at IS NOT NULL AND revoked_at IS NULL LIMIT 1 OFFSET 1023",
                    vec![org.into()],
                ))
                .await
                .map_err(unavailable)?;
            if full.is_some() {
                return Err(Error::Conflict);
            }
        }
        let result = change_rule(&tx, actor, org, revision, change).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }
}

fn association(row: &QueryResult) -> Result<Association, Error> {
    let revision: i32 = row.try_get("", "link_revision").map_err(unavailable)?;
    Ok(Association {
        target: TargetEvidence {
            reference: row.try_get("", "reference").map_err(unavailable)?,
            association_revision: u64::try_from(revision).map_err(unavailable)?,
        },
        person: row.try_get("", "person").map_err(unavailable)?,
    })
}
