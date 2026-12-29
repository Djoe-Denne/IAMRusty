//! `OrganizationRepository` `SeaORM` implementation with read/write split and combined delegator

use async_trait::async_trait;
use hive_domain::entity::Organization;
use hive_domain::port::repository::{
    OrganizationReadRepository, OrganizationRepository, OrganizationWriteRepository,
};
use rustycog::core::error::DomainError;
use sea_orm::{
    prelude::Expr, sea_query::LikeExpr, ActiveModelTrait, ActiveValue, ColumnTrait, Condition,
    ConnectionTrait, DatabaseConnection, EntityTrait, Order, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect, QueryTrait, TransactionTrait as _,
};
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{
    organization_members, organizations,
    prelude::{OrganizationMembers, Organizations},
};

pub struct OrganizationMapper;

impl OrganizationMapper {
    #[must_use]
    pub fn to_domain(model: organizations::Model) -> Organization {
        Organization {
            id: model.id,
            name: model.name,
            slug: model.slug,
            description: model.description,
            avatar_url: model.avatar_url,
            owner_user_id: model.owner_user_id,
            owner_issuer: model.owner_issuer,
            settings: model.settings,
            signing_profile_id: model.signing_profile_id,
            signing_status: model.signing_status,
            archived_at: model.archived_at,
            archived_by_user_id: model.archived_by_user_id,
            archived_by_issuer: model.archived_by_issuer,
            owner_erased: model.owner_erased,
            created_at: model.created_at,
            updated_at: model.updated_at,
        }
    }

    #[must_use]
    pub fn to_active_model(organization: &Organization) -> organizations::ActiveModel {
        organizations::ActiveModel {
            id: ActiveValue::Set(organization.id),
            name: ActiveValue::Set(organization.name.clone()),
            slug: ActiveValue::Set(organization.slug.clone()),
            description: ActiveValue::Set(organization.description.clone()),
            avatar_url: ActiveValue::Set(organization.avatar_url.clone()),
            owner_user_id: ActiveValue::Set(organization.owner_user_id),
            owner_issuer: ActiveValue::Set(organization.owner_issuer.clone()),
            settings: ActiveValue::Set(organization.settings.clone()),
            signing_profile_id: ActiveValue::Set(organization.signing_profile_id),
            signing_status: ActiveValue::Set(organization.signing_status.clone()),
            archived_at: ActiveValue::Set(organization.archived_at),
            archived_by_user_id: ActiveValue::Set(organization.archived_by_user_id),
            archived_by_issuer: ActiveValue::Set(organization.archived_by_issuer.clone()),
            owner_erased: ActiveValue::Set(organization.owner_erased),
            created_at: ActiveValue::Set(organization.created_at),
            updated_at: ActiveValue::Set(organization.updated_at),
        }
    }
}

pub(crate) struct OrgReadScope(Uuid);

impl tenant_vault::TenantAuthority for OrgReadScope {
    fn current_owner(&self) -> Option<Uuid> {
        (!self.0.is_nil()).then_some(self.0)
    }
}

pub(crate) async fn begin_org_read_txn(
    db: &DatabaseConnection,
    organization_id: Uuid,
) -> Result<tenant_vault::ScopedTenantTxn<OrgReadScope>, DomainError> {
    let cap =
        tenant_vault::VerifiedTenantCap::verify(&OrgReadScope(organization_id), organization_id)
            .map_err(|_| DomainError::permission_denied("Invalid organization scope"))?;
    cap.begin(db)
        .await
        .map_err(|_| DomainError::internal_error("Failed to open scoped read transaction"))
}

pub(crate) async fn finish_org_txn<T, A: tenant_vault::TenantAuthority>(
    scoped: tenant_vault::ScopedTenantTxn<A>,
    outcome: Result<T, DomainError>,
) -> Result<T, DomainError> {
    match outcome {
        Ok(value) => {
            scoped.commit().await.map_err(|_| {
                DomainError::internal_error("Failed to commit scoped org transaction")
            })?;
            Ok(value)
        }
        Err(err) => {
            let _ = scoped.rollback().await;
            Err(err)
        }
    }
}

pub(crate) async fn finish_plain_txn<T>(
    txn: sea_orm::DatabaseTransaction,
    outcome: Result<T, DomainError>,
) -> Result<T, DomainError> {
    match outcome {
        Ok(value) => {
            txn.commit()
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;
            Ok(value)
        }
        Err(err) => {
            let _ = txn.rollback().await;
            Err(err)
        }
    }
}

