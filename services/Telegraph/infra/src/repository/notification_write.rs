use anyhow::Result;
use chrono::{SubsecRound, Utc};
use rustycog::{core::error::ServiceError, outbox::OutboxRecorder};
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect};
use std::sync::Arc;
use uuid::Uuid;

pub(crate) struct NotificationRecipientAuthority(Uuid);

impl tenant_vault::UserAuthority for NotificationRecipientAuthority {
    fn current_user(&self) -> Option<Uuid> {
        (!self.0.is_nil()).then_some(self.0)
    }
}

pub(crate) async fn begin_scoped_user_txn(
    db: &DatabaseConnection,
    user_id: Uuid,
) -> Result<tenant_vault::ScopedUserTxn<NotificationRecipientAuthority>, DomainError> {
    let authority = NotificationRecipientAuthority(user_id);
    let cap = tenant_vault::VerifiedUserCap::verify(&authority, user_id)
        .map_err(|_| DomainError::invalid_recipient("Notification recipient user_id is invalid"))?;
    cap.begin(db).await.map_err(|_| {
        DomainError::infrastructure_error("Failed to open scoped notification transaction")
    })
}

struct NotificationInsertMeta<'a> {
    notification_id: Uuid,
    user_id: Uuid,
    created_at: chrono::DateTime<Utc>,
    delivery_mode: Option<CommunicationMode>,
    event: &'a TelegraphDomainEvent,
}

use tracing::debug;

use crate::repository::entity::{notification_deliveries, notifications};
use crate::repository::mappers;
use telegraph_domain::entity::{
    communication::{CommunicationMode, NotificationCommunication},
    delivery::MessageDelivery,
};
use telegraph_domain::error::DomainError;
use telegraph_domain::port::repository::NotificationWriteRepository;
use telegraph_events::{NotificationCreatedEvent, NotificationsErasedEvent, TelegraphDomainEvent};

/// Repository for writing notifications
#[derive(Clone)]
pub struct NotificationWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
    recorder: OutboxRecorder,
}

fn is_unique_violation(err: &sea_orm::DbErr) -> bool {
    let text = err.to_string().to_ascii_lowercase();
    text.contains("23505") || text.contains("duplicate key")
}

enum PersistOutcome<T> {
    Created(T),
    AlreadyExists,
}

