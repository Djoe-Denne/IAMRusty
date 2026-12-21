//! Hive writer authorization evidence.
//!
//! Keep the aggregate lock through both snapshots, the domain outbox append
//! and the journal append. Never trust an actor's issuer or a proposed role
//! list to describe the persisted membership.
use authorization_journal::{writer, Audience, Delta, Error, Grant, Level, Principal, Root};
use hive_application::ApplicationError;
use hive_domain::OrganizationMember;
use rustycog::{events::DomainEvent, outbox::OutboxRecorder};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use std::collections::BTreeSet;
use uuid::Uuid;

fn unavailable<T>(_: T) -> Error {
    Error::Unavailable
}

fn failure(error: Error) -> ApplicationError {
    ApplicationError::internal_error(&error.to_string())
}

/// Read effective edges for the selected principal, or the whole organization
/// during creation/deletion. Every active membership retains a viewer floor.
async fn grants(
    txn: &DatabaseTransaction,
    org: Uuid,
    who: Option<&Principal>,
) -> Result<BTreeSet<Grant>, Error> {
    let rows = txn
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "WITH members AS (
                SELECT id,issuer,user_id FROM organization_members
                 WHERE organization_id=$1 AND status='active'
                   AND ($2::uuid IS NULL OR (user_id=$2 AND issuer=$3))
             )
             SELECT owner_issuer AS issuer,owner_user_id AS user_id,'owner' AS level
               FROM organizations WHERE id=$1
                 AND ($2::uuid IS NULL OR (owner_user_id=$2 AND owner_issuer=$3))
             UNION ALL SELECT issuer,user_id,'read' FROM members
             UNION ALL SELECT m.issuer,m.user_id,
                    CASE WHEN r.organization_id=$1 THEN p.level END
               FROM members m
               JOIN organization_member_role_permissions g ON g.member_id=m.id
               LEFT JOIN role_permissions r ON r.id=g.role_permission_id
               LEFT JOIN permissions p ON p.id=r.permission_id",
            [
                org.into(),
                who.map(|p| p.subject).into(),
                who.map(|p| p.issuer.clone()).into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
    let mut result = BTreeSet::new();
    for row in rows {
        let principal = Principal {
            issuer: row.try_get("", "issuer").map_err(unavailable)?,
            subject: row.try_get("", "user_id").map_err(unavailable)?,
        };
        principal.checked()?;
        let level = Level::parse(&row.try_get::<String>("", "level").map_err(unavailable)?)?;
        result.insert(Grant::Organization { principal, level });
    }
    Ok(result)
}

pub(crate) struct Change {
    org: Uuid,
    who: Option<Principal>,
    before: BTreeSet<Grant>,
}

impl Change {
    pub(crate) const fn created(org: Uuid) -> Self {
        Self {
            org,
            who: None,
            before: BTreeSet::new(),
        }
    }

    pub(crate) fn joined(member: &OrganizationMember) -> Self {
        Self {
            org: member.organization_id,
            who: Some(Principal {
                issuer: member.issuer.clone(),
                subject: member.user_id,
            }),
            before: BTreeSet::new(),
        }
    }

    pub(crate) async fn member(
        txn: &DatabaseTransaction,
        member: &OrganizationMember,
    ) -> Result<Self, ApplicationError> {
        let mut change = Self::joined(member);
        change.before = grants(txn, change.org, change.who.as_ref())
            .await
            .map_err(failure)?;
        Ok(change)
    }

    pub(crate) async fn deletion(
        txn: &DatabaseTransaction,
        org: Uuid,
    ) -> Result<Self, ApplicationError> {
        Ok(Self {
            org,
            who: None,
            before: grants(txn, org, None).await.map_err(failure)?,
        })
    }

    pub(crate) async fn record(
        self,
        txn: &DatabaseTransaction,
        outbox: &OutboxRecorder,
        event: &dyn DomainEvent,
    ) -> Result<(), ApplicationError> {
        let after = grants(txn, self.org, self.who.as_ref())
            .await
            .map_err(failure)?;
        writer::record(
            txn,
            outbox,
            Root::Organization(self.org),
            self.who.map_or(Audience::All, Audience::Principal),
            Delta::between(&self.before, &after),
            &[event],
        )
        .await
        .map_err(|error| {
            ApplicationError::internal_error(&format!(
                "failed to record Hive outbox event: {error}"
            ))
        })
    }
}