/// Read-only repository backed by a read connection
#[derive(Clone)]
pub struct OrganizationReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl OrganizationReadRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Loads the organization identified by `id`, if any.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the query fails.
    pub async fn find_by_id_with_connection<C>(
        db: &C,
        id: &Uuid,
    ) -> Result<Option<Organization>, DomainError>
    where
        C: ConnectionTrait,
    {
        let organization = Organizations::find_by_id(*id)
            .one(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        Ok(organization.map(OrganizationMapper::to_domain))
    }

    async fn find_by_owner_scoped(
        &self,
        owner_user_id: &Uuid,
    ) -> Result<Vec<Organization>, DomainError> {
        debug!("Finding organizations by owner: {}", owner_user_id);
        if owner_user_id.is_nil() {
            return Ok(Vec::new());
        }
        let txn = self
            .db
            .begin()
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        let rows = async {
            tenant_vault::set_rls_setting(&txn, "app.current_user_id", &owner_user_id.to_string())
                .await
                .map_err(|_| DomainError::internal_error("Failed to install owner RLS scope"))?;
            Organizations::find()
                .filter(organizations::Column::OwnerUserId.eq(*owner_user_id))
                .order_by(organizations::Column::CreatedAt, Order::Desc)
                .all(&txn)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))
        }
        .await;
        let organizations = finish_plain_txn(txn, rows).await?;

        Ok(organizations
            .into_iter()
            .map(OrganizationMapper::to_domain)
            .collect())
    }

    async fn find_by_user_membership_scoped(
        &self,
        user_id: &Uuid,
        issuer: &str,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<Organization>, DomainError> {
        debug!(
            "Finding organizations by user membership: {} (page: {}, size: {})",
            user_id, page, page_size
        );
        if user_id.is_nil() || issuer.trim().is_empty() {
            return Ok(Vec::new());
        }
        let txn = self
            .db
            .begin()
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        let rows = async {
            scope_user_member_orgs(&txn, *user_id, issuer).await?;
            Organizations::find()
                .filter(membership(*user_id, issuer))
                .order_by(organizations::Column::CreatedAt, Order::Desc)
                .order_by(organizations::Column::Id, Order::Asc)
                .paginate(&txn, u64::from(page_size))
                .fetch_page(u64::from(page))
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))
        }
        .await;
        let organizations = finish_plain_txn(txn, rows).await?;

        Ok(organizations
            .into_iter()
            .map(OrganizationMapper::to_domain)
            .collect())
    }

    async fn search_by_name_scoped(
        &self,
        principal: Option<rustycog::permission::PrincipalRef>,
        name_pattern: &str,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<Organization>, DomainError> {
        debug!(
            "Searching organizations by name pattern: {} (page: {}, size: {}) for user: {}",
            name_pattern,
            page,
            page_size,
            principal
                .as_ref()
                .map(|actor| actor.subject)
                .unwrap_or_default()
        );

        let escaped_pattern = escape_like_pattern(name_pattern);
        let like_pattern = format!("%{escaped_pattern}%");

        // Filter public by default using settings JSON column
        let mut access_condition: Condition =
            Condition::all().add(Expr::cust("settings->>'visibility' = 'Public'"));

        if let Some(ref actor) = principal {
            actor
                .validate()
                .map_err(|_| DomainError::invalid_input("PRINCIPAL_INVALID"))?;
            access_condition = Condition::any()
                .add(access_condition)
                .add(membership(actor.subject, &actor.issuer));
        }

        let name_condition =
            organizations::Column::Name.like(LikeExpr::new(like_pattern).escape('\\'));

        let full_condition = Condition::all().add(access_condition).add(name_condition);

        let txn = self
            .db
            .begin()
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        let rows = async {
            if let Some(ref actor) = principal {
                scope_user_member_orgs(&txn, actor.subject, &actor.issuer).await?;
            }
            Organizations::find()
                .filter(full_condition)
                .order_by(organizations::Column::CreatedAt, Order::Desc)
                .order_by(organizations::Column::Id, Order::Asc)
                .paginate(&txn, u64::from(page_size))
                .fetch_page(u64::from(page))
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))
        }
        .await;
        let organizations = finish_plain_txn(txn, rows).await?;

        Ok(organizations
            .into_iter()
            .map(OrganizationMapper::to_domain)
            .collect())
    }
}

fn escape_like_pattern(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            other => escaped.push(other),
        }
    }
    escaped
}

