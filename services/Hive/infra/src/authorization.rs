//! Hive writer authorization evidence.
//!
//! Keep the aggregate lock through both snapshots, the domain outbox append
//! and the journal append. Never trust an actor's issuer or a proposed role
//! list to describe the persisted membership.
use async_trait::async_trait;
use authorization_journal::{
    writer, Audience, Delta, Error, Grant, Level, OrganizationEvidence, OrganizationProof,
    Principal, Question, Root,
};
use hive_application::ApplicationError;
use hive_domain::OrganizationMember;
use rustycog::{
    core::error::DomainError,
    events::DomainEvent,
    outbox::OutboxRecorder,
    permission::{
        PermissionAuthority, PermissionProof, PermissionRequest, PermissionScope, ResourceRef,
        RevalidatedDecision, ScopeVersion, SubjectKind,
    },
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement};
use std::{collections::BTreeSet, sync::Arc};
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
               FROM organizations WHERE id=$1 AND NOT owner_erased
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
        Self::organization_all(txn, org).await
    }

    pub(crate) async fn organization_all(
        txn: &DatabaseTransaction,
        org: Uuid,
    ) -> Result<Self, ApplicationError> {
        Ok(Self {
            org,
            who: None,
            before: grants(txn, org, None).await.map_err(failure)?,
        })
    }

    pub(crate) async fn has_changed(
        &self,
        txn: &DatabaseTransaction,
    ) -> Result<bool, ApplicationError> {
        let after = grants(txn, self.org, self.who.as_ref())
            .await
            .map_err(failure)?;
        Ok(self.before != after)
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

/// Authoritative Hive writer reader powering both [`OrganizationProof`] and
/// [`PermissionAuthority`] from one consistent `REPEATABLE READ` snapshot.
pub struct HiveAuthorizationAuthority {
    db: Arc<DatabaseConnection>,
}

impl HiveAuthorizationAuthority {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }
}

fn max_level(grants: &BTreeSet<Grant>, who: &Principal) -> Option<Level> {
    grants
        .iter()
        .filter_map(|grant| match grant {
            Grant::Organization { principal, level } if principal == who => Some(*level),
            _ => None,
        })
        .max()
}

fn to_u64_version(
    scope: PermissionScope,
    head: authorization_journal::Head,
) -> Result<ScopeVersion, DomainError> {
    let committed = u64::try_from(head.committed)
        .map_err(|_| DomainError::internal_error("invalid committed generation"))?;
    let projected = u64::try_from(head.projected)
        .map_err(|_| DomainError::internal_error("invalid projected generation"))?;
    Ok(ScopeVersion {
        scope,
        committed,
        projected,
    })
}

#[async_trait]
impl OrganizationProof for HiveAuthorizationAuthority {
    async fn prove(&self, question: Question) -> Result<OrganizationEvidence, Error> {
        if question.organization.is_nil() {
            return Err(Error::Invalid);
        }
        let root = Root::Organization(question.organization);
        let txn = writer::snapshot(&self.db).await?;
        if tenant_vault::set_org_scope(&txn, question.organization)
            .await
            .is_err()
        {
            let _ = txn.rollback().await;
            return Err(Error::Unavailable);
        }
        let (stream, resource) = writer::versions(&txn, root, &Audience::All).await?;
        let (principal_head, level) = if let Some(ref who) = question.principal {
            who.checked()?;
            let (p_stream, head) =
                writer::versions(&txn, root, &Audience::Principal(who.clone())).await?;
            if p_stream != stream {
                return Err(Error::Gap);
            }
            let current = grants(&txn, question.organization, Some(who)).await?;
            (Some(head), max_level(&current, who))
        } else {
            (None, None)
        };
        txn.commit().await.map_err(unavailable)?;
        Ok(OrganizationEvidence {
            question,
            stream,
            resource,
            principal: principal_head,
            level,
        })
    }
}

#[async_trait]
impl PermissionAuthority for HiveAuthorizationAuthority {
    fn dependencies(&self, request: PermissionRequest<'_>) -> Option<Vec<ResourceRef>> {
        (request.resource.object_type == "organization").then(Vec::new)
    }

    async fn revalidate(
        &self,
        request: PermissionRequest<'_>,
        required: &[ScopeVersion],
        _connected: bool,
    ) -> Result<PermissionProof, DomainError> {
        if request.resource.object_type != "organization" {
            return Err(DomainError::permission_denied("unsupported resource type"));
        }
        let SubjectKind::Principal(ref actor) = request.subject.kind else {
            return Err(DomainError::permission_denied("principal required"));
        };
        let principal = Principal {
            issuer: actor.issuer.clone(),
            subject: actor.subject,
        };
        principal
            .checked()
            .map_err(|_| DomainError::permission_denied("invalid principal"))?;
        let org = request.resource.object_id;
        let root = Root::Organization(org);
        let txn = writer::snapshot(&self.db)
            .await
            .map_err(|_| DomainError::internal_error("authorization snapshot unavailable"))?;
        if tenant_vault::set_org_scope(&txn, org).await.is_err() {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "authorization organization RLS scope unavailable",
            ));
        }
        let mut versions = Vec::with_capacity(required.len());
        for floor in required {
            let audience = match &floor.scope {
                PermissionScope::Resource(r) if r.object_id == org => Audience::All,
                PermissionScope::Principal {
                    resource,
                    principal: p,
                } if resource.object_id == org => Audience::Principal(Principal {
                    issuer: p.issuer.clone(),
                    subject: p.subject,
                }),
                _ => return Err(DomainError::permission_denied("unexpected scope")),
            };
            let (_, head) = writer::versions(&txn, root, &audience)
                .await
                .map_err(|_| DomainError::internal_error("authorization versions unavailable"))?;
            versions.push(to_u64_version(floor.scope.clone(), head)?);
        }
        let current = grants(&txn, org, Some(&principal))
            .await
            .map_err(|_| DomainError::internal_error("authorization grants unavailable"))?;
        txn.commit()
            .await
            .map_err(|_| DomainError::internal_error("authorization snapshot commit failed"))?;
        let allowed =
            max_level(&current, &principal).is_some_and(|level| level.satisfies(request.action));
        Ok(PermissionProof::new(
            request,
            RevalidatedDecision::Authoritative(allowed),
            versions,
        ))
    }
}
