use async_trait::async_trait;
use chrono::{DateTime, Utc};
use iam_domain::entity::{
    provider::Provider,
    user::{AccountLifecycleStatus, User as DomainUser},
};
use iam_domain::port::repository::UserReadRepository;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, QueryFilter,
    Statement,
};
use std::str::FromStr;
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{
    prelude::ProviderTokens as ProviderTokensEntity, prelude::UserEmails, prelude::Users,
    provider_tokens, user_emails, users,
};

pub(super) async fn github_linked(db: &impl ConnectionTrait, id: Uuid) -> Result<bool, DbErr> {
    let link = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM provider_tokens WHERE user_id=$1 AND provider='github' LIMIT 1",
            [id.into()],
        ))
        .await?;
    Ok(link.is_some())
}

/// `SeaORM` implementation of `UserReadRepository`
#[derive(Clone)]
pub struct UserReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl UserReadRepositoryImpl {
    /// Create a new `UserReadRepositoryImpl`
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Convert a database model to a domain user
    pub(super) fn to_domain(model: users::Model) -> Result<DomainUser, DbErr> {
        let lifecycle_status =
            AccountLifecycleStatus::from_str(&model.lifecycle_status).map_err(DbErr::Custom)?;
        Ok(DomainUser {
            id: model.id,
            username: model.username,
            password_hash: model.password_hash,
            auth_epoch: super::authentication_session::read_epoch(&model.auth_epoch)?,
            lifecycle_status,
            suspended_at: model.suspended_at.map(|dt| dt.with_timezone(&Utc)),
            deletion_requested_at: model.deletion_requested_at.map(|dt| dt.with_timezone(&Utc)),
            erasure_due_at: model.erasure_due_at.map(|dt| dt.with_timezone(&Utc)),
            erased_at: model.erased_at.map(|dt| dt.with_timezone(&Utc)),
            avatar_url: model.avatar_url,
            created_at: DateTime::<Utc>::from_naive_utc_and_offset(model.created_at, Utc),
            updated_at: DateTime::<Utc>::from_naive_utc_and_offset(model.updated_at, Utc),
        })
    }
}

#[async_trait]
impl UserReadRepository for UserReadRepositoryImpl {
    type Error = DbErr;

    async fn find_by_id(&self, id: Uuid) -> Result<Option<DomainUser>, Self::Error> {
        debug!("Reading user by ID: {}", id);
        let user = Users::find_by_id(id).one(self.db.as_ref()).await?;

        user.map(Self::to_domain).transpose()
    }

    async fn github_linked(&self, id: Uuid) -> Result<bool, Self::Error> {
        github_linked(self.db.as_ref(), id).await
    }

    async fn find_by_email(&self, email: &str) -> Result<Option<DomainUser>, Self::Error> {
        debug!("Reading user by email: {}", email);
        let user_email = UserEmails::find()
            .filter(user_emails::Column::Email.eq(email))
            .one(self.db.as_ref())
            .await?;

        if let Some(email_record) = user_email {
            self.find_by_id(email_record.user_id).await
        } else {
            Ok(None)
        }
    }

    async fn find_by_username(&self, username: &str) -> Result<Option<DomainUser>, Self::Error> {
        debug!("Reading user by username: {}", username);
        let user = Users::find()
            .filter(users::Column::Username.eq(username))
            .one(self.db.as_ref())
            .await?;

        user.map(Self::to_domain).transpose()
    }

    async fn find_by_provider_user_id(
        &self,
        provider: &Provider,
        provider_user_id: &str,
    ) -> Result<Option<DomainUser>, Self::Error> {
        debug!("Reading linked user for provider {}", provider.as_str());

        // Find user through provider_tokens table
        let provider_token = ProviderTokensEntity::find()
            .filter(provider_tokens::Column::Provider.eq(provider.as_str()))
            .filter(provider_tokens::Column::ProviderUserId.eq(provider_user_id))
            .one(self.db.as_ref())
            .await?;

        if let Some(token) = provider_token {
            self.find_by_id(token.user_id).await
        } else {
            Ok(None)
        }
    }
}
