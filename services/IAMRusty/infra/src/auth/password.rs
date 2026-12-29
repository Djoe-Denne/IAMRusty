//! Argon2id runs outside the async executor. A cancellation cannot return
//! its slot until the worker has erased the complete password workspace.
mod record;
mod transit;

use iam_configuration::{password::PasswordVerifier, SecurityMode};
use iam_domain::{error::DomainError, service::password_authentication::accepts_password_input};
use password_kdf::{salt, Derived, Salt, WorkspacePool};
use record::{mac_input, Policy};
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use transit::Transit;
use uuid::Uuid;
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, DomainError>;

fn unavailable() -> DomainError {
    DomainError::RepositoryError("Password verifier unavailable".into())
}

enum Authority {
    Remote(Transit),
    #[cfg(any(test, feature = "test-utils"))]
    Fixture,
}

pub struct PasswordService {
    policy: Policy,
    authority: Authority,
    slots: Arc<Semaphore>,
    workspaces: Arc<WorkspacePool>,
}

async fn blocking_derivation(
    slot: OwnedSemaphorePermit,
    operation: impl FnOnce() -> Option<Derived> + Send + 'static,
) -> Result<Derived> {
    let worker = tokio::task::spawn_blocking(move || {
        // Hold the permit strictly across KDF execution and workspace erasure,
        // releasing it immediately before any post-KDF remote provider calls.
        let _slot = slot;
        operation().ok_or_else(unavailable)
    });
    tokio::time::timeout(Duration::from_secs(12), worker)
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?
}

impl PasswordService {
    /// # Errors
    /// Requires an explicitly selected and available implementation.
    pub async fn configured(profile: &PasswordVerifier, mode: SecurityMode) -> Result<Self> {
        match profile {
            PasswordVerifier::Standard(config) => {
                let now = chrono::Utc::now().timestamp();
                if !(1..=8).contains(&config.workers)
                    || config.key_id.is_nil()
                    || !(1..=2_147_483_647).contains(&config.version)
                    || config
                        .previous_until
                        .is_some_and(|end| config.version < 2 || end <= now || end > now + 86_400)
                {
                    return Err(unavailable());
                }
                Ok(Self {
                    policy: Policy {
                        profile: "standard",
                        id: config.key_id,
                        current: config.version,
                        previous_until: config.previous_until,
                    },
                    authority: Authority::Remote(Transit::new(config).await?),
                    slots: Arc::new(Semaphore::new(config.workers)),
                    workspaces: Arc::new(WorkspacePool::new(config.workers)),
                })
            }
            PasswordVerifier::IsolatedFixture if mode != SecurityMode::Verified => {
                #[cfg(any(test, feature = "test-utils"))]
                {
                    Ok(Self::fixture())
                }
                #[cfg(not(any(test, feature = "test-utils")))]
                {
                    Err(unavailable())
                }
            }
            _ => Err(unavailable()),
        }
    }

    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn fixture() -> Self {
        Self {
            policy: Policy {
                profile: "fixture",
                id: uuid::Uuid::from_u128(1),
                current: 1,
                previous_until: None,
            },
            authority: Authority::Fixture,
            slots: Arc::new(Semaphore::new(2)),
            workspaces: Arc::new(WorkspacePool::new(2)),
        }
    }

    async fn admit_version(&self, version: u32) -> Result<()> {
        match &self.authority {
            Authority::Remote(provider) => provider.admit(self.policy.current, version).await?,
            #[cfg(any(test, feature = "test-utils"))]
            Authority::Fixture => (),
        }
        self.policy
            .admits(version, chrono::Utc::now().timestamp())
            .then_some(())
            .ok_or_else(unavailable)
    }