// A public organization matches once, independently of its number of members.
fn membership(user_id: Uuid, issuer: &str) -> Condition {
    Condition::all().add(
        organizations::Column::Id.in_subquery(
            OrganizationMembers::find()
                .filter(organization_members::Column::UserId.eq(user_id))
                .filter(organization_members::Column::Issuer.eq(issuer))
                .filter(Expr::cust("lower(organization_members.status) = 'active'"))
                .select_only()
                .column(organization_members::Column::OrganizationId)
                .into_query(),
        ),
    )
}

async fn scope_user_member_orgs(
    txn: &sea_orm::DatabaseTransaction,
    user_id: Uuid,
    issuer: &str,
) -> Result<(), DomainError> {
    tenant_vault::set_rls_setting(txn, "app.current_user_id", &user_id.to_string())
        .await
        .map_err(|_| DomainError::internal_error("Failed to install user RLS scope"))?;
    tenant_vault::set_rls_setting(txn, "app.current_issuer", issuer)
        .await
        .map_err(|_| DomainError::internal_error("Failed to install issuer RLS scope"))?;
    let org_ids: Vec<Uuid> = OrganizationMembers::find()
        .filter(organization_members::Column::UserId.eq(user_id))
        .filter(organization_members::Column::Issuer.eq(issuer))
        .filter(Expr::cust("lower(organization_members.status) = 'active'"))
        .select_only()
        .column(organization_members::Column::OrganizationId)
        .into_tuple::<Uuid>()
        .all(txn)
        .await
        .map_err(|e| DomainError::internal_error(&e.to_string()))?;
    if !org_ids.is_empty() {
        let formatted = tenant_vault::format_uuid_array(&org_ids);
        tenant_vault::set_rls_setting(txn, "app.current_org_ids", &formatted)
            .await
            .map_err(|_| DomainError::internal_error("Failed to install org-list RLS scope"))?;
    }
    Ok(())
}

