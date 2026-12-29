use crate::entity::communication::{CommunicationMode, NotificationCommunication};
use crate::entity::delivery::MessageDelivery;
use crate::error::DomainError;
use crate::port::repository::NotificationRepository;
use std::sync::Arc;
use uuid::Uuid;

#[async_trait::async_trait]
pub trait NotificationService: Send + Sync {
    async fn create_notification(
        &self,
        notification: NotificationCommunication,
    ) -> Result<NotificationCommunication, DomainError>;

    async fn create_notification_with_delivery(
        &self,
        notification: NotificationCommunication,
        delivery_mode: CommunicationMode,
    ) -> Result<(NotificationCommunication, MessageDelivery), DomainError>;

    async fn create_delivery(
        &self,
        delivery: MessageDelivery,
    ) -> Result<MessageDelivery, DomainError>;

    async fn get_user_notifications(
        &self,
        user_id: Uuid,
        page: u8,
        per_page: u8,
        unread_only: bool,
    ) -> Result<(Vec<NotificationCommunication>, u64), DomainError>;

    async fn count_unread_notifications(&self, user_id: Uuid) -> Result<u64, DomainError>;

    async fn mark_notification_as_read(
        &self,
        notification_id: Uuid,
        user_id: Uuid,
    ) -> Result<NotificationCommunication, DomainError>;

    async fn user_has_notification(&self, user_id: Uuid, notification_id: Uuid) -> bool;

    async fn erase_user_notifications(&self, user_id: Uuid) -> Result<Vec<Uuid>, DomainError> {
        let _ = user_id;
        Ok(Vec::new())
    }
}

pub struct NotificationServiceImpl<NR> {
    notification_repo: Arc<NR>,
}

impl<NR> NotificationServiceImpl<NR>
where
    NR: Send + Sync,
{
    pub const fn new(notification_repo: Arc<NR>) -> Self {
        Self { notification_repo }
    }
}

