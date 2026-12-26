use super::*;
use crate::entity::provider::Provider;
use crate::entity::registration_token::{ProviderInfo, RegistrationTokenClaims};
use crate::port::repository::{
    EmailVerificationReadRepository, EmailVerificationWriteRepository, UserEmailReadRepository,
    UserEmailWriteRepository, UserReadRepository, UserWriteRepository,
};
use std::sync::atomic::{AtomicUsize, Ordering};

struct StubRepo {
    email: Option<UserEmail>,
}

#[async_trait]
impl UserReadRepository for StubRepo {
    type Error = DomainError;
    async fn find_by_id(&self, _: Uuid) -> Result<Option<User>, Self::Error> {
        Ok(None)
    }
    async fn github_linked(&self, _: Uuid) -> Result<bool, Self::Error> {
        Ok(false)
    }
    async fn find_by_email(&self, _: &str) -> Result<Option<User>, Self::Error> {
        Ok(None)
    }
    async fn find_by_username(&self, _: &str) -> Result<Option<User>, Self::Error> {
        Ok(None)
    }
    async fn find_by_provider_user_id(
        &self,
        _: &Provider,
        _: &str,
    ) -> Result<Option<User>, Self::Error> {
        Ok(None)
    }
}

#[async_trait]
impl UserWriteRepository for StubRepo {
    type Error = DomainError;
    async fn create(&self, user: User) -> Result<User, Self::Error> {
        Ok(user)
    }
    async fn update(&self, user: User) -> Result<User, Self::Error> {
        Ok(user)
    }
}

#[async_trait]
impl UserEmailReadRepository for StubRepo {
    type Error = DomainError;
    async fn emails_for_user(&self, _: Uuid) -> Result<Vec<UserEmail>, Self::Error> {
        Ok(Vec::new())
    }
    async fn email_by_id(&self, _: Uuid) -> Result<Option<UserEmail>, Self::Error> {
        Ok(None)
    }
    async fn email_by_address(&self, email: &str) -> Result<Option<UserEmail>, Self::Error> {
        Ok(self.email.clone().filter(|e| e.email == email))
    }
    async fn primary_email_for_user(&self, _: Uuid) -> Result<Option<UserEmail>, Self::Error> {
        Ok(None)
    }
}

