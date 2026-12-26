use super::HiveOutboxUnitOfWorkImpl;
use crate::repository::{entity::organization_invitations, OrganizationInvitationMapper};
use async_trait::async_trait;
use delivery_envelope::SealingKey;
use hive_application::ApplicationError;
use hive_domain::{
    port::{
        directory::DirectoryAdmission,
        invitation::{InvitationIssuer, VerifiedAddress},
    },
    HiveDomainEvent, InvitationCreatedEvent, InvitationCreatedEventData, OrganizationInvitation,
    Role,
};
use rustycog::core::error::DomainError;
use rustycog::permission::PrincipalRef;
use sea_orm::{
    ActiveModelTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    FromQueryResult, Statement, TransactionTrait as _,
};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

fn unavailable() -> ApplicationError {
    ApplicationError::external_service_error("IAM", "Address verification unavailable")
}

fn not_found() -> ApplicationError {
    ApplicationError::Domain(DomainError::entity_not_found(
        "organization_invitation",
        "[redacted]",
    ))
}

pub(super) struct Snapshot {
    pub(super) invitation: OrganizationInvitation,
    // PostgreSQL transaction IDs are compared only during this brief operation.
    // They never become a durable generation, ordering or authorization credential.
    versions: (String, String, Option<String>, Option<String>),
}

impl Snapshot {
    pub(super) async fn read_preflight(
        db: &DatabaseConnection,
        digest: &str,
    ) -> Result<Self, ApplicationError> {
        let failed = |_| ApplicationError::internal_error("Invitation lookup failed");
        let txn = db.begin().await.map_err(failed)?;
        let snapshot = async {
            tenant_vault::set_rls_setting(&txn, "app.current_invitation_token_digest", digest)
                .await
                .map_err(|_| ApplicationError::internal_error("Invitation RLS scope failed"))?;
            let org_row = txn
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT organization_id FROM organization_invitations WHERE token_digest=$1",
                    [digest.into()],
                ))
                .await
                .map_err(failed)?
                .ok_or_else(not_found)?;
            let org_id: uuid::Uuid = org_row.try_get("", "organization_id").map_err(failed)?;
            tenant_vault::set_org_scope(&txn, org_id)
                .await
                .map_err(|_| ApplicationError::internal_error("Organization RLS scope failed"))?;
            Self::read(&txn, digest, false).await
        }
        .await;
        match snapshot {
            Ok(snapshot) => {
                txn.commit().await.map_err(failed)?;
                Ok(snapshot)
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    pub(super) async fn read(
        db: &impl ConnectionTrait,
        digest: &str,
        lock: bool,
    ) -> Result<Self, ApplicationError> {
        let mut sql = String::from(
            "SELECT i.*, i.xmin::text AS invitation_version, o.xmin::text AS organization_version,
                    e.xmin::text AS enrollment_version, b.xmin::text AS binding_version
               FROM organization_invitations i JOIN organizations o ON o.id=i.organization_id
               LEFT JOIN hive_directory_enrollments e ON e.organization_id=o.id
               LEFT JOIN hive_directory_bindings b ON b.organization_id=o.id
              WHERE i.token_digest=$1",
        );
        if lock {
            sql.push_str(" FOR UPDATE OF i");
        }
        let failed = |_| ApplicationError::internal_error("Invitation lookup failed");
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                [digest.into()],
            ))
            .await
            .map_err(failed)?
            .ok_or_else(not_found)?;
        let invitation =
            organization_invitations::Model::from_query_result(&row, "").map_err(failed)?;
        Ok(Self {
            invitation: OrganizationInvitationMapper::to_domain(invitation)?,
            versions: (
                row.try_get("", "invitation_version").map_err(failed)?,
                row.try_get("", "organization_version").map_err(failed)?,
                row.try_get("", "enrollment_version").map_err(failed)?,
                row.try_get("", "binding_version").map_err(failed)?,
            ),
        })
    }

    pub(super) async fn recheck_locked(
        &self,
        txn: &DatabaseTransaction,
        deadline: Instant,
    ) -> Result<OrganizationInvitation, ApplicationError> {
        let locked = Self::read(txn, &self.invitation.token_digest, true).await?;
        if self.versions != locked.versions {
            return Err(not_found());
        }
        validate_snapshot(&self.invitation, &locked.invitation, deadline)?;
        Ok(locked.invitation)
    }
}

