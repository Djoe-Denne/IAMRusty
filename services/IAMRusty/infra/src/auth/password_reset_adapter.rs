use super::PasswordService;
use async_trait::async_trait;
use iam_application::usecase::password_reset::PasswordResetError;
use iam_application::usecase::password_reset::PasswordService as PasswordResetPasswordService;
use std::sync::Arc;
use uuid::Uuid;

/// Adapter that bridges the password reset use case's `PasswordService` trait with the infrastructure implementation
pub struct PasswordResetServiceAdapter {
    password_service: Arc<PasswordService>,
}

impl PasswordResetServiceAdapter {
    #[must_use]
    pub const fn new(password_service: Arc<PasswordService>) -> Self {
        Self { password_service }
    }
}

#[async_trait]
impl PasswordResetPasswordService for PasswordResetServiceAdapter {
    async fn hash_password(
        &self,
        user: Uuid,
        password: &str,
    ) -> Result<String, PasswordResetError> {
        self.password_service
            .hash_password(user, password)
            .await
            .map_err(|e| PasswordResetError::ServiceError(e.to_string()))
    }

    async fn verify_password(
        &self,
        user: Uuid,
        password: &str,
        hash: &str,
    ) -> Result<bool, PasswordResetError> {
        self.password_service
            .verify_password(user, password, hash)
            .await
            .map_err(|e| PasswordResetError::ServiceError(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Arc, PasswordResetPasswordService, PasswordResetServiceAdapter, PasswordService, Uuid,
    };
    const ACCOUNT: Uuid = Uuid::from_u128(42);

    #[tokio::test]
    async fn test_hash_password() {
        let password_service = Arc::new(PasswordService::fixture());
        let adapter = PasswordResetServiceAdapter::new(password_service);

        let password = "test_password_123";
        let result = adapter.hash_password(ACCOUNT, password).await;

        assert!(result.is_ok());
        let hash = result.unwrap();
        let has_hash = !hash.is_empty();
        assert!(has_hash, "password reset hash is present");
        let protected = hash != password;
        assert!(protected, "the submitted password must not be stored");
    }

    #[tokio::test]
    async fn test_verify_password() {
        let password_service = Arc::new(PasswordService::fixture());
        let adapter = PasswordResetServiceAdapter::new(password_service.clone());

        let password = "test_password_123";

        // First hash the password using the underlying service
        let hash = password_service
            .hash_password(ACCOUNT, password)
            .await
            .unwrap();

        // Then verify it using the adapter
        let result = adapter.verify_password(ACCOUNT, password, &hash).await;

        assert!(result.is_ok());
        assert!(result.unwrap());

        // Test with wrong password
        let wrong_result = adapter
            .verify_password(ACCOUNT, "wrong_password", &hash)
            .await;
        assert!(wrong_result.is_ok());
        assert!(!wrong_result.unwrap());
    }
}