    async fn work(&self, password: &str, salt: Salt, version: u32) -> Result<Derived> {
        if !accepts_password_input(password) {
            return Err(unavailable());
        }
        // Fail fast before network I/O when all KDF slots are busy, then release
        // the permit for pre-KDF metadata validation so remote latency never pins
        // a scarce Argon2id CPU/RAM slot.
        if self.slots.available_permits() == 0 {
            return Err(unavailable());
        }
        self.admit_version(version).await?;
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| unavailable())?;
        let password = Zeroizing::new(password.to_owned());
        let workspaces = Arc::clone(&self.workspaces);
        blocking_derivation(slot, move || workspaces.derive(password.as_bytes(), &salt)).await
    }

    /// # Errors
    /// Refuses overload, entropy failure or an unavailable protection key.
    pub async fn hash_password(&self, user: Uuid, password: &str) -> Result<String> {
        let salt = salt().ok_or_else(unavailable)?;
        let version = self.policy.current;
        let derived = self.work(password, salt, version).await?;
        let header = self.policy.header(version, &salt);
        let bytes = mac_input(user, &header, &derived);
        drop(derived);
        let tag = match &self.authority {
            Authority::Remote(provider) => provider.protect(version, &bytes).await?,
            #[cfg(any(test, feature = "test-utils"))]
            Authority::Fixture => fixture::seal(&bytes)?,
        };
        drop(bytes);
        // The operator may have rotated the key while the KDF was running.
        self.admit_version(version).await?;
        Ok(format!("{header}${tag}"))
    }

    /// # Errors
    /// Malformed, expired or unrecognized profiles and provider errors
    /// are distinct from a definitive password mismatch.
    pub async fn verify_password(&self, user: Uuid, password: &str, raw: &str) -> Result<bool> {
        let record = self.policy.parse(raw, chrono::Utc::now().timestamp())?;
        let derived = self.work(password, record.salt, record.version).await?;
        let header = self.policy.header(record.version, &record.salt);
        let bytes = mac_input(user, &header, &derived);
        drop(derived);
        let matches = match &self.authority {
            Authority::Remote(provider) => provider.verify(&bytes, record.tag).await?,
            #[cfg(any(test, feature = "test-utils"))]
            Authority::Fixture => fixture::verify(&bytes, record.tag)?,
        };
        drop(bytes);
        self.admit_version(record.version).await?;
        Ok(matches)
    }

    /// Execute one Argon2id derivation to equalize response latency when an account
    /// is missing, unverified, or not in the expected lifecycle state.
    pub async fn equalize_missing_password_timing(&self, password: &str) {
        let Some(salt) = salt() else {
            return;
        };
        let _ = self.work(password, salt, self.policy.current).await;
    }

    pub(super) fn needs_upgrade(&self, raw: &str) -> Result<bool> {
        Ok(self
            .policy
            .parse(raw, chrono::Utc::now().timestamp())?
            .version
            != self.policy.current)
    }
}

#[cfg(any(test, feature = "test-utils"))]
mod fixture {
    use super::{unavailable, Result};
    use aws_lc_rs::{hmac, rand::SystemRandom};
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use std::sync::OnceLock;