pub(super) fn validate_freshness(
    invitation: &OrganizationInvitation,
    deadline: Instant,
) -> Result<(), ApplicationError> {
    // A legacy bare UUID is not an issuer-qualified target.
    if !invitation.is_valid()
        || invitation.accepted_at.is_some()
        || !invitation.aggregate_id.contains('@')
    {
        return Err(not_found());
    }
    if Instant::now() >= deadline {
        return Err(unavailable());
    }
    Ok(())
}

fn validate_snapshot(
    preflight: &OrganizationInvitation,
    locked: &OrganizationInvitation,
    deadline: Instant,
) -> Result<(), ApplicationError> {
    // Both models come from the writer via the same mapper. Compare the entire
    // snapshot, including the target, role grants, organization, ID and timestamps.
    if preflight != locked {
        return Err(not_found());
    }
    validate_freshness(locked, deadline)
}

pub(super) async fn admit(
    invitation: &OrganizationInvitation,
    actor: &PrincipalRef,
    directory: &dyn DirectoryAdmission,
    addresses: &dyn VerifiedAddress,
) -> Result<Instant, ApplicationError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    validate_freshness(invitation, deadline)?;
    if !directory.admitted(invitation.organization_id, actor).await {
        return Err(DomainError::permission_denied("Organization access unavailable").into());
    }
    validate_freshness(invitation, deadline)?;
    let owns = addresses
        .owns(actor, &invitation.aggregate_id)
        .await
        .map_err(|_| unavailable())?;
    validate_freshness(invitation, deadline)?;
    if !owns {
        return Err(hive_application::usecase::invitation::email_mismatch());
    }
    Ok(deadline)
}

pub(super) async fn consume(
    txn: &DatabaseTransaction,
    invitation: &mut OrganizationInvitation,
) -> Result<chrono::DateTime<chrono::Utc>, ApplicationError> {
    invitation.accept().map_err(|_| not_found())?;
    let accepted_at = invitation.accepted_at.ok_or_else(not_found)?;
    let result = txn
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE organization_invitations SET status='Accepted', accepted_at=$1
          WHERE id=$2 AND organization_id=$3 AND token_digest=$4
            AND status='Pending' AND accepted_at IS NULL AND expires_at > clock_timestamp()",
            [
                accepted_at.into(),
                invitation.id.into(),
                invitation.organization_id.into(),
                invitation.token_digest.as_str().into(),
            ],
        ))
        .await
        .map_err(|_| ApplicationError::internal_error("Invitation transition failed"))?;
    if result.rows_affected() != 1 {
        return Err(not_found());
    }
    Ok(accepted_at)
}

fn delivery_unavailable() -> DomainError {
    DomainError::ExternalServiceError {
        service: "Telegraph".into(),
        message: "Invitation delivery unavailable".into(),
    }
}

fn delivery_event(
    invitation: &OrganizationInvitation,
    proof: &str,
    key: &SealingKey,
) -> Result<HiveDomainEvent, DomainError> {
    if OrganizationInvitation::digest(proof) != invitation.token_digest || !invitation.is_valid() {
        return Err(delivery_unavailable());
    }
    let data = InvitationCreatedEventData {
        organization_id: invitation.organization_id,
        organization_name: invitation.organization_name.clone().unwrap_or_default(),
        invitation_id: invitation.id,
        email: invitation.aggregate_id.clone(),
        roles: invitation
            .role_permissions
            .iter()
            .map(|role| {
                Role::new(
                    role.permission.level.to_str().to_string(),
                    role.resource.name.clone(),
                )
            })
            .collect(),
        invited_by_user_id: invitation.invited_by_user_id,
        expires_at: invitation.expires_at,
    };
    InvitationCreatedEvent::new(data, proof, key)
        .map(HiveDomainEvent::InvitationCreated)
        .map_err(|_| delivery_unavailable())
}