#[async_trait]
impl OrganizationReadRepository for OrganizationReadRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Organization>, DomainError> {
        debug!("Finding organization by ID: {}", id);
        if id.is_nil() {
            return Ok(None);
        }
        let scoped = begin_org_read_txn(self.db.as_ref(), *id).await?;
        let found = Self::find_by_id_with_connection(scoped.transaction(), id).await;
        finish_org_txn(scoped, found).await
    }

    async fn find_by_slug(&self, slug: &str) -> Result<Option<Organization>, DomainError> {
        debug!("Finding organization by slug: {}", slug);

        let organization = Organizations::find()
            .filter(organizations::Column::Slug.eq(slug))
            .one(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        Ok(organization.map(OrganizationMapper::to_domain))
    }

    async fn find_by_owner(&self, owner_user_id: &Uuid) -> Result<Vec<Organization>, DomainError> {
        self.find_by_owner_scoped(owner_user_id).await
    }

    async fn find_by_user_membership(
        &self,
        user_id: &Uuid,
        issuer: &str,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<Organization>, DomainError> {
        self.find_by_user_membership_scoped(user_id, issuer, page, page_size)
            .await
    }

    async fn search_by_name(
        &self,
        principal: Option<rustycog::permission::PrincipalRef>,
        name_pattern: &str,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<Organization>, DomainError> {
        self.search_by_name_scoped(principal, name_pattern, page, page_size)
            .await
    }

    async fn count(&self) -> Result<i64, DomainError> {
        debug!("Counting total organizations");

        let count = Organizations::find()
            .count(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        i64::try_from(count).map_err(|e| DomainError::internal_error(&e.to_string()))
    }
}

/// Write repository backed by the write connection
#[derive(Clone)]
pub struct OrganizationWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl OrganizationWriteRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Returns whether an organization with `slug` exists.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the query fails.
    pub async fn exists_by_slug_with_connection<C>(db: &C, slug: &str) -> Result<bool, DomainError>
    where
        C: ConnectionTrait,
    {
        let count = Organizations::find()
            .filter(organizations::Column::Slug.eq(slug))
            .count(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        Ok(count > 0)
    }

    /// Inserts or updates `organization`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the lookup, insert, or update fails.
    pub async fn save_with_connection<C>(
        db: &C,
        organization: &Organization,
    ) -> Result<Organization, DomainError>
    where
        C: ConnectionTrait,
    {
        let exists = Organizations::find_by_id(organization.id)
            .one(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?
            .is_some();

        let active_model = OrganizationMapper::to_active_model(organization);
        if exists {
            let result = active_model
                .save(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

            let saved_model = super::model_after_persist(result)?;
            return Ok(OrganizationMapper::to_domain(saved_model));
        }

        let inserted = active_model
            .insert(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        Ok(OrganizationMapper::to_domain(inserted))
    }

    /// Deletes the organization identified by `id`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the delete fails or no row was affected.
    pub async fn delete_by_id_with_connection<C>(db: &C, id: &Uuid) -> Result<(), DomainError>
    where
        C: ConnectionTrait,
    {
        let result = Organizations::delete_by_id(*id)
            .exec(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        if result.rows_affected == 0 {
            return Err(DomainError::entity_not_found(
                "Organization",
                &id.to_string(),
            ));
        }

        Ok(())
    }
    async fn save_scoped(&self, organization: &Organization) -> Result<Organization, DomainError> {
        debug!("Saving organization with ID: {}", organization.id);
        let scoped = begin_org_read_txn(self.db.as_ref(), organization.id).await?;
        let saved = Self::save_with_connection(scoped.transaction(), organization).await;
        finish_org_txn(scoped, saved).await
    }

    async fn delete_by_id_scoped(&self, id: &Uuid) -> Result<(), DomainError> {
        debug!("Deleting organization by ID: {}", id);
        let scoped = begin_org_read_txn(self.db.as_ref(), *id).await?;
        let deleted = Self::delete_by_id_with_connection(scoped.transaction(), id).await;
        finish_org_txn(scoped, deleted).await
    }
}

#[async_trait]
impl OrganizationWriteRepository for OrganizationWriteRepositoryImpl {
    async fn exists_by_slug(&self, slug: &str) -> Result<bool, DomainError> {
        debug!("Checking if organization exists by slug: {}", slug);
        Self::exists_by_slug_with_connection(self.db.as_ref(), slug).await
    }

    async fn save(&self, organization: &Organization) -> Result<Organization, DomainError> {
        self.save_scoped(organization).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        self.delete_by_id_scoped(id).await
    }
}

/// Combined repository delegating to read and write repositories
#[derive(Clone)]
pub struct OrganizationRepositoryImpl {
    read_repo: Arc<dyn OrganizationReadRepository>,
    write_repo: Arc<dyn OrganizationWriteRepository>,
}

impl OrganizationRepositoryImpl {
    pub fn new(
        read_repo: Arc<dyn OrganizationReadRepository>,
        write_repo: Arc<dyn OrganizationWriteRepository>,
    ) -> Self {
        Self {
            read_repo,
            write_repo,
        }
    }
}

#[async_trait]
impl OrganizationReadRepository for OrganizationRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Organization>, DomainError> {
        self.read_repo.find_by_id(id).await
    }

    async fn find_by_slug(&self, slug: &str) -> Result<Option<Organization>, DomainError> {
        self.read_repo.find_by_slug(slug).await
    }

    async fn find_by_owner(&self, owner_user_id: &Uuid) -> Result<Vec<Organization>, DomainError> {
        self.read_repo.find_by_owner(owner_user_id).await
    }

    async fn find_by_user_membership(
        &self,
        user_id: &Uuid,
        issuer: &str,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<Organization>, DomainError> {
        self.read_repo
            .find_by_user_membership(user_id, issuer, page, page_size)
            .await
    }

    async fn search_by_name(
        &self,
        principal: Option<rustycog::permission::PrincipalRef>,
        name_pattern: &str,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<Organization>, DomainError> {
        self.read_repo
            .search_by_name(principal, name_pattern, page, page_size)
            .await
    }

    async fn count(&self) -> Result<i64, DomainError> {
        self.read_repo.count().await
    }
}

#[async_trait]
impl OrganizationWriteRepository for OrganizationRepositoryImpl {
    async fn exists_by_slug(&self, slug: &str) -> Result<bool, DomainError> {
        self.write_repo.exists_by_slug(slug).await
    }

    async fn save(&self, organization: &Organization) -> Result<Organization, DomainError> {
        self.write_repo.save(organization).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        self.write_repo.delete_by_id(id).await
    }
}

impl OrganizationRepository for OrganizationRepositoryImpl {}

#[cfg(test)]
mod scoped_read_tests {
    use super::{escape_like_pattern, OrganizationReadRepositoryImpl};
    use crate::repository::entity::organizations;
    use chrono::Utc;
    use hive_domain::port::repository::OrganizationReadRepository;
    use sea_orm::{DbBackend, MockDatabase};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn escape_like_pattern_neutralizes_wildcards_and_escape_char() {
        assert_eq!(escape_like_pattern("acme"), "acme");
        assert_eq!(escape_like_pattern(r"100%_test\org"), r"100\%\_test\\org");
        assert_eq!(escape_like_pattern("%%%%"), r"\%\%\%\%");
    }

    #[tokio::test]
    async fn search_by_name_emits_escaped_like_clause() -> Result<(), Box<dyn std::error::Error>> {
        let actor_id = Uuid::new_v4();
        let actor = rustycog::permission::PrincipalRef::new("https://iam.test", actor_id)?;
        let member_org = Uuid::new_v4();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([Vec::<organizations::Model>::new()])
            .append_query_results([vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(actor_id.to_string()),
            )])]])
            .append_query_results([vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from("https://iam.test".to_owned()),
            )])]])
            .append_query_results([vec![BTreeMap::from([(
                "organization_id".to_owned(),
                sea_orm::Value::from(member_org),
            )])]])
            .append_query_results([vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(format!("{{{member_org}}}")),
            )])]])
            .append_query_results([Vec::<organizations::Model>::new()])
            .into_connection();
        let repo = OrganizationReadRepositoryImpl::new(Arc::new(db.clone()));
        let found = repo.search_by_name(None, r"100%_a\b", 0, 10).await?;
        assert_eq!(found.first().map(|org| org.id), None);
        let found_actor = repo.search_by_name(Some(actor), r"100%_a\b", 0, 10).await?;
        assert_eq!(found_actor.first().map(|org| org.id), None);
        let log = format!("{:?}", db.into_transaction_log());
        assert!(log.contains("ESCAPE"), "{log}");
        assert!(log.contains(r"%100\\%\\_a\\\\b%"), "{log}");
        assert!(log.contains("app.current_org_ids"), "{log}");
        Ok(())
    }

    #[tokio::test]
    async fn directory_policy_project_reads_batch_admits_local_and_skips_errors(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::repository::work_administration::WriterAdministration;
        use async_trait::async_trait;
        use hive_application::organization_admission::{Operation, OrganizationBudget, Refusal};
        use hive_application::usecase::directory_policy::DirectoryPolicy;
        use rustycog::permission::{InMemoryPermissionChecker, PrincipalPolicy, PrincipalRef};

        struct NoopBudget;
        #[async_trait]
        impl OrganizationBudget for NoopBudget {
            async fn charge(&self, _: Uuid, _: Operation) -> Result<(), Refusal> {
                Ok(())
            }
        }

        let local_org = Uuid::from_u128(1);
        let broken_org = Uuid::from_u128(2);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![BTreeMap::from([(
                "tenant_scope".to_owned(),
                sea_orm::Value::from(local_org.to_string()),
            )])]])
            .append_query_results([vec![BTreeMap::from([
                ("directory_managed".to_owned(), sea_orm::Value::from(false)),
                ("enrollment_id".to_owned(), sea_orm::Value::Uuid(None)),
                ("receipt".to_owned(), sea_orm::Value::String(None)),
            ])]])
            .append_query_results([vec![BTreeMap::from([(
                "tenant_scope".to_owned(),
                sea_orm::Value::from(broken_org.to_string()),
            )])]])
            .append_query_errors([sea_orm::DbErr::Custom("unavailable".to_owned())])
            .into_connection();
        let budget = Arc::new(NoopBudget);
        assert!(budget.charge(local_org, Operation::Read).await.is_ok());
        let policy = DirectoryPolicy {
            budget,
            writer: Arc::new(WriterAdministration(Arc::new(db))),
            peers: None,
            uncached: Arc::new(InMemoryPermissionChecker::new()),
            policy: Arc::new(PrincipalPolicy::new("https://iam.test", false)?),
        };
        let actor = PrincipalRef::new("https://iam.test", Uuid::new_v4())?;
        let scope = policy
            .project_reads_batch(&[local_org, broken_org, Uuid::nil()], &actor)
            .await?;
        assert!(scope.contains_key(&local_org));
        assert!(!scope.contains_key(&broken_org));
        let empty = policy.project_reads_batch(&[], &actor).await?;
        assert_eq!(empty.keys().next(), None);
        let bad_actor = PrincipalRef {
            issuer: String::new(),
            subject: Uuid::nil(),
        };
        assert!(policy
            .project_reads_batch(&[local_org], &bad_actor)
            .await
            .is_err());
        Ok(())
    }

    #[tokio::test]
    async fn find_by_id_scopes_read_transaction_and_short_circuits_nil(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let org_id = Uuid::new_v4();
        let now = Utc::now();
        let row = organizations::Model {
            id: org_id,
            name: "Acme".into(),
            slug: "acme".into(),
            description: None,
            avatar_url: None,
            owner_user_id: Uuid::new_v4(),
            owner_issuer: Some("https://iam.test".into()),
            settings: serde_json::json!({}),
            signing_profile_id: None,
            signing_status: Some("active".into()),
            archived_at: None,
            archived_by_user_id: None,
            archived_by_issuer: None,
            owner_erased: false,
            created_at: now,
            updated_at: now,
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![BTreeMap::from([(
                "tenant_scope".to_owned(),
                sea_orm::Value::from(org_id.to_string()),
            )])]])
            .append_query_results([vec![row]])
            .into_connection();
        let repo = OrganizationReadRepositoryImpl::new(Arc::new(db));
        assert!(repo.find_by_id(&Uuid::nil()).await?.is_none());
        let found = repo.find_by_id(&org_id).await?.map(|org| org.id);
        assert_eq!(found, Some(org_id));
        Ok(())
    }

    #[tokio::test]
    async fn scoped_owner_membership_and_write_ops_install_rls_and_rollback_on_error(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use super::OrganizationWriteRepositoryImpl;
        use hive_domain::port::repository::OrganizationWriteRepository;
        use sea_orm::{DbErr, MockExecResult};

        let org_id = Uuid::new_v4();
        let owner_id = Uuid::new_v4();
        let now = Utc::now();
        let row = organizations::Model {
            id: org_id,
            name: "Acme".into(),
            slug: "acme".into(),
            description: None,
            avatar_url: None,
            owner_user_id: owner_id,
            owner_issuer: Some("https://iam.test".into()),
            settings: serde_json::json!({}),
            signing_profile_id: None,
            signing_status: Some("active".into()),
            archived_at: None,
            archived_by_user_id: None,
            archived_by_issuer: None,
            owner_erased: false,
            created_at: now,
            updated_at: now,
        };
        let rls = |v: String| {
            vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(v),
            )])]
        };
        let tenant = vec![BTreeMap::from([(
            "tenant_scope".to_owned(),
            sea_orm::Value::from(org_id.to_string()),
        )])];
        let read_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([rls(owner_id.to_string())])
            .append_query_results([vec![row.clone()]])
            .append_query_results([rls(owner_id.to_string())])
            .append_query_results([rls("https://iam.test".into())])
            .append_query_results([vec![BTreeMap::from([(
                "organization_id".to_owned(),
                sea_orm::Value::from(org_id),
            )])]])
            .append_query_results([rls(format!("{{{org_id}}}"))])
            .append_query_results([vec![row.clone()]])
            .append_query_results([rls(owner_id.to_string())])
            .append_query_errors([DbErr::Custom("owner fail".into())])
            .into_connection();
        let read_repo = OrganizationReadRepositoryImpl::new(Arc::new(read_db));
        assert!(matches!(
            read_repo.find_by_owner(&Uuid::nil()).await?.as_slice(),
            []
        ));
        assert_eq!(read_repo.find_by_owner(&owner_id).await?.len(), 1);
        assert!(matches!(
            read_repo
                .find_by_user_membership(&Uuid::nil(), "https://iam.test", 0, 10)
                .await?
                .as_slice(),
            []
        ));
        assert_eq!(
            read_repo
                .find_by_user_membership(&owner_id, "https://iam.test", 0, 10)
                .await?
                .len(),
            1
        );
        assert!(read_repo.find_by_owner(&owner_id).await.is_err());

        let domain = super::OrganizationMapper::to_domain(row.clone());
        let write_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([tenant.clone()])
            .append_query_results([Vec::<organizations::Model>::new()])
            .append_query_results([vec![row]])
            .append_query_results([tenant.clone()])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_results([tenant])
            .append_query_errors([DbErr::Custom("save fail".into())])
            .into_connection();
        let write_repo = OrganizationWriteRepositoryImpl::new(Arc::new(write_db));
        assert_eq!(write_repo.save(&domain).await?.id, org_id);
        write_repo.delete_by_id(&org_id).await?;
        assert!(write_repo.save(&domain).await.is_err());
        Ok(())
    }
}