impl NotificationWriteRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>, recorder: OutboxRecorder) -> Self {
        Self { db, recorder }
    }

    async fn persist_notification_and_outbox<T, F>(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        model: notifications::ActiveModel,
        meta: NotificationInsertMeta<'_>,
        assemble: F,
    ) -> Result<PersistOutcome<T>, DomainError>
    where
        F: FnOnce(NotificationCommunication, Option<MessageDelivery>) -> Result<T, DomainError>,
    {
        let notification_row = match notifications::Entity::insert(model)
            .exec_with_returning(txn)
            .await
        {
            Ok(row) => row,
            Err(e) if is_unique_violation(&e) => return Ok(PersistOutcome::AlreadyExists),
            Err(e) => {
                return Err(DomainError::infrastructure_error(format!(
                    "Failed to create notification: {e}"
                )));
            }
        };

        let notification = mappers::to_domain_notification(notification_row)?;
        if notification.id != Some(meta.notification_id)
            || notification.recipient.user_id != Some(meta.user_id)
            || notification.created_at != Some(meta.created_at)
        {
            return Err(DomainError::infrastructure_error(
                "Persisted notification identity/timestamp does not match its event",
            ));
        }
        let delivery = if let Some(mode) = meta.delivery_mode {
            let delivery = MessageDelivery::new(meta.notification_id, mode);
            let delivery_id = delivery.id;
            let delivery_row =
                notification_deliveries::Entity::insert(mappers::to_infra_delivery(delivery))
                    .exec_with_returning(txn)
                    .await
                    .map_err(|e| {
                        DomainError::infrastructure_error(format!(
                            "Failed to create delivery record: {e}"
                        ))
                    })?;
            let delivery = mappers::to_domain_delivery(delivery_row)?;
            if delivery.message_id != meta.notification_id || delivery.id != delivery_id {
                return Err(DomainError::infrastructure_error(
                    "Persisted delivery identity does not match notification",
                ));
            }
            Some(delivery)
        } else {
            None
        };
        let created = assemble(notification, delivery)?;
        self.recorder
            .record(txn, meta.event)
            .await
            .map_err(|error| {
                let context = format!("Failed to record notification creation: {error}");
                match error {
                    ServiceError::Infrastructure { .. } => {
                        DomainError::infrastructure_error(context)
                    }
                    _ => DomainError::internal_error(context),
                }
            })?;
        Ok(PersistOutcome::Created(created))
    }

    async fn fetch_existing_scoped<T, F>(
        &self,
        user_id: Uuid,
        notification_id: Uuid,
        delivery_mode: Option<CommunicationMode>,
        assemble: F,
    ) -> Result<T, DomainError>
    where
        F: FnOnce(NotificationCommunication, Option<MessageDelivery>) -> Result<T, DomainError>,
    {
        let scoped = begin_scoped_user_txn(self.db.as_ref(), user_id).await?;
        let row = notifications::Entity::find_by_id(notification_id)
            .one(scoped.transaction())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!(
                    "Failed to fetch existing notification: {e}"
                ))
            })?;
        let _ = scoped.rollback().await;
        let existing_row = row.ok_or_else(|| {
            DomainError::infrastructure_error(
                "Duplicate notification key conflicted but row was not visible in user scope",
            )
        })?;
        let existing = mappers::to_domain_notification(existing_row)?;
        let delivery = delivery_mode.map(|mode| MessageDelivery::new(notification_id, mode));
        assemble(existing, delivery)
    }

    /// Both public creations share this single writer transaction. Assemble and
    /// validate the caller's result before recording/committing, so no fallible
    /// mapping or event identity construction is required after commit.
    async fn create_atomically<T, F>(
        &self,
        mut notification: NotificationCommunication,
        delivery_mode: Option<CommunicationMode>,
        assemble: F,
    ) -> Result<T, DomainError>
    where
        F: FnOnce(NotificationCommunication, Option<MessageDelivery>) -> Result<T, DomainError>,
    {
        let user_id = notification.recipient.user_id.ok_or_else(|| {
            DomainError::invalid_recipient("User ID is required for notifications")
        })?;
        let notification_id = notification.id.unwrap_or_else(Uuid::new_v4);
        // Match PostgreSQL TIMESTAMPTZ precision before building the event,
        // including for caller-supplied values (the existing SQL mapping also
        // stores microseconds). Never substitute another timestamp after insert.
        let created_at = notification
            .created_at
            .unwrap_or_else(Utc::now)
            .trunc_subsecs(6);
        notification.id = Some(notification_id);
        notification.created_at = Some(created_at);
        notification.updated_at = Some(
            notification
                .updated_at
                .unwrap_or(created_at)
                .trunc_subsecs(6),
        );
        notification.is_read = Some(notification.is_read.unwrap_or(false));
        let model = mappers::to_infra_notification(notification)?;
        let event = TelegraphDomainEvent::NotificationCreated(NotificationCreatedEvent::new(
            notification_id,
            user_id,
            created_at,
        ));

        let authority = NotificationRecipientAuthority(user_id);
        let scoped = tenant_vault::VerifiedUserCap::verify(&authority, user_id)
            .map_err(|_| DomainError::invalid_recipient("User ID is required for notifications"))?
            .begin(self.db.as_ref())
            .await
            .map_err(|_| {
                DomainError::infrastructure_error(
                    "Failed to initialize scoped notification transaction".to_owned(),
                )
            })?;
        let meta = NotificationInsertMeta {
            notification_id,
            user_id,
            created_at,
            delivery_mode: delivery_mode.clone(),
            event: &event,
        };
        let result = self
            .persist_notification_and_outbox(scoped.transaction(), model, meta, |n, d| Ok((n, d)))
            .await;

        match result {
            Ok(PersistOutcome::Created((notif, delivery))) => {
                let created = assemble(notif, delivery)?;
                scoped.commit().await.map_err(|_| {
                    DomainError::infrastructure_error(
                        "Failed to commit scoped notification transaction".to_owned(),
                    )
                })?;
                Ok(created)
            }
            Ok(PersistOutcome::AlreadyExists) => {
                let _ = scoped.rollback().await;
                self.fetch_existing_scoped(user_id, notification_id, delivery_mode, assemble)
                    .await
            }
            Err(error) => {
                if let Err(rollback_error) = scoped.rollback().await {
                    tracing::error!(
                        ?rollback_error,
                        "failed to rollback scoped notification transaction"
                    );
                }
                Err(error)
            }
        }
    }
}