#[async_trait]
impl InvitationIssuer for HiveOutboxUnitOfWorkImpl {
    async fn issue(
        &self,
        mut invitation: OrganizationInvitation,
        proof: Zeroizing<String>,
    ) -> Result<OrganizationInvitation, DomainError> {
        let key = self.delivery.as_ref().ok_or_else(delivery_unavailable)?;
        let scoped = self
            .begin_for_org(invitation.organization_id)
            .await
            .map_err(|_| delivery_unavailable())?;
        let txn = scoped.transaction();
        let result = async {
            invitation.role_permissions = Self::resolve_replacement_roles(
                txn,
                invitation.organization_id,
                &invitation.role_permissions,
            )
            .await?;
            let event = delivery_event(&invitation, proof.as_str(), key)?;
            drop(proof);
            txn.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE organization_invitations SET status = 'Expired'
                  WHERE organization_id = $1 AND aggregate_id = $2
                    AND status = 'Pending' AND expires_at <= clock_timestamp()",
                [
                    invitation.organization_id.into(),
                    invitation.aggregate_id.as_str().into(),
                ],
            ))
            .await
            .map_err(|_| ApplicationError::internal_error("Expired invitation cleanup failed"))?;
            let model = OrganizationInvitationMapper::to_active_model(&invitation)?
                .insert(txn)
                .await
                .map_err(|_| ApplicationError::internal_error("Invitation insert failed"))?;
            let mut saved = OrganizationInvitationMapper::to_domain(model)?;
            saved.organization_name = invitation.organization_name;
            self.record(txn, &event).await?;
            Ok(saved)
        }
        .await;
        Self::finish_scoped(scoped, result)
            .await
            .map_err(|error| match error {
                ApplicationError::Domain(error) => error,
                _ => delivery_unavailable(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hive_domain::port::invitation::VerificationUnavailable;
    use uuid::Uuid;

    struct Directory(bool);

    #[async_trait]
    impl DirectoryAdmission for Directory {
        async fn admitted(&self, _: Uuid, _: &PrincipalRef) -> bool {
            self.0
        }
    }

    struct Account {
        actor: PrincipalRef,
        decision: Result<bool, VerificationUnavailable>,
    }

    #[async_trait]
    impl VerifiedAddress for Account {
        async fn owns(
            &self,
            principal: &PrincipalRef,
            address: &str,
        ) -> Result<bool, VerificationUnavailable> {
            assert_eq!(principal, &self.actor);
            assert_eq!(address, "Exact@example.test");
            self.decision
        }
    }

    #[tokio::test]
    async fn both_admissions_are_required_and_unavailable_is_distinct_from_mismatch() {
        let row = OrganizationInvitation::new(
            Uuid::new_v4(),
            "Exact@example.test".into(),
            vec![],
            Uuid::new_v4(),
            None,
        )
        .unwrap();
        let actor = PrincipalRef::new("https://platform.example.test/iam", Uuid::new_v4()).unwrap();
        let mut account = Account {
            actor: actor.clone(),
            decision: Ok(true),
        };
        assert!(admit(&row, &actor, &Directory(true), &account)
            .await
            .is_ok());
        assert!(matches!(
            admit(&row, &actor, &Directory(false), &account).await,
            Err(ApplicationError::Domain(
                DomainError::PermissionDenied { .. }
            ))
        ));
        account.decision = Err(VerificationUnavailable);
        assert!(matches!(
            admit(&row, &actor, &Directory(true), &account).await,
            Err(ApplicationError::ExternalService { .. })
        ));
        account.decision = Ok(false);
        let error = admit(&row, &actor, &Directory(true), &account)
            .await
            .unwrap_err();
        assert!(!format!("{error:?}").contains("Exact@example.test"));
        assert!(matches!(error, ApplicationError::ValidationError(_)));
    }

    #[test]
    fn a_changed_target_expired_decision_or_terminal_state_cannot_consume_a_grant() {
        let original = OrganizationInvitation::new(
            Uuid::new_v4(),
            "member@example.test".into(),
            vec![],
            Uuid::new_v4(),
            None,
        )
        .unwrap();
        let fresh = Instant::now() + Duration::from_secs(5);
        assert!(validate_snapshot(&original, &original, fresh).is_ok());
        assert!(validate_snapshot(&original, &original, Instant::now()).is_err());
        let mut row = original.clone();
        row.aggregate_id = "other@example.test".into();
        assert!(validate_snapshot(&original, &row, fresh).is_err());
        row.aggregate_id = Uuid::new_v4().to_string();
        assert!(validate_snapshot(&row, &row, fresh).is_err());
        let mut row = original.clone();
        row.cancel().unwrap();
        assert!(validate_snapshot(&original, &row, fresh).is_err());
        let mut row = original.clone();
        row.accept().unwrap();
        assert!(validate_snapshot(&row, &row, fresh).is_err());
        row = original;
        row.expires_at = chrono::Utc::now();
        assert!(validate_snapshot(&row, &row, fresh).is_err());
    }

    #[tokio::test]
    async fn read_preflight_scopes_token_digest_then_org_id() {
        use sea_orm::{DbBackend, MockDatabase};
        use std::collections::BTreeMap;

        let org_id = Uuid::new_v4();
        let inv_id = Uuid::new_v4();
        let inviter = Uuid::new_v4();
        let digest = OrganizationInvitation::digest("preflight-token");
        let now = chrono::Utc::now();
        let snapshot_row = BTreeMap::from([
            ("id".to_owned(), sea_orm::Value::from(inv_id)),
            ("organization_id".to_owned(), sea_orm::Value::from(org_id)),
            (
                "aggregate_id".to_owned(),
                sea_orm::Value::from("member@example.test".to_owned()),
            ),
            (
                "role_permissions".to_owned(),
                sea_orm::Value::from(serde_json::json!([])),
            ),
            (
                "token_digest".to_owned(),
                sea_orm::Value::from(digest.clone()),
            ),
            (
                "status".to_owned(),
                sea_orm::Value::from("Pending".to_owned()),
            ),
            (
                "invited_by_user_id".to_owned(),
                sea_orm::Value::from(inviter),
            ),
            (
                "expires_at".to_owned(),
                sea_orm::Value::from(now + chrono::Duration::hours(1)),
            ),
            (
                "accepted_at".to_owned(),
                sea_orm::Value::ChronoDateTimeUtc(None),
            ),
            ("created_at".to_owned(), sea_orm::Value::from(now)),
            ("message".to_owned(), sea_orm::Value::String(None)),
            (
                "invitation_version".to_owned(),
                sea_orm::Value::from("10".to_owned()),
            ),
            (
                "organization_version".to_owned(),
                sea_orm::Value::from("20".to_owned()),
            ),
            (
                "enrollment_version".to_owned(),
                sea_orm::Value::String(None),
            ),
            ("binding_version".to_owned(), sea_orm::Value::String(None)),
        ]);
        let rls = |v: String| {
            vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(v),
            )])]
        };
        let ok_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([rls(digest.clone())])
            .append_query_results([vec![BTreeMap::from([(
                "organization_id".to_owned(),
                sea_orm::Value::from(org_id),
            )])]])
            .append_query_results([rls(org_id.to_string())])
            .append_query_results([vec![snapshot_row]])
            .into_connection();
        let snap = Snapshot::read_preflight(&ok_db, &digest).await.unwrap();
        assert_eq!(snap.invitation.id, inv_id);
        assert_eq!(snap.invitation.organization_id, org_id);

        let missing_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([rls(digest.clone())])
            .append_query_results([Vec::<BTreeMap<String, sea_orm::Value>>::new()])
            .into_connection();
        assert!(Snapshot::read_preflight(&missing_db, &digest)
            .await
            .is_err());
    }
}