#[async_trait]
impl UserEmailWriteRepository for StubRepo {
    type Error = DomainError;
    async fn create(&self, e: UserEmail) -> Result<UserEmail, Self::Error> {
        Ok(e)
    }
    async fn update(&self, e: UserEmail) -> Result<UserEmail, Self::Error> {
        Ok(e)
    }
    async fn delete(&self, _: Uuid) -> Result<(), Self::Error> {
        Ok(())
    }
    async fn set_as_primary(&self, _: Uuid, _: Uuid) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[async_trait]
impl EmailVerificationReadRepository for StubRepo {
    type Error = DomainError;
    async fn find_by_email_and_token(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<EmailVerification>, Self::Error> {
        Ok(None)
    }
    async fn find_by_email(&self, _: &str) -> Result<Option<EmailVerification>, Self::Error> {
        Ok(None)
    }
}

#[async_trait]
impl EmailVerificationWriteRepository for StubRepo {
    type Error = DomainError;
    async fn create(&self, _: &EmailVerification) -> Result<(), Self::Error> {
        Ok(())
    }
    async fn delete_by_email(&self, _: &str) -> Result<(), Self::Error> {
        Ok(())
    }
    async fn delete_by_id(&self, _: Uuid) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[async_trait]
impl RegistrationTokenService for StubRepo {
    async fn generate_registration_token(
        &self,
        _: Uuid,
        _: String,
        _: u64,
    ) -> Result<String, DomainError> {
        Ok(String::new())
    }
    async fn generate_oauth_registration_token(
        &self,
        _: Uuid,
        _: String,
        _: ProviderInfo,
    ) -> Result<String, DomainError> {
        Ok(String::new())
    }
    async fn validate_registration_token(
        &self,
        _: &str,
    ) -> Result<RegistrationTokenClaims, DomainError> {
        Err(DomainError::RepositoryError("unused".into()))
    }
    async fn is_registration_token_valid(&self, _: &str) -> bool {
        false
    }
}

#[async_trait]
impl EventPublisher<DomainError> for StubRepo {
    async fn publish(
        &self,
        _: &dyn rustycog::events::event::DomainEvent,
    ) -> Result<(), DomainError> {
        Ok(())
    }
    async fn publish_batch(
        &self,
        _: &[Box<dyn rustycog::events::event::DomainEvent>],
    ) -> Result<(), DomainError> {
        Ok(())
    }
    async fn health_check(&self) -> Result<(), DomainError> {
        Ok(())
    }
}

struct SpyPassword {
    verify_calls: AtomicUsize,
    expected: &'static str,
}

#[async_trait]
impl PasswordService for SpyPassword {
    async fn hash_password(&self, _: Uuid, _: &str) -> Result<String, AuthError> {
        Ok("hash".into())
    }
    async fn verify_password(&self, _: Uuid, password: &str, _: &str) -> Result<bool, AuthError> {
        self.verify_calls.fetch_add(1, Ordering::SeqCst);
        Ok(password == self.expected)
    }
    fn needs_upgrade(&self, _: &str) -> Result<bool, AuthError> {
        Ok(false)
    }
}

struct SpyWriter {
    user: Option<User>,
    mismatches: AtomicUsize,
}

#[async_trait]
impl AuthenticationSessionWriter for SpyWriter {
    async fn find_password_user(&self, id: Uuid) -> Result<Option<User>, DomainError> {
        Ok(self.user.clone().filter(|u| u.id == id))
    }
    async fn upgrade_password_binding(
        &self,
        _: Uuid,
        _: u64,
        _: &str,
        _: &str,
    ) -> Result<bool, DomainError> {
        Ok(false)
    }
    async fn record_password_mismatch(&self, _: Uuid, _: &str) -> Result<(), DomainError> {
        self.mismatches.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn can_continue_password_registration(
        &self,
        _: Uuid,
        _: &str,
    ) -> Result<bool, DomainError> {
        Ok(false)
    }
    async fn complete_registration(
        &self,
        _: Uuid,
        _: Option<String>,
        _: String,
        _: u64,
    ) -> Result<User, DomainError> {
        Err(DomainError::RepositoryError("unused".into()))
    }
    async fn change_password(
        &self,
        _: Uuid,
        _: Option<String>,
        _: String,
    ) -> Result<(), DomainError> {
        Ok(())
    }
    async fn recover_password(
        &self,
        _: Uuid,
        _: Option<String>,
        _: String,
        _: String,
    ) -> Result<(), DomainError> {
        Ok(())
    }
}

type TestAuthService = AuthService<StubRepo, StubRepo, StubRepo, SpyPassword, StubRepo, StubRepo>;

fn build_service(
    email: Option<UserEmail>,
    user: Option<User>,
) -> (TestAuthService, Arc<SpyPassword>, Arc<SpyWriter>) {
    let repo = Arc::new(StubRepo { email });
    let pw = Arc::new(SpyPassword {
        verify_calls: AtomicUsize::new(0),
        expected: "CorrectHorseBatteryStaple!",
    });
    let writer = Arc::new(SpyWriter {
        user,
        mismatches: AtomicUsize::new(0),
    });
    let svc = AuthService::new(AuthServiceDependencies {
        user_repository: repo.clone(),
        user_email_repository: repo.clone(),
        email_verification_repository: repo.clone(),
        password_service: pw.clone(),
        registration_token_service: repo.clone(),
        event_publisher: repo,
    })
    .with_session_writer(writer.clone());
    (svc, pw, writer)
}

#[tokio::test]
async fn prepare_browser_password_for_user_rejects_foreign_email_before_kdf_or_mismatch() {
    let victim = User::new_with_password("victim".into(), "argon2-hash".into(), None);
    let victim_email = UserEmail::new_primary(victim.id, "victim@example.com".into(), true);
    let attacker_id = Uuid::new_v4();
    let (svc, pw, writer) = build_service(Some(victim_email.clone()), Some(victim.clone()));

    assert!(matches!(
        svc.prepare_browser_password_for_user(attacker_id, "victim@example.com", "any-pass")
            .await,
        Err(AuthError::InvalidCredentials)
    ));
    assert_eq!(pw.verify_calls.load(Ordering::SeqCst), 0);
    assert_eq!(writer.mismatches.load(Ordering::SeqCst), 0);

    assert!(matches!(
        svc.prepare_browser_password_for_user(victim.id, "victim@example.com", "")
            .await,
        Err(AuthError::InvalidCredentials)
    ));
    assert!(matches!(
        svc.prepare_browser_password_for_user(victim.id, "unknown@example.com", "pass1234")
            .await,
        Err(AuthError::InvalidCredentials)
    ));

    assert!(matches!(
        svc.prepare_browser_password_for_user(victim.id, "victim@example.com", "wrong-pass")
            .await,
        Err(AuthError::InvalidCredentials)
    ));
    assert_eq!(pw.verify_calls.load(Ordering::SeqCst), 1);
    assert_eq!(writer.mismatches.load(Ordering::SeqCst), 1);

    let prepared = svc
        .prepare_browser_password_for_user(
            victim.id,
            "victim@example.com",
            "CorrectHorseBatteryStaple!",
        )
        .await
        .expect("owner step-up succeeds");
    assert_eq!(prepared.user_id, victim.id);
    assert_eq!(prepared.verified_email_id, victim_email.id);
    assert_eq!(prepared.password_hash, "argon2-hash");

    let (no_user_svc, _, _) = build_service(Some(victim_email), None);
    assert!(matches!(
        no_user_svc
            .prepare_browser_password_for_user(victim.id, "victim@example.com", "pass1234")
            .await,
        Err(AuthError::InvalidCredentials)
    ));
}