#[async_trait::async_trait]
impl<NR> NotificationService for NotificationServiceImpl<NR>
where
    NR: NotificationRepository + Send + Sync,
{
    async fn create_notification(
        &self,
        notification: NotificationCommunication,
    ) -> Result<NotificationCommunication, DomainError> {
        self.notification_repo
            .create_notification(notification)
            .await
    }

    async fn create_notification_with_delivery(
        &self,
        notification: NotificationCommunication,
        delivery_mode: CommunicationMode,
    ) -> Result<(NotificationCommunication, MessageDelivery), DomainError> {
        self.notification_repo
            .create_notification_with_delivery(notification, delivery_mode)
            .await
    }

    async fn create_delivery(
        &self,
        delivery: MessageDelivery,
    ) -> Result<MessageDelivery, DomainError> {
        self.notification_repo.create_delivery(delivery).await
    }

    /// Get notifications for a user with pagination and filtering
    async fn get_user_notifications(
        &self,
        user_id: Uuid,
        page: u8,
        per_page: u8,
        unread_only: bool,
    ) -> Result<(Vec<NotificationCommunication>, u64), DomainError> {
        self.notification_repo
            .get_user_notifications(user_id, page, per_page, unread_only)
            .await
    }

    /// Count unread notifications for a user
    async fn count_unread_notifications(&self, user_id: Uuid) -> Result<u64, DomainError> {
        self.notification_repo
            .count_unread_notifications(user_id)
            .await
    }

    /// Mark a notification as read
    async fn mark_notification_as_read(
        &self,
        notification_id: Uuid,
        user_id: Uuid,
    ) -> Result<NotificationCommunication, DomainError> {
        if self
            .notification_repo
            .user_has_notification(user_id, notification_id)
            .await?
        {
            return self
                .notification_repo
                .mark_as_read_for_user(user_id, notification_id)
                .await;
        }
        // Under RLS-enforced roles (`telegraph_app`), other users' rows are
        // invisible and return NotFound; under privileged fixtures, surface
        // Unauthorized when another user's notification exists.
        if let Some(notification) = self
            .notification_repo
            .get_notification(notification_id)
            .await?
        {
            if notification.recipient.user_id != Some(user_id) {
                return Err(DomainError::unauthorized(
                    "Notification does not belong to this user".to_string(),
                ));
            }
            return self
                .notification_repo
                .mark_as_read_for_user(user_id, notification_id)
                .await;
        }
        Err(DomainError::notification_not_found(format!(
            "Notification not found: {notification_id}"
        )))
    }

    async fn user_has_notification(&self, user_id: Uuid, notification_id: Uuid) -> bool {
        self.notification_repo
            .user_has_notification(user_id, notification_id)
            .await
            .unwrap_or(false)
    }

    async fn erase_user_notifications(&self, user_id: Uuid) -> Result<Vec<Uuid>, DomainError> {
        self.notification_repo
            .erase_user_notifications(user_id)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::{NotificationService, NotificationServiceImpl};
    use crate::entity::communication::{
        CommunicationMode, CommunicationRecipient, NotificationCommunication,
    };
    use crate::entity::delivery::MessageDelivery;
    use crate::error::DomainError;
    use crate::port::repository::{
        NotificationReadRepository, NotificationRepository, NotificationWriteRepository,
    };
    use std::collections::HashMap;
    use std::sync::Arc;
    use uuid::Uuid;

    struct StubRepo {
        owner: Uuid,
        notif_id: Uuid,
        visible_cross_user: bool,
    }

    impl StubRepo {
        fn sample(&self) -> NotificationCommunication {
            NotificationCommunication {
                recipient: CommunicationRecipient {
                    user_id: Some(self.owner),
                    email: None,
                },
                id: Some(self.notif_id),
                title: "Title".into(),
                body: "Body".into(),
                data: HashMap::new(),
                is_read: Some(false),
                created_at: None,
                updated_at: None,
                read_at: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl NotificationReadRepository for StubRepo {
        async fn get_user_notifications(
            &self,
            _: Uuid,
            _: u8,
            _: u8,
            _: bool,
        ) -> Result<(Vec<NotificationCommunication>, u64), DomainError> {
            Ok((vec![], 0))
        }
        async fn get_notification(
            &self,
            id: Uuid,
        ) -> Result<Option<NotificationCommunication>, DomainError> {
            Ok((self.visible_cross_user && id == self.notif_id).then(|| self.sample()))
        }
        async fn get_notification_deliveries(
            &self,
            _: Uuid,
        ) -> Result<Vec<MessageDelivery>, DomainError> {
            Ok(vec![])
        }
        async fn count_unread_notifications(&self, _: Uuid) -> Result<u64, DomainError> {
            Ok(0)
        }
        async fn user_has_notification(
            &self,
            user_id: Uuid,
            id: Uuid,
        ) -> Result<bool, DomainError> {
            Ok(user_id == self.owner && id == self.notif_id)
        }
    }

    #[async_trait::async_trait]
    impl NotificationWriteRepository for StubRepo {
        async fn create_notification(
            &self,
            n: NotificationCommunication,
        ) -> Result<NotificationCommunication, DomainError> {
            Ok(n)
        }
        async fn create_notification_with_delivery(
            &self,
            n: NotificationCommunication,
            mode: CommunicationMode,
        ) -> Result<(NotificationCommunication, MessageDelivery), DomainError> {
            Ok((n, MessageDelivery::new(self.notif_id, mode)))
        }
        async fn mark_as_read(&self, _: Uuid) -> Result<NotificationCommunication, DomainError> {
            let mut n = self.sample();
            n.is_read = Some(true);
            Ok(n)
        }
        async fn delete_expired_notifications(&self) -> Result<u64, DomainError> {
            Ok(0)
        }
        async fn create_delivery(
            &self,
            d: MessageDelivery,
        ) -> Result<MessageDelivery, DomainError> {
            Ok(d)
        }
        async fn update_delivery_status(
            &self,
            id: Uuid,
            _: String,
            _: Option<String>,
        ) -> Result<MessageDelivery, DomainError> {
            Ok(MessageDelivery::new(id, CommunicationMode::Email))
        }
        async fn increment_delivery_attempt(
            &self,
            id: Uuid,
        ) -> Result<MessageDelivery, DomainError> {
            Ok(MessageDelivery::new(id, CommunicationMode::Email))
        }
    }

    impl NotificationRepository for StubRepo {}

    #[tokio::test]
    async fn mark_notification_as_read_scopes_owner_and_handles_rls_vs_unauthorized() {
        let owner = Uuid::new_v4();
        let other = Uuid::new_v4();
        let notif_id = Uuid::new_v4();

        let rls_svc = NotificationServiceImpl::new(Arc::new(StubRepo {
            owner,
            notif_id,
            visible_cross_user: false,
        }));
        assert_eq!(
            rls_svc
                .mark_notification_as_read(notif_id, owner)
                .await
                .ok()
                .and_then(|n| n.is_read),
            Some(true)
        );
        assert!(matches!(
            rls_svc.mark_notification_as_read(notif_id, other).await,
            Err(DomainError::NotificationNotFound(_))
        ));

        let admin_svc = NotificationServiceImpl::new(Arc::new(StubRepo {
            owner,
            notif_id,
            visible_cross_user: true,
        }));
        assert!(matches!(
            admin_svc.mark_notification_as_read(notif_id, other).await,
            Err(DomainError::Unauthorized(_))
        ));

        let repo = StubRepo {
            owner,
            notif_id,
            visible_cross_user: false,
        };
        assert_eq!(
            repo.get_user_notifications(owner, 0, 10, false)
                .await
                .ok()
                .map(|(_, t)| t),
            Some(0)
        );
        assert_eq!(
            repo.get_notification_deliveries(notif_id)
                .await
                .ok()
                .map(|v| v.len()),
            Some(0)
        );
        assert_eq!(repo.count_unread_notifications(owner).await.ok(), Some(0));
        let sample = repo.sample();
        assert!(repo.create_notification(sample.clone()).await.is_ok());
        assert!(repo
            .create_notification_with_delivery(sample, CommunicationMode::Email)
            .await
            .is_ok());
        assert_eq!(repo.delete_expired_notifications().await.ok(), Some(0));
        let delivery = MessageDelivery::new(notif_id, CommunicationMode::Email);
        assert!(repo.create_delivery(delivery).await.is_ok());
        assert!(repo
            .update_delivery_status(notif_id, "sent".into(), None)
            .await
            .is_ok());
        assert!(repo.increment_delivery_attempt(notif_id).await.is_ok());
    }
}