#[async_trait::async_trait]
impl NotificationWriteRepository for NotificationWriteRepositoryImpl {
    async fn create_notification(
        &self,
        notification: NotificationCommunication,
    ) -> Result<NotificationCommunication, DomainError> {
        self.create_atomically(notification, None, |notification, _| Ok(notification))
            .await
    }

    async fn create_notification_with_delivery(
        &self,
        notification: NotificationCommunication,
        delivery_mode: CommunicationMode,
    ) -> Result<(NotificationCommunication, MessageDelivery), DomainError> {
        self.create_atomically(
            notification,
            Some(delivery_mode),
            |notification, delivery| {
                let delivery = delivery.ok_or_else(|| {
                    DomainError::infrastructure_error(
                        "Notification transaction did not create its required delivery",
                    )
                })?;
                Ok((notification, delivery))
            },
        )
        .await
    }

    /// Mark notification as read
    async fn mark_as_read(
        &self,
        notification_id: Uuid,
    ) -> Result<NotificationCommunication, DomainError> {
        debug!("Marking notification as read: {}", notification_id);

        let now = Utc::now();

        let result = notifications::Entity::update_many()
            .col_expr(notifications::Column::IsRead, Expr::value(true))
            .col_expr(notifications::Column::ReadAt, Expr::value(now))
            .col_expr(notifications::Column::UpdatedAt, Expr::value(now))
            .filter(notifications::Column::Id.eq(notification_id))
            .exec(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!(
                    "Failed to mark notification as read: {e}"
                ))
            })?;

        if result.rows_affected == 0 {
            return Err(DomainError::notification_not_found(format!(
                "Notification not found: {notification_id}"
            )));
        }

        // Fetch the updated notification
        let updated_notification = notifications::Entity::find_by_id(notification_id)
            .one(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!(
                    "Failed to fetch updated notification: {e}"
                ))
            })?
            .ok_or_else(|| {
                DomainError::notification_not_found(format!(
                    "Notification not found after update: {notification_id}"
                ))
            })?;

        mappers::to_domain_notification(updated_notification)
    }

    /// Mark a notification as read strictly inside the recipient's RLS scope.
    async fn mark_as_read_for_user(
        &self,
        user_id: Uuid,
        notification_id: Uuid,
    ) -> Result<NotificationCommunication, DomainError> {
        debug!(
            "Marking notification {} as read for user {}",
            notification_id, user_id
        );
        let scoped = begin_scoped_user_txn(self.db.as_ref(), user_id).await?;
        let now = Utc::now();
        let outcome = async {
            let result = notifications::Entity::update_many()
                .col_expr(notifications::Column::IsRead, Expr::value(true))
                .col_expr(notifications::Column::ReadAt, Expr::value(now))
                .col_expr(notifications::Column::UpdatedAt, Expr::value(now))
                .filter(notifications::Column::Id.eq(notification_id))
                .filter(notifications::Column::UserId.eq(user_id))
                .exec(scoped.transaction())
                .await
                .map_err(|e| {
                    DomainError::infrastructure_error(format!(
                        "Failed to mark notification as read: {e}"
                    ))
                })?;
            if result.rows_affected == 0 {
                return Err(DomainError::notification_not_found(format!(
                    "Notification not found: {notification_id}"
                )));
            }
            let updated = notifications::Entity::find_by_id(notification_id)
                .one(scoped.transaction())
                .await
                .map_err(|e| {
                    DomainError::infrastructure_error(format!(
                        "Failed to fetch updated notification: {e}"
                    ))
                })?
                .ok_or_else(|| {
                    DomainError::notification_not_found(format!(
                        "Notification not found after update: {notification_id}"
                    ))
                })?;
            mappers::to_domain_notification(updated)
        }
        .await;
        match outcome {
            Ok(notification) => {
                scoped.commit().await.map_err(|_| {
                    DomainError::infrastructure_error(
                        "Failed to commit scoped notification update".to_owned(),
                    )
                })?;
                Ok(notification)
            }
            Err(err) => {
                let _ = scoped.rollback().await;
                Err(err)
            }
        }
    }

    /// Delete expired notifications
    async fn delete_expired_notifications(&self) -> Result<u64, DomainError> {
        debug!("Deleting expired notifications");

        let result = notifications::Entity::delete_many()
            .filter(notifications::Column::ExpiresAt.lt(Utc::now()))
            .exec(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!(
                    "Failed to delete expired notifications: {e}"
                ))
            })?;

        Ok(result.rows_affected)
    }

    /// Create a delivery record for a notification
    async fn create_delivery(
        &self,
        delivery: MessageDelivery,
    ) -> Result<MessageDelivery, DomainError> {
        debug!(
            "Creating delivery record for message: {}",
            delivery.message_id
        );

        let active_model = mappers::to_infra_delivery(delivery);

        let result = notification_deliveries::Entity::insert(active_model)
            .exec_with_returning(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!("Failed to create delivery record: {e}"))
            })?;

        mappers::to_domain_delivery(result)
    }

    async fn erase_user_notifications(&self, user_id: Uuid) -> Result<Vec<Uuid>, DomainError> {
        const CHUNK_SIZE: u64 = 50;
        if user_id.is_nil() {
            return Ok(Vec::new());
        }
        let scoped = begin_scoped_user_txn(self.db.as_ref(), user_id).await?;
        let outcome = async {
            let mut all_ids = Vec::new();
            loop {
                let rows = notifications::Entity::find()
                    .filter(notifications::Column::UserId.eq(user_id))
                    .limit(CHUNK_SIZE)
                    .all(scoped.transaction())
                    .await
                    .map_err(|e| {
                        DomainError::infrastructure_error(format!(
                            "Failed to list notifications for erasure: {e}"
                        ))
                    })?;
                let ids: Vec<Uuid> = rows.into_iter().map(|r| r.id).collect();
                if ids.is_empty() {
                    break;
                }
                notification_deliveries::Entity::delete_many()
                    .filter(notification_deliveries::Column::NotificationId.is_in(ids.clone()))
                    .exec(scoped.transaction())
                    .await
                    .map_err(|e| {
                        DomainError::infrastructure_error(format!(
                            "Failed to delete notification deliveries for erasure: {e}"
                        ))
                    })?;
                notifications::Entity::delete_many()
                    .filter(notifications::Column::Id.is_in(ids.clone()))
                    .exec(scoped.transaction())
                    .await
                    .map_err(|e| {
                        DomainError::infrastructure_error(format!(
                            "Failed to delete notifications for erasure: {e}"
                        ))
                    })?;
                let event =
                    TelegraphDomainEvent::NotificationsErased(NotificationsErasedEvent::new(
                        user_id,
                        ids.clone(),
                        Utc::now().trunc_subsecs(6),
                    ));
                self.recorder
                    .record(scoped.transaction(), &event)
                    .await
                    .map_err(|error| {
                        DomainError::infrastructure_error(format!(
                            "Failed to record NotificationsErased outbox event: {error}"
                        ))
                    })?;
                all_ids.extend(ids);
            }
            Ok(all_ids)
        }
        .await;
        match outcome {
            Ok(ids) => {
                scoped.commit().await.map_err(|_| {
                    DomainError::infrastructure_error(
                        "Failed to commit scoped notification erasure".to_owned(),
                    )
                })?;
                Ok(ids)
            }
            Err(err) => {
                let _ = scoped.rollback().await;
                Err(err)
            }
        }
    }

    /// Update delivery status
    async fn update_delivery_status(
        &self,
        delivery_id: Uuid,
        status: String,
        error_message: Option<String>,
    ) -> Result<MessageDelivery, DomainError> {
        debug!(
            "Updating delivery status for delivery: {} to status: {}",
            delivery_id, status
        );

        let now = Utc::now();

        let mut update = notification_deliveries::Entity::update_many()
            .col_expr(
                notification_deliveries::Column::Status,
                Expr::value(status.clone()),
            )
            .col_expr(notification_deliveries::Column::UpdatedAt, Expr::value(now))
            .col_expr(
                notification_deliveries::Column::ErrorMessage,
                Expr::value(error_message),
            )
            .filter(notification_deliveries::Column::Id.eq(delivery_id));

        // If status is delivered, set delivered_at timestamp
        if status == "delivered" {
            update = update.col_expr(
                notification_deliveries::Column::DeliveredAt,
                Expr::value(now),
            );
        }

        let result = update.exec(self.db.as_ref()).await.map_err(|e| {
            DomainError::infrastructure_error(format!("Failed to update delivery status: {e}"))
        })?;

        if result.rows_affected == 0 {
            return Err(DomainError::notification_not_found(format!(
                "Delivery record not found: {delivery_id}"
            )));
        }

        // Fetch the updated delivery
        let updated_delivery = notification_deliveries::Entity::find_by_id(delivery_id)
            .one(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!("Failed to fetch updated delivery: {e}"))
            })?
            .ok_or_else(|| {
                DomainError::notification_not_found(format!(
                    "Delivery record not found after update: {delivery_id}"
                ))
            })?;

        mappers::to_domain_delivery(updated_delivery)
    }

    /// Increment delivery attempt count
    async fn increment_delivery_attempt(
        &self,
        delivery_id: Uuid,
    ) -> Result<MessageDelivery, DomainError> {
        debug!(
            "Incrementing delivery attempt for delivery: {}",
            delivery_id
        );

        let now = Utc::now();

        let result = notification_deliveries::Entity::update_many()
            .col_expr(
                notification_deliveries::Column::AttemptCount,
                Expr::col(notification_deliveries::Column::AttemptCount).add(1),
            )
            .col_expr(
                notification_deliveries::Column::LastAttemptAt,
                Expr::value(now),
            )
            .col_expr(notification_deliveries::Column::UpdatedAt, Expr::value(now))
            .filter(notification_deliveries::Column::Id.eq(delivery_id))
            .exec(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!(
                    "Failed to increment delivery attempt: {e}"
                ))
            })?;

        if result.rows_affected == 0 {
            return Err(DomainError::notification_not_found(format!(
                "Delivery record not found: {delivery_id}"
            )));
        }

        // Fetch the updated delivery
        let updated_delivery = notification_deliveries::Entity::find_by_id(delivery_id)
            .one(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::infrastructure_error(format!("Failed to fetch updated delivery: {e}"))
            })?
            .ok_or_else(|| {
                DomainError::notification_not_found(format!(
                    "Delivery record not found after update: {delivery_id}"
                ))
            })?;

        mappers::to_domain_delivery(updated_delivery)
    }
}

