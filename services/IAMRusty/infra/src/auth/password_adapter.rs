use super::PasswordService;
use async_trait::async_trait;
use iam_application::usecase::login::PasswordService as AppPasswordService;
use iam_domain::service::auth_service::AuthError;
use std::sync::Arc;
use uuid::Uuid;

/// Adapter that bridges the application's `PasswordService` trait with the infrastructure implementation
pub struct PasswordServiceAdapter {
    password_service: Arc<PasswordService>,
}

impl PasswordServiceAdapter {
    #[must_use]
    pub const fn new(password_service: Arc<PasswordService>) -> Self {
        Self { password_service }
    }
}

#[async_trait]
impl AppPasswordService for PasswordServiceAdapter {
    async fn hash_password(&self, user: Uuid, password: &str) -> Result<String, AuthError> {
        self.password_service
            .hash_password(user, password)
            .await
            .map_err(|e| AuthError::PasswordHashingError(e.to_string()))
    }

    async fn verify_password(
        &self,
        user: Uuid,
        password: &str,
        hash: &str,
    ) -> Result<bool, AuthError> {
        self.password_service
            .verify_password(user, password, hash)
            .await
            .map_err(|e| AuthError::PasswordHashingError(e.to_string()))
    }

    fn needs_upgrade(&self, hash: &str) -> Result<bool, AuthError> {
        self.password_service
            .needs_upgrade(hash)
            .map_err(|e| AuthError::PasswordHashingError(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::{AppPasswordService, Arc, PasswordService, PasswordServiceAdapter, Uuid};
    const ACCOUNT: Uuid = Uuid::from_u128(42);

    #[tokio::test]
    async fn test_password_hashing_and_verification() {
        let password_service = Arc::new(PasswordService::fixture());
        let adapter = PasswordServiceAdapter::new(password_service);

        let password = "test_password_123";

        // Hash the password
        let hash = adapter.hash_password(ACCOUNT, password).await.unwrap();

        // Verify correct password
        assert!(adapter
            .verify_password(ACCOUNT, password, &hash)
            .await
            .unwrap());

        // Verify incorrect password
        assert!(!adapter
            .verify_password(ACCOUNT, "wrong_password", &hash)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn test_different_passwords_produce_different_hashes() {
        let password_service = Arc::new(PasswordService::fixture());
        let adapter = PasswordServiceAdapter::new(password_service);

        let hash1 = adapter.hash_password(ACCOUNT, "password1").await.unwrap();
        let hash2 = adapter.hash_password(ACCOUNT, "password2").await.unwrap();

        let distinct = hash1 != hash2;
        assert!(distinct, "different passwords must yield distinct records");
    }

    #[tokio::test]
    async fn test_same_password_produces_different_hashes_due_to_salt() {
        let password_service = Arc::new(PasswordService::fixture());
        let adapter = PasswordServiceAdapter::new(password_service);

        let password = "same_password";

        let hash1 = adapter.hash_password(ACCOUNT, password).await.unwrap();
        let hash2 = adapter.hash_password(ACCOUNT, password).await.unwrap();

        // Different salts should produce different hashes
        let distinct = hash1 != hash2;
        assert!(distinct, "each operation requires a fresh salt");

        // But both should verify correctly
        assert!(adapter
            .verify_password(ACCOUNT, password, &hash1)
            .await
            .unwrap());
        assert!(adapter
            .verify_password(ACCOUNT, password, &hash2)
            .await
            .unwrap());
    }
}
