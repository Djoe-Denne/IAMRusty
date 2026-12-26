use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
};
use uuid::Uuid;

use anyhow::Result;
use std::sync::Arc;
use tracing::debug;

use crate::repository::entity::{notification_deliveries, notifications};
use crate::repository::mappers;
use telegraph_domain::entity::{
    communication::NotificationCommunication, delivery::MessageDelivery,
};
use telegraph_domain::error::DomainError;
use telegraph_domain::port::repository::NotificationReadRepository;

/// Repository for reading notifications
#[derive(Clone)]
pub struct NotificationReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl NotificationReadRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }
}

async fn finish_user_read<T, A: tenant_vault::UserAuthority>(
    scoped: tenant_vault::ScopedUserTxn<A>,
    outcome: Result<T, DomainError>,
) -> Result<T, DomainError> {
    match outcome {
        Ok(value) => {
            scoped.commit().await.map_err(|_| {
                DomainError::infrastructure_error("Failed to commit scoped notification read")
            })?;
            Ok(value)
        }
        Err(err) => {
            let _ = scoped.rollback().await;
            Err(err)
        }
    }
}

#[async_trait::async_trait]
impl NotificationReadRepository for NotificationReadRepositoryImpl {
    /// Get notifications for a user
    async fn get_user_notifications(
        &self,
        user_id: Uuid,
        page: u8,
        per_page: u8,
        unread_only: bool,
    ) -> Result<(Vec<NotificationCommunication>, u64), DomainError> {
        debug!("Reading notifications for user: {}", user_id);
        let scoped =
            super::notification_write::begin_scoped_user_txn(self.db.as_ref(), user_id).await?;
        let outcome = async {
            let mut query = notifications::Entity::find()
                .filter(notifications::Column::UserId.eq(user_id))
                .order_by_desc(notifications::Column::CreatedAt);

            if unread_only {
                query = query.filter(notifications::Column::IsRead.eq(false));
            }

            let paginator = query.paginate(scoped.transaction(), u64::from(per_page));
            let total = paginator.num_items().await.map_err(|e| {
                DomainError::infrastructure_error(format!("Failed to count notifications: {e}"))
            })?;

            let rows = paginator.fetch_page(u64::from(page)).await.map_err(|e| {
                DomainError::infrastructure_error(format!("Failed to fetch notifications: {e}"))
            })?;

            let domain_notifications: Result<Vec<NotificationCommunication>, DomainError> = rows
                .into_iter()
                .map(mappers::to_domain_notification)
                .collect();
            Ok((domain_notifications?, total))
        }
        .await;
        finish_user_read(scoped, outcome).await
    }

    /// Get a notification by ID
    async fn get_notification(
        &self,
        notification_id: Uuid,
    ) -> Result<Option<NotificationCommunication>, DomainError> {
        debug!("Reading notification by ID: {}", notification_id);

        let notification = notifications::Entity::find_by_id(notification_id)
            .one(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!("Failed to get notification: {e}"))
            })?;

        match notification {
            Some(model) => Ok(Some(mappers::to_domain_notification(model)?)),
            None => Ok(None),
        }
    }

    /// Get delivery records for a notification
    async fn get_notification_deliveries(
        &self,
        notification_id: Uuid,
    ) -> Result<Vec<MessageDelivery>, DomainError> {
        debug!(
            "Reading delivery records for notification: {}",
            notification_id
        );

        let deliveries = notification_deliveries::Entity::find()
            .filter(notification_deliveries::Column::NotificationId.eq(notification_id))
            .order_by_desc(notification_deliveries::Column::CreatedAt)
            .all(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!("Failed to get delivery records: {e}"))
            })?;

        let domain_deliveries: Result<Vec<MessageDelivery>, DomainError> = deliveries
            .into_iter()
            .map(mappers::to_domain_delivery)
            .collect();

        domain_deliveries
    }

    /// Count unread notifications for a user
    async fn count_unread_notifications(&self, user_id: Uuid) -> Result<u64, DomainError> {
        debug!("Counting unread notifications for user: {}", user_id);
        let scoped =
            super::notification_write::begin_scoped_user_txn(self.db.as_ref(), user_id).await?;
        let count = notifications::Entity::find()
            .filter(notifications::Column::UserId.eq(user_id))
            .filter(notifications::Column::IsRead.eq(false))
            .count(scoped.transaction())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!(
                    "Failed to count unread notifications: {e}"
                ))
            });
        finish_user_read(scoped, count).await
    }

    /// Check if a user has a notification
    async fn user_has_notification(
        &self,
        user_id: Uuid,
        notification_id: Uuid,
    ) -> Result<bool, DomainError> {
        debug!(
            "Checking if user: {} has notification: {}",
            user_id, notification_id
        );
        let scoped =
            super::notification_write::begin_scoped_user_txn(self.db.as_ref(), user_id).await?;
        let notification = notifications::Entity::find_by_id(notification_id)
            .one(scoped.transaction())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!("Failed to get notification: {e}"))
            })
            .map(|found| found.is_some_and(|model| model.user_id == user_id));
        finish_user_read(scoped, notification).await
    }
}

