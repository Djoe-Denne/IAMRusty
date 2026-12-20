//! Reader password verification and ephemeral registration reuse checks.

use aws_lc_rs::{hmac, rand::SystemRandom};
use password_kdf::{derive, salt, Derived, Salt};
use std::collections::HashSet;
use subtle::ConstantTimeEq as _;
use work_connect_domain::Failure;

/// Exists only during one catalogue build. Equality within this set is
/// intentional; the process-local key and tags are discarded at startup.
pub struct RegistrationSecrets {
    key: hmac::Key,
    seen: HashSet<[u8; 64]>,
}

impl RegistrationSecrets {
    /// # Errors
    /// Fails closed if a fresh catalogue MAC key cannot be generated.
    pub fn new() -> Result<Self, Failure> {
        Ok(Self {
            key: hmac::Key::generate(hmac::HMAC_SHA512, &SystemRandom::new())
                .map_err(|_| Failure::Unavailable)?,
            seen: HashSet::new(),
        })
    }

    /// # Errors
    /// Rejects reuse across connections or roles, or a failed derivation.
    pub fn reserve(&mut self, secret: &str) -> Result<(), Failure> {
        let tag = hmac::sign(&self.key, secret.as_bytes())
            .as_ref()
            .try_into()
            .map_err(|_| Failure::Unavailable)?;
        if !self.seen.insert(tag) {
            return Err(Failure::Denied);
        }
        Ok(())
    }
}

/// Integrity check for an operator-mounted secret. Nothing is serialized
/// or stored in PostgreSQL. Directory users authenticate at the directory.
pub struct ReaderVerifier {
    salt: Salt,
    expected: Derived,
}

impl ReaderVerifier {
    pub fn new(secret: &str) -> Result<Self, Failure> {
        let salt = salt().ok_or(Failure::Unavailable)?;
        let expected = derive(secret.as_bytes(), &salt).ok_or(Failure::Unavailable)?;
        Ok(Self { salt, expected })
    }

    pub fn verify(&self, secret: &str) -> Result<(), Failure> {
        let candidate = derive(secret.as_bytes(), &self.salt).ok_or(Failure::Unavailable)?;
        if bool::from(self.expected.ct_eq(&*candidate)) {
            Ok(())
        } else {
            Err(Failure::Unavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Failure, ReaderVerifier, RegistrationSecrets};

    #[test]
    fn reader_verifiers_are_independently_salted_and_reject_rotation() -> Result<(), Failure> {
        let secret = uuid::Uuid::new_v4().simple().to_string();
        let first = ReaderVerifier::new(&secret)?;
        let other = ReaderVerifier::new(&secret)?;
        assert_eq!(password_kdf::PROFILE, "argon2id-v19-m524288-t3-p4");
        assert_ne!(first.salt, other.salt);
        let distinct = first.expected.as_slice() != other.expected.as_slice();
        assert!(
            distinct,
            "independent salts must produce distinct verifiers"
        );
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