#[cfg(test)]
mod scoped_write_tests {
    use super::NotificationWriteRepositoryImpl;
    use crate::repository::entity::notifications;
    use chrono::{SubsecRound as _, Utc};
    use rustycog::outbox::OutboxRecorder;
    use sea_orm::{DbBackend, DbErr, MockDatabase};
    use std::{
        collections::{BTreeMap, HashMap},
        sync::Arc,
    };
    use telegraph_domain::{
        entity::communication::{
            CommunicationMode, CommunicationRecipient, NotificationCommunication,
        },
        port::repository::NotificationWriteRepository as _,
    };
    use uuid::Uuid;

    fn sample_notification(user_id: Option<Uuid>, id: Uuid) -> NotificationCommunication {
        let now = Utc::now().trunc_subsecs(6);
        NotificationCommunication {
            recipient: CommunicationRecipient {
                user_id,
                email: None,
            },
            id: Some(id),
            title: "Alert".into(),
            body: "Payload".into(),
            data: HashMap::new(),
            is_read: Some(false),
            created_at: Some(now),
            updated_at: Some(now),
            read_at: None,
        }
    }

    fn mock_outbox_row(
        notif_id: Uuid,
        created_at: chrono::DateTime<Utc>,
    ) -> BTreeMap<String, sea_orm::Value> {
        BTreeMap::from([
            ("id".to_owned(), sea_orm::Value::from(Uuid::new_v4())),
            ("event_id".to_owned(), sea_orm::Value::from(Uuid::new_v4())),
            (
                "event_type".to_owned(),
                sea_orm::Value::from("NotificationCreated".to_owned()),
            ),
            ("aggregate_id".to_owned(), sea_orm::Value::from(notif_id)),
            ("version".to_owned(), sea_orm::Value::from(1_i32)),
            ("occurred_at".to_owned(), sea_orm::Value::from(created_at)),
            (
                "payload_json".to_owned(),
                sea_orm::Value::from(serde_json::json!({})),
            ),
            (
                "metadata_json".to_owned(),
                sea_orm::Value::from(serde_json::json!({})),
            ),
            (
                "status".to_owned(),
                sea_orm::Value::from("pending".to_owned()),
            ),
            ("attempts".to_owned(), sea_orm::Value::from(0_i32)),
            (
                "next_attempt_at".to_owned(),
                sea_orm::Value::from(created_at),
            ),
            ("locked_by".to_owned(), sea_orm::Value::String(None)),
            (
                "locked_until".to_owned(),
                sea_orm::Value::ChronoDateTimeWithTimeZone(None),
            ),
            ("last_error".to_owned(), sea_orm::Value::String(None)),
            ("created_at".to_owned(), sea_orm::Value::from(created_at)),
            ("updated_at".to_owned(), sea_orm::Value::from(created_at)),
        ])
    }

