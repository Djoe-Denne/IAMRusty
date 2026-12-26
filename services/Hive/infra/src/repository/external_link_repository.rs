//! `ExternalLinkRepository` `SeaORM` implementation

use async_trait::async_trait;
use chrono::Utc;
use hive_domain::entity::{ExternalLink, SyncStatus};
use hive_domain::port::repository::{
    ExternalLinkReadRepository, ExternalLinkRepository, ExternalLinkWriteRepository,
};
use rustycog::core::error::DomainError;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
    ExprTrait, PaginatorTrait, QueryFilter,
};
use std::str::FromStr;
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{
    external_links, external_providers,
    prelude::{ExternalLinks, ExternalProviders},
};

pub struct ExternalLinkMapper;

impl ExternalLinkMapper {
    /// Maps a persisted external-link row to the domain entity.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `last_sync_status` is not a recognized [`SyncStatus`].
    pub fn to_domain(
        model: external_links::Model,
        provider_source: Option<String>,
    ) -> Result<ExternalLink, DomainError> {
        let last_sync_status = match model.last_sync_status {
            Some(status_str) => Some(SyncStatus::from_str(&status_str)?),
            None => None,
        };

        let provider_config = super::external_link_cipher::open_provider_config(
            model.organization_id,
            model.id,
            model.provider_id,
            model.provider_config,
        )?;

        Ok(ExternalLink {
            id: model.id,
            organization_id: model.organization_id,
            provider_id: model.provider_id,
            provider_config,
            sync_enabled: model.sync_enabled,
            sync_settings: model.sync_settings,
            last_sync_at: model.last_sync_at,
            last_sync_status,
            sync_error: model.sync_error,
            created_at: model.created_at,
            updated_at: model.updated_at,
            organization_name: None,
            provider_source,
        })
    }

    /// Maps a domain entity to a persistence active model, sealing `provider_config`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `provider_config` encryption fails.
    pub fn to_active_model(
        link: &ExternalLink,
    ) -> Result<external_links::ActiveModel, DomainError> {
        let last_sync_status_str = link
            .last_sync_status
            .as_ref()
            .map(|s| s.as_str().to_string());
        let sealed_config = super::external_link_cipher::seal_provider_config(
            link.organization_id,
            link.id,
            link.provider_id,
            &link.provider_config,
        )?;

        Ok(external_links::ActiveModel {
            id: ActiveValue::Set(link.id),
            organization_id: ActiveValue::Set(link.organization_id),
            provider_id: ActiveValue::Set(link.provider_id),
            provider_config: ActiveValue::Set(sealed_config),
            sync_enabled: ActiveValue::Set(link.sync_enabled),
            sync_settings: ActiveValue::Set(link.sync_settings.clone()),
            last_sync_at: ActiveValue::Set(link.last_sync_at),
            last_sync_status: ActiveValue::Set(last_sync_status_str),
            sync_error: ActiveValue::Set(link.sync_error.clone()),
            created_at: ActiveValue::Set(link.created_at),
            updated_at: ActiveValue::Set(link.updated_at),
        })
    }
}

