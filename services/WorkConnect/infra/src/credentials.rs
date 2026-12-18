//! Reader password verification and ephemeral registration reuse checks.

use argon2::{
    password_hash::{
        rand_core::{OsRng, RngCore as _},
        PasswordHash, PasswordHasher as _, PasswordVerifier as _, SaltString,
    },
    Argon2,
};
use std::collections::HashSet;
use work_connect_domain::Failure;

fn random_salt() -> Result<[u8; 16], Failure> {
    let mut salt = [0; 16];
    OsRng
        .try_fill_bytes(&mut salt)
        .map_err(|_| Failure::Unavailable)?;
    Ok(salt)
}

/// Exists only during one catalogue build. Equality within this set is
/// intentional; its salt and tags are never used as runtime verifiers.
pub struct RegistrationSecrets {
    salt: [u8; 16],
    seen: HashSet<[u8; 32]>,
}

impl RegistrationSecrets {
    /// # Errors
    /// Fails closed if a fresh catalogue salt cannot be generated.
    pub fn new() -> Result<Self, Failure> {
        Ok(Self {
            salt: random_salt()?,
            seen: HashSet::new(),
        })
    }

    /// # Errors
    /// Rejects reuse across connections or roles, or a failed derivation.
    pub fn reserve(&mut self, secret: &str) -> Result<(), Failure> {
        let mut tag = [0; 32];
        Argon2::default()
            .hash_password_into(secret.as_bytes(), &self.salt, &mut tag)
            .map_err(|_| Failure::Unavailable)?;
        if !self.seen.insert(tag) {
            return Err(Failure::Denied);
        }
        Ok(())
    }
}

/// Same `Argon2id` defaults as IAM. Each reader has an independent random
/// salt. Keep the PHC string private to this process and out of diagnostics.
pub struct ReaderVerifier(String);

impl ReaderVerifier {
    pub fn new(secret: &str) -> Result<Self, Failure> {
        let salt = SaltString::encode_b64(&random_salt()?).map_err(|_| Failure::Unavailable)?;
        Argon2::default()
            .hash_password(secret.as_bytes(), &salt)
            .map(|phc| Self(phc.to_string()))
            .map_err(|_| Failure::Unavailable)
    }

    pub fn verify(&self, secret: &str) -> Result<(), Failure> {
        let phc = PasswordHash::new(&self.0).map_err(|_| Failure::Unavailable)?;
        Argon2::default()
            .verify_password(secret.as_bytes(), &phc)
            .map_err(|_| Failure::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::{Failure, ReaderVerifier, RegistrationSecrets};
    use argon2::password_hash::PasswordHash;

    #[test]
    fn reader_verifiers_are_independently_salted_and_reject_rotation() -> Result<(), Failure> {
        let secret = uuid::Uuid::new_v4().simple().to_string();
        let first = ReaderVerifier::new(&secret)?;
        let other = ReaderVerifier::new(&secret)?;
        let parsed = PasswordHash::new(&first.0).map_err(|_| Failure::Unavailable)?;
        let second = PasswordHash::new(&other.0).map_err(|_| Failure::Unavailable)?;
        assert_eq!(parsed.algorithm.as_str(), "argon2id");
        assert_eq!(parsed.version, Some(19));
        assert!(parsed.salt.is_some() && second.salt.is_some());
        assert_ne!(parsed.salt, second.salt);
        first.verify(&secret)?;
        assert_eq!(first.verify("changed"), Err(Failure::Unavailable));
        Ok(())
    }

    #[test]
    fn duplicate_detection_is_limited_to_one_catalogue() -> Result<(), Failure> {
        let mut first = RegistrationSecrets::new()?;
        let mut other = RegistrationSecrets::new()?;
        let secret = uuid::Uuid::new_v4().simple().to_string();
        first.reserve(&secret)?;
        assert_eq!(first.reserve(&secret), Err(Failure::Denied));
        other.reserve(&secret)?;
        assert!(first.seen.is_disjoint(&other.seen));
        Ok(())
    }
}