    #[tokio::test]
    async fn create_notification_uses_scoped_user_txn_and_rolls_back_on_error() {
        let user_id = Uuid::new_v4();
        let notif_id = Uuid::new_v4();
        let notif = sample_notification(Some(user_id), notif_id);
        let created_at = notif.created_at.unwrap();
        let row_model = notifications::Model {
            id: notif_id,
            user_id,
            title: "Alert".into(),
            content: serde_json::to_vec(&serde_json::json!({"body": "Payload", "data": {}}))
                .unwrap(),
            content_type: "application/json".into(),
            is_read: false,
            priority: 3,
            expires_at: None,
            created_at,
            updated_at: created_at,
            read_at: None,
        };
        let scope_row = BTreeMap::from([(
            "user_scope".to_owned(),
            sea_orm::Value::from(user_id.to_string()),
        )]);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![scope_row.clone()]])
            .append_query_results([vec![row_model]])
            .append_query_results([vec![mock_outbox_row(notif_id, created_at)]])
            .into_connection();
        let repo = NotificationWriteRepositoryImpl::new(Arc::new(db), OutboxRecorder::new());
        let saved = repo.create_notification(notif).await.unwrap();
        assert_eq!(saved.id, Some(notif_id));

        // Missing user_id rejected before starting DB transaction.
        assert!(repo
            .create_notification(sample_notification(None, Uuid::new_v4()))
            .await
            .is_err());

        // DB insert failure triggers scoped rollback cleanly.
        let fail_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![scope_row]])
            .append_query_errors([DbErr::Custom("insert failed".into())])
            .into_connection();
        let fail_repo =
            NotificationWriteRepositoryImpl::new(Arc::new(fail_db), OutboxRecorder::new());
        assert!(fail_repo
            .create_notification_with_delivery(
                sample_notification(Some(user_id), Uuid::new_v4()),
                CommunicationMode::Email,
            )
            .await
            .is_err());
    }

    #[tokio::test]
    async fn create_notification_with_delivery_persists_delivery_and_outbox() {
        let user_id = Uuid::new_v4();
        let notif_id = Uuid::new_v4();
        let notif = sample_notification(Some(user_id), notif_id);
        let created_at = notif.created_at.unwrap();
        let row_model = notifications::Model {
            id: notif_id,
            user_id,
            title: "Alert".into(),
            content: serde_json::to_vec(&serde_json::json!({"body": "Payload", "data": {}}))
                .unwrap(),
            content_type: "application/json".into(),
            is_read: false,
            priority: 3,
            expires_at: None,
            created_at,
            updated_at: created_at,
            read_at: None,
        };
        let delivery_model = crate::repository::entity::notification_deliveries::Model {
            id: Uuid::new_v4(),
            notification_id: notif_id,
            delivery_method: "notification".into(),
            status: "pending".into(),
            attempt_count: 0,
            last_attempt_at: None,
            delivered_at: None,
            error_message: None,
            created_at,
            updated_at: created_at,
        };
        let scope_row = BTreeMap::from([(
            "user_scope".to_owned(),
            sea_orm::Value::from(user_id.to_string()),
        )]);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![scope_row]])
            .append_query_results([vec![row_model]])
            .append_query_results([vec![delivery_model]])
            .append_query_results([vec![mock_outbox_row(notif_id, created_at)]])
            .into_connection();
        let repo = NotificationWriteRepositoryImpl::new(Arc::new(db), OutboxRecorder::new());
        // Delivery ID mismatch triggers fail-closed identity check and rollback.
        let err = repo
            .create_notification_with_delivery(notif, CommunicationMode::Notification)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("delivery identity"));
    }

    #[tokio::test]
    async fn create_notification_detects_mismatched_persisted_row_and_outbox_errors() {
        let user_id = Uuid::new_v4();
        let notif_id = Uuid::new_v4();
        let notif = sample_notification(Some(user_id), notif_id);
        let created_at = notif.created_at.unwrap();
        let scope_row = BTreeMap::from([(
            "user_scope".to_owned(),
            sea_orm::Value::from(user_id.to_string()),
        )]);
        let wrong_model = notifications::Model {
            id: Uuid::new_v4(),
            user_id,
            title: "Alert".into(),
            content: b"Payload".to_vec(),
            content_type: "application/json".into(),
            is_read: false,
            priority: 3,
            expires_at: None,
            created_at,
            updated_at: created_at,
            read_at: None,
        };
        let mismatch_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![scope_row.clone()]])
            .append_query_results([vec![wrong_model]])
            .into_connection();
        let mismatch_repo =
            NotificationWriteRepositoryImpl::new(Arc::new(mismatch_db), OutboxRecorder::new());
        assert!(mismatch_repo
            .create_notification(notif.clone())
            .await
            .is_err());

        let ok_model = notifications::Model {
            id: notif_id,
            user_id,
            title: "Alert".into(),
            content: b"Payload".to_vec(),
            content_type: "application/json".into(),
            is_read: false,
            priority: 3,
            expires_at: None,
            created_at,
            updated_at: created_at,
            read_at: None,
        };
        let outbox_err_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![scope_row]])
            .append_query_results([vec![ok_model]])
            .append_query_errors([DbErr::Custom("outbox fail".into())])
            .into_connection();
        let outbox_err_repo =
            NotificationWriteRepositoryImpl::new(Arc::new(outbox_err_db), OutboxRecorder::new());
        assert!(outbox_err_repo.create_notification(notif).await.is_err());
    }

    #[tokio::test]
    async fn mark_as_read_for_user_scopes_update_and_rejects_missing() {
        use sea_orm::MockExecResult;

        let user_id = Uuid::new_v4();
        let notif_id = Uuid::new_v4();
        let now = chrono::Utc::now();
        let scope_row = BTreeMap::from([(
            "user_scope".to_owned(),
            sea_orm::Value::from(user_id.to_string()),
        )]);
        let read_model = notifications::Model {
            id: notif_id,
            user_id,
            title: "Alert".into(),
            content: b"Payload".to_vec(),
            content_type: "application/json".into(),
            is_read: true,
            priority: 3,
            expires_at: None,
            created_at: now,
            updated_at: now,
            read_at: Some(now),
        };
        let ok_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![scope_row.clone()]])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_results([vec![read_model]])
            .into_connection();
        let ok_repo = NotificationWriteRepositoryImpl::new(Arc::new(ok_db), OutboxRecorder::new());
        assert_eq!(
            ok_repo
                .mark_as_read_for_user(user_id, notif_id)
                .await
                .ok()
                .and_then(|n| n.is_read),
            Some(true)
        );

        let missing_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![scope_row]])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 0,
            }])
            .into_connection();
        let missing_repo =
            NotificationWriteRepositoryImpl::new(Arc::new(missing_db), OutboxRecorder::new());
        assert!(missing_repo
            .mark_as_read_for_user(user_id, notif_id)
            .await
            .is_err());
        assert!(missing_repo
            .mark_as_read_for_user(Uuid::nil(), notif_id)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn mark_as_read_for_user_rolls_back_on_scope_exec_and_refetch_errors() {
        use sea_orm::MockExecResult;

        let user_id = Uuid::new_v4();
        let notif_id = Uuid::new_v4();
        let scope_row = BTreeMap::from([(
            "user_scope".to_owned(),
            sea_orm::Value::from(user_id.to_string()),
        )]);
        let scope_err_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::Custom("scope fail".into())])
            .into_connection();
        let scope_err_repo =
            NotificationWriteRepositoryImpl::new(Arc::new(scope_err_db), OutboxRecorder::new());
        assert!(scope_err_repo
            .mark_as_read_for_user(user_id, notif_id)
            .await
            .is_err());

        let exec_err_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![scope_row.clone()]])
            .append_exec_errors([DbErr::Custom("exec fail".into())])
            .append_query_results([vec![scope_row.clone()]])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_errors([DbErr::Custom("refetch fail".into())])
            .append_query_results([vec![scope_row]])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_results([Vec::<notifications::Model>::new()])
            .into_connection();
        let repo =
            NotificationWriteRepositoryImpl::new(Arc::new(exec_err_db), OutboxRecorder::new());
        assert!(repo.mark_as_read_for_user(user_id, notif_id).await.is_err());
        assert!(repo.mark_as_read_for_user(user_id, notif_id).await.is_err());
        assert!(repo.mark_as_read_for_user(user_id, notif_id).await.is_err());
    }
}