/// Read repository
#[derive(Clone)]
pub struct ExternalLinkReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl ExternalLinkReadRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    async fn count_by_organization_scoped(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        debug!(
            "Counting external links in organization: {}",
            organization_id
        );
        if organization_id.is_nil() {
            return Ok(0);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let count = ExternalLinks::find()
            .filter(external_links::Column::OrganizationId.eq(*organization_id))
            .count(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let total = finish_org_read(scoped, count).await?;

        i64::try_from(total).map_err(|e| DomainError::internal_error(&e.to_string()))
    }
}

use super::organization_repository::finish_org_txn as finish_org_read;

#[async_trait]
impl ExternalLinkReadRepository for ExternalLinkReadRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<ExternalLink>, DomainError> {
        debug!("Finding external link by ID: {}", id);

        let link: Option<(external_links::Model, Option<external_providers::Model>)> =
            ExternalLinks::find_by_id(*id)
                .find_also_related(ExternalProviders)
                .one(self.db.as_ref())
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        match link {
            Some((model, provider)) => Ok(Some(ExternalLinkMapper::to_domain(
                model,
                provider.map(|p| p.provider_type),
            )?)),
            None => Ok(None),
        }
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<ExternalLink>, DomainError> {
        debug!(
            "Finding external links by organization: {}",
            organization_id
        );
        if organization_id.is_nil() {
            return Ok(Vec::new());
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let links = ExternalLinks::find()
            .filter(external_links::Column::OrganizationId.eq(*organization_id))
            .find_also_related(ExternalProviders)
            .all(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let rows = finish_org_read(scoped, links).await?;

        let mut result = Vec::new();
        for (link, provider) in rows {
            result.push(ExternalLinkMapper::to_domain(
                link,
                provider.map(|p| p.provider_type),
            )?);
        }
        Ok(result)
    }

    async fn find_by_organization_and_provider(
        &self,
        organization_id: &Uuid,
        provider_id: &Uuid,
    ) -> Result<Option<ExternalLink>, DomainError> {
        debug!(
            "Finding external link by org {} and provider {}",
            organization_id, provider_id
        );
        if organization_id.is_nil() {
            return Ok(None);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let link = ExternalLinks::find()
            .filter(external_links::Column::OrganizationId.eq(*organization_id))
            .filter(external_links::Column::ProviderId.eq(*provider_id))
            .find_also_related(ExternalProviders)
            .one(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let found = finish_org_read(scoped, link).await?;

        match found {
            Some((model, provider)) => Ok(Some(ExternalLinkMapper::to_domain(
                model,
                provider.map(|p| p.provider_type),
            )?)),
            None => Ok(None),
        }
    }

    async fn find_sync_enabled(&self) -> Result<Vec<ExternalLink>, DomainError> {
        debug!("Finding sync enabled external links");

        let links = ExternalLinks::find()
            .filter(external_links::Column::SyncEnabled.eq(true))
            .find_also_related(ExternalProviders)
            .all(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        let mut result = Vec::new();
        for model in links {
            let (link, provider) = model;
            result.push(ExternalLinkMapper::to_domain(
                link,
                provider.map(|p| p.provider_type),
            )?);
        }
        Ok(result)
    }

    async fn find_needing_sync(
        &self,
        max_age_hours: i64,
    ) -> Result<Vec<ExternalLink>, DomainError> {
        debug!(
            "Finding external links needing sync (max age: {} hours)",
            max_age_hours
        );

        let cutoff = Utc::now() - chrono::Duration::hours(max_age_hours);
        let links = ExternalLinks::find()
            .filter(external_links::Column::SyncEnabled.eq(true))
            .filter(
                external_links::Column::LastSyncAt
                    .is_null()
                    .or(external_links::Column::LastSyncAt.lt(cutoff)),
            )
            .find_also_related(ExternalProviders)
            .all(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        let mut result = Vec::new();
        for model in links {
            let (link, provider) = model;
            result.push(ExternalLinkMapper::to_domain(
                link,
                provider.map(|p| p.provider_type),
            )?);
        }
        Ok(result)
    }

    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError> {
        self.count_by_organization_scoped(organization_id).await
    }
}

/// Write repository
#[derive(Clone)]
pub struct ExternalLinkWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl ExternalLinkWriteRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Inserts or updates `link`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the lookup, insert, or update fails, or if
    /// `last_sync_status` is not a recognized [`SyncStatus`].
    pub async fn save_with_connection<C>(
        db: &C,
        link: &ExternalLink,
    ) -> Result<ExternalLink, DomainError>
    where
        C: ConnectionTrait,
    {
        let exists = ExternalLinks::find_by_id(link.id)
            .one(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?
            .is_some();

        let active_model = ExternalLinkMapper::to_active_model(link)?;
        if exists {
            let result = active_model
                .save(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

            let saved_model = super::model_after_persist(result)?;
            return ExternalLinkMapper::to_domain(saved_model, link.provider_source.clone());
        }

        let result = active_model
            .insert(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        ExternalLinkMapper::to_domain(result, link.provider_source.clone())
    }
    async fn save_scoped(&self, link: &ExternalLink) -> Result<ExternalLink, DomainError> {
        debug!("Saving external link with ID: {}", link.id);
        let scoped = super::organization_repository::begin_org_read_txn(
            self.db.as_ref(),
            link.organization_id,
        )
        .await?;
        let saved = Self::save_with_connection(scoped.transaction(), link).await;
        finish_org_read(scoped, saved).await
    }
}

#[async_trait]
impl ExternalLinkWriteRepository for ExternalLinkWriteRepositoryImpl {
    async fn save(&self, link: &ExternalLink) -> Result<ExternalLink, DomainError> {
        self.save_scoped(link).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        debug!("Deleting external link by ID: {}", id);

        let result = ExternalLinks::delete_by_id(*id)
            .exec(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        if result.rows_affected == 0 {
            return Err(DomainError::entity_not_found(
                "ExternalLink",
                &id.to_string(),
            ));
        }

        Ok(())
    }
}

/// Combined delegator
#[derive(Clone)]
pub struct ExternalLinkRepositoryImpl {
    read_repo: Arc<dyn ExternalLinkReadRepository>,
    write_repo: Arc<dyn ExternalLinkWriteRepository>,
}

impl ExternalLinkRepositoryImpl {
    pub fn new(
        read_repo: Arc<dyn ExternalLinkReadRepository>,
        write_repo: Arc<dyn ExternalLinkWriteRepository>,
    ) -> Self {
        Self {
            read_repo,
            write_repo,
        }
    }
}

#[async_trait]
impl ExternalLinkReadRepository for ExternalLinkRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<ExternalLink>, DomainError> {
        self.read_repo.find_by_id(id).await
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<ExternalLink>, DomainError> {
        self.read_repo.find_by_organization(organization_id).await
    }

    async fn find_by_organization_and_provider(
        &self,
        organization_id: &Uuid,
        provider_id: &Uuid,
    ) -> Result<Option<ExternalLink>, DomainError> {
        self.read_repo
            .find_by_organization_and_provider(organization_id, provider_id)
            .await
    }

    async fn find_sync_enabled(&self) -> Result<Vec<ExternalLink>, DomainError> {
        self.read_repo.find_sync_enabled().await
    }

    async fn find_needing_sync(
        &self,
        max_age_hours: i64,
    ) -> Result<Vec<ExternalLink>, DomainError> {
        self.read_repo.find_needing_sync(max_age_hours).await
    }

    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError> {
        self.read_repo.count_by_organization(organization_id).await
    }
}

#[async_trait]
impl ExternalLinkWriteRepository for ExternalLinkRepositoryImpl {
    async fn save(&self, link: &ExternalLink) -> Result<ExternalLink, DomainError> {
        self.write_repo.save(link).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        self.write_repo.delete_by_id(id).await
    }
}

impl ExternalLinkRepository for ExternalLinkRepositoryImpl {}

#[cfg(test)]
mod mapper_tests {
    use super::ExternalLinkMapper;
    use chrono::Utc;
    use hive_domain::entity::ExternalLink;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn active_model_seals_provider_config_and_to_domain_opens_it() {
        let now = Utc::now();
        let link = ExternalLink {
            id: Uuid::new_v4(),
            organization_id: Uuid::new_v4(),
            provider_id: Uuid::new_v4(),
            provider_config: json!({"org": "acme", "token": "secret-val"}),
            sync_enabled: true,
            sync_settings: json!({}),
            last_sync_at: None,
            last_sync_status: None,
            sync_error: None,
            created_at: now,
            updated_at: now,
            organization_name: None,
            provider_source: Some("github".into()),
        };
        let active = ExternalLinkMapper::to_active_model(&link).expect("seal active model");
        let stored_config = active.provider_config.unwrap();
        assert!(stored_config.get("__oodhive_sealed_v1").is_some());
        assert!(!stored_config.to_string().contains("secret-val"));
        let model = super::external_links::Model {
            id: link.id,
            organization_id: link.organization_id,
            provider_id: link.provider_id,
            provider_config: stored_config,
            sync_enabled: link.sync_enabled,
            sync_settings: link.sync_settings.clone(),
            last_sync_at: None,
            last_sync_status: None,
            sync_error: None,
            created_at: now,
            updated_at: now,
        };
        let restored = ExternalLinkMapper::to_domain(model, Some("github".into())).expect("open");
        assert_eq!(restored.provider_config, link.provider_config);
    }

    #[tokio::test]
    async fn scoped_org_link_reads_short_circuit_nil_and_scope_queries(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use super::ExternalLinkReadRepositoryImpl;
        use hive_domain::port::repository::ExternalLinkReadRepository;
        use sea_orm::{DbBackend, DbErr, MockDatabase};
        use std::collections::BTreeMap;
        use std::sync::Arc;

        let org_id = Uuid::new_v4();
        let provider_id = Uuid::new_v4();
        let link_id = Uuid::new_v4();
        let now = Utc::now();
        let sealed = super::super::external_link_cipher::seal_provider_config(
            org_id,
            link_id,
            provider_id,
            &json!({"org": "acme"}),
        )?;
        let row = super::external_links::Model {
            id: link_id,
            organization_id: org_id,
            provider_id,
            provider_config: sealed,
            sync_enabled: true,
            sync_settings: json!({}),
            last_sync_at: None,
            last_sync_status: None,
            sync_error: None,
            created_at: now,
            updated_at: now,
        };
        let scope = vec![BTreeMap::from([(
            "tenant_scope".to_owned(),
            sea_orm::Value::from(org_id.to_string()),
        )])];
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([scope.clone()])
            .append_query_results([vec![(
                row.clone(),
                Option::<super::external_providers::Model>::None,
            )]])
            .append_query_results([scope.clone()])
            .append_query_results([vec![(
                row,
                Option::<super::external_providers::Model>::None,
            )]])
            .append_query_results([scope.clone()])
            .append_query_errors([DbErr::Custom("org list fail".into())])
            .append_query_results([scope])
            .append_query_errors([DbErr::Custom("org provider fail".into())])
            .into_connection();
        let repo = ExternalLinkReadRepositoryImpl::new(Arc::new(db));
        assert!(matches!(
            repo.find_by_organization(&Uuid::nil()).await?.as_slice(),
            []
        ));
        assert_eq!(repo.find_by_organization(&org_id).await?.len(), 1);
        assert!(repo
            .find_by_organization_and_provider(&Uuid::nil(), &provider_id)
            .await?
            .is_none());
        assert_eq!(
            repo.find_by_organization_and_provider(&org_id, &provider_id)
                .await?
                .map(|l| l.id),
            Some(link_id)
        );
        assert!(repo.find_by_organization(&org_id).await.is_err());
        assert!(repo
            .find_by_organization_and_provider(&org_id, &provider_id)
            .await
            .is_err());
        Ok(())
    }

    #[tokio::test]
    async fn scoped_count_and_save_install_org_rls_scope() -> Result<(), Box<dyn std::error::Error>>
    {
        use super::{ExternalLinkReadRepositoryImpl, ExternalLinkWriteRepositoryImpl};
        use hive_domain::port::repository::{
            ExternalLinkReadRepository, ExternalLinkWriteRepository,
        };
        use sea_orm::{DbBackend, MockDatabase};
        use std::collections::BTreeMap;
        use std::sync::Arc;

        let org_id = Uuid::new_v4();
        let provider_id = Uuid::new_v4();
        let link_id = Uuid::new_v4();
        let now = Utc::now();
        let sealed = super::super::external_link_cipher::seal_provider_config(
            org_id,
            link_id,
            provider_id,
            &json!({"org": "acme"}),
        )?;
        let row = super::external_links::Model {
            id: link_id,
            organization_id: org_id,
            provider_id,
            provider_config: sealed,
            sync_enabled: true,
            sync_settings: json!({}),
            last_sync_at: None,
            last_sync_status: None,
            sync_error: None,
            created_at: now,
            updated_at: now,
        };
        let link = ExternalLinkMapper::to_domain(row.clone(), Some("github".into()))?;
        let scope = vec![BTreeMap::from([(
            "tenant_scope".to_owned(),
            sea_orm::Value::from(org_id.to_string()),
        )])];
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([scope.clone()])
            .append_query_results([vec![BTreeMap::from([(
                "num_items".to_owned(),
                sea_orm::Value::from(2_i64),
            )])]])
            .append_query_results([scope])
            .append_query_results([Vec::<super::external_links::Model>::new()])
            .append_query_results([vec![row]])
            .into_connection();
        let conn = Arc::new(db);
        let r = ExternalLinkReadRepositoryImpl::new(conn.clone());
        let w = ExternalLinkWriteRepositoryImpl::new(conn);
        assert_eq!(r.count_by_organization(&Uuid::nil()).await?, 0);
        assert_eq!(r.count_by_organization(&org_id).await?, 2);
        assert_eq!(w.save(&link).await?.id, link_id);
        Ok(())
    }
}