#[cfg(test)]
mod scoped_read_tests {
    use super::NotificationReadRepositoryImpl;
    use crate::repository::entity::notifications;
    use chrono::Utc;
    use sea_orm::{DbBackend, MockDatabase};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use telegraph_domain::port::repository::NotificationReadRepository;
    use uuid::Uuid;

    fn scope_row(user_id: Uuid) -> Vec<BTreeMap<String, sea_orm::Value>> {
        vec![BTreeMap::from([(
            "user_scope".to_owned(),
            sea_orm::Value::from(user_id.to_string()),
        )])]
    }

    #[tokio::test]
    async fn scoped_user_reads_cover_list_count_and_membership(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let user_id = Uuid::new_v4();
        let notif_id = Uuid::new_v4();
        let now = Utc::now();
        let model = notifications::Model {
            id: notif_id,
            user_id,
            title: "Hello".into(),
            content: b"Body".to_vec(),
            content_type: "text/plain".into(),
            is_read: false,
            priority: 2,
            expires_at: None,
            created_at: now,
            updated_at: now,
            read_at: None,
        };
        let list_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([scope_row(user_id)])
            .append_query_results([vec![BTreeMap::from([(
                "num_items".to_owned(),
                sea_orm::Value::from(1_i64),
            )])]])
            .append_query_results([vec![model.clone()]])
            .into_connection();
        let list_repo = NotificationReadRepositoryImpl::new(Arc::new(list_db));
        let (rows, total) = list_repo
            .get_user_notifications(user_id, 0, 10, true)
            .await?;
        assert_eq!(total, 1);
        assert_eq!(rows[0].id, Some(notif_id));

        let count_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([scope_row(user_id)])
            .append_query_results([vec![BTreeMap::from([(
                "num_items".to_owned(),
                sea_orm::Value::from(1_i64),
            )])]])
            .into_connection();
        let count_repo = NotificationReadRepositoryImpl::new(Arc::new(count_db));
        assert_eq!(count_repo.count_unread_notifications(user_id).await?, 1);

        let has_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([scope_row(user_id)])
            .append_query_results([vec![model]])
            .into_connection();
        let has_repo = NotificationReadRepositoryImpl::new(Arc::new(has_db));
        assert!(has_repo.user_has_notification(user_id, notif_id).await?);
        assert!(has_repo
            .user_has_notification(Uuid::nil(), notif_id)
            .await
            .is_err());
        Ok(())
    }

    #[tokio::test]
    async fn scoped_user_reads_roll_back_on_query_errors() {
        use sea_orm::DbErr;

        let user_id = Uuid::new_v4();
        let notif_id = Uuid::new_v4();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([scope_row(user_id)])
            .append_query_errors([DbErr::Custom("count fail".into())])
            .append_query_results([scope_row(user_id)])
            .append_query_results([vec![BTreeMap::from([(
                "num_items".to_owned(),
                sea_orm::Value::from(1_i64),
            )])]])
            .append_query_errors([DbErr::Custom("fetch fail".into())])
            .append_query_results([scope_row(user_id)])
            .append_query_errors([DbErr::Custom("unread count fail".into())])
            .append_query_results([scope_row(user_id)])
            .append_query_errors([DbErr::Custom("has fail".into())])
            .into_connection();
        let repo = NotificationReadRepositoryImpl::new(Arc::new(db));
        assert!(repo
            .get_user_notifications(user_id, 0, 10, true)
            .await
            .is_err());
        assert!(repo
            .get_user_notifications(user_id, 0, 10, false)
            .await
            .is_err());
        assert!(repo.count_unread_notifications(user_id).await.is_err());
        assert!(repo.user_has_notification(user_id, notif_id).await.is_err());
    }
}