    fn key() -> Result<&'static hmac::Key> {
        static KEY: OnceLock<Option<hmac::Key>> = OnceLock::new();
        KEY.get_or_init(|| hmac::Key::generate(hmac::HMAC_SHA512, &SystemRandom::new()).ok())
            .as_ref()
            .ok_or_else(unavailable)
    }

    pub(super) fn seal(bytes: &[u8]) -> Result<String> {
        Ok(format!(
            "vault:v1:{}",
            STANDARD.encode(hmac::sign(key()?, bytes))
        ))
    }

    pub(super) fn verify(bytes: &[u8], tag: &str) -> Result<bool> {
        let encoded = tag.strip_prefix("vault:v1:").ok_or_else(unavailable)?;
        let proof = STANDARD.decode(encoded).map_err(|_| unavailable())?;
        Ok(hmac::verify(key()?, bytes, &proof).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        blocking_derivation, fixture, PasswordService, PasswordVerifier, Policy, SecurityMode, Uuid,
    };
    use std::{sync::mpsc, time::Duration};
    use tokio::sync::oneshot;
    const ACCOUNT: Uuid = Uuid::from_u128(42);

    #[tokio::test]
    async fn test_password_hashing_and_verification() {
        let service = PasswordService::fixture();
        let password = "test_password_123";

        // Hash the password
        let hash = service.hash_password(ACCOUNT, password).await.unwrap();
        assert!(hash.len() <= 255 && !hash.contains(password));
        let record = service.policy.parse(&hash, 1).unwrap();
        assert_eq!(record.version, 1);
        assert!(!service.needs_upgrade(&hash).unwrap());

        // Verify correct password
        assert!(service
            .verify_password(ACCOUNT, password, &hash)
            .await
            .unwrap());
        assert!(!service
            .verify_password(Uuid::from_u128(43), password, &hash)
            .await
            .unwrap());

        // Verify incorrect password
        assert!(!service
            .verify_password(ACCOUNT, "wrong_password", &hash)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn test_different_passwords_produce_different_hashes() {
        let service = PasswordService::fixture();

        let hash1 = service.hash_password(ACCOUNT, "password1").await.unwrap();
        let hash2 = service.hash_password(ACCOUNT, "password2").await.unwrap();

        let distinct = hash1 != hash2;
        assert!(distinct, "different passwords must yield distinct records");
    }

    #[tokio::test]
    async fn test_same_password_produces_different_hashes_due_to_salt() {
        let service = PasswordService::fixture();
        let password = "same_password";

        let hash1 = service.hash_password(ACCOUNT, password).await.unwrap();
        let hash2 = service.hash_password(ACCOUNT, password).await.unwrap();

        // Different salts should produce different hashes
        assert_ne!(
            service.policy.parse(&hash1, 0).unwrap().salt,
            service.policy.parse(&hash2, 0).unwrap().salt
        );

        // But both should verify correctly
        assert!(service
            .verify_password(ACCOUNT, password, &hash1)
            .await
            .unwrap());
        assert!(service
            .verify_password(ACCOUNT, password, &hash2)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn malformed_record_and_unqualified_mode_are_refused_before_expensive_work() {
        let service = PasswordService::fixture();
        let header = service.policy.header(1, &[7; 16]);
        let valid = format!("{header}${}", fixture::seal(b"fixture input").unwrap());
        for invalid in [
            "invalid_hash".to_owned(),
            "$argon2id$v=19$m=131072,t=3,p=4$salt$raw".to_owned(),
            valid.replace("m131072", "m999999"),
            valid.replace("t3", "t1"),
            valid.replace("fixture", "standard"),
            valid.replace("$1$", "$01$"),
            valid.replace("vault:v1:", "vault:v2:"),
            format!("{valid}$other"),
            "a".repeat(256),
        ] {
            assert!(service.policy.parse(&invalid, 0).is_err());
            assert!(service
                .verify_password(ACCOUNT, "password", &invalid)
                .await
                .is_err());
        }
        for profile in [
            PasswordVerifier::Unconfigured,
            PasswordVerifier::Hardened,
            PasswordVerifier::Max,
            PasswordVerifier::IsolatedFixture,
        ] {
            assert!(
                PasswordService::configured(&profile, SecurityMode::Verified)
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn only_the_predecessor_is_accepted_until_the_exact_overlap_deadline() {
        let old = PasswordService::fixture().policy;
        let header = old.header(1, &[1; 16]);
        let stored = format!("{header}${}", fixture::seal(b"fixture").unwrap());
        let policy = Policy {
            current: 2,
            previous_until: Some(20),
            ..old
        };
        assert!(policy.parse(&stored, 19).is_ok());
        assert!(policy.parse(&stored, 20).is_err());
        assert!(!policy.admits(0, 0));
        assert!(!policy.admits(3, 0));
        assert!(!Policy {
            current: 3,
            ..policy
        }
        .admits(1, 0));
        assert!(Policy {
            id: uuid::Uuid::new_v4(),
            ..old
        }
        .parse(&stored, 0)
        .is_err());
    }

    #[tokio::test]
    async fn saturation_refuses_before_copying_or_dispatching() {
        let service = PasswordService::fixture();
        let runtime_token = uuid::Uuid::new_v4().to_string();
        assert!(service
            .hash_password(ACCOUNT, &runtime_token[..0])
            .await
            .is_err());
        let both = service.slots.acquire_many(2).await.unwrap();
        assert!(service
            .hash_password(ACCOUNT, &runtime_token)
            .await
            .is_err());
        assert_eq!(service.slots.available_permits(), 0);
        drop(both);
        assert_eq!(service.slots.available_permits(), 2);
    }

    #[tokio::test]
    async fn cancelled_request_keeps_the_workspace_until_the_blocking_worker_exits() {
        let service = PasswordService::fixture();
        let (start, started) = oneshot::channel();
        let (release, wait) = mpsc::channel();
        let task = tokio::spawn(blocking_derivation(
            service.slots.clone().acquire_many_owned(2).await.unwrap(),
            move || {
                let _ = start.send(());
                wait.recv_timeout(Duration::from_secs(5)).ok()?;
                None
            },
        ));
        started.await.unwrap();
        task.abort();
        assert!(task.await.is_err_and(|e| e.is_cancelled()));
        assert_eq!(service.slots.available_permits(), 0);
        assert!(service.hash_password(ACCOUNT, "busy").await.is_err());
        release.send(()).unwrap();
        let recovered = tokio::time::timeout(Duration::from_secs(2), service.slots.acquire_many(2))
            .await
            .unwrap()
            .unwrap();
        drop(recovered);
        assert_eq!(service.slots.available_permits(), 2);
    }
}
