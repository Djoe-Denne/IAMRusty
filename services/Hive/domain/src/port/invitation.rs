use crate::OrganizationInvitation;
use async_trait::async_trait;
use rustycog::{core::error::DomainError, permission::PrincipalRef};
use zeroize::Zeroizing;

/// Both HTTP and provider sync must persist an invitation and its delivery together.
#[async_trait]
pub trait InvitationIssuer: Send + Sync {
    async fn issue(
        &self,
        invitation: OrganizationInvitation,
        proof: Zeroizing<String>,
    ) -> Result<OrganizationInvitation, DomainError>;
}

#[derive(Debug, Clone, Copy)]
pub struct VerificationUnavailable;

/// A point-in-time decision for this exact issuer, subject and address.
#[async_trait]
pub trait VerifiedAddress: Send + Sync {
    async fn owns(
        &self,
        principal: &PrincipalRef,
        address: &str,
    ) -> Result<bool, VerificationUnavailable>;
}

/// Normalized direct `@handle` invitation target (STORY-038.02 E1).
/// Never carries or exposes unverified email addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectHandle(String);

impl DirectHandle {
    /// Normalize and validate an `@handle` (3..=64 ASCII alphanumeric/dot/underscore/hyphen chars).
    ///
    /// # Errors
    /// Returns [`DomainError::ValidationError`] if malformed or shaped like an email address.
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let trimmed = raw.trim();
        let bare = trimmed.strip_prefix('@').unwrap_or(trimmed);
        if !(3..=64).contains(&bare.len())
            || bare.contains('@')
            || !bare.as_bytes()[0].is_ascii_alphanumeric()
            || !bare
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(DomainError::invalid_input("Invalid @handle target"));
        }
        Ok(Self(bare.to_ascii_lowercase()))
    }

    /// Canonical lowercase handle without the leading `@`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Rate-limited, non-enumerating IAM handle resolution port (`STORY-038.02` E1).
///
/// Resolves `@handle` targets to `target_principal = (iss, sub)` for instant in-app
/// Telegraph invitations without disclosing unverified email addresses.
#[async_trait]
pub trait HandleDirectoryLookup: Send + Sync {
    async fn resolve_principal(
        &self,
        handle: &DirectHandle,
    ) -> Result<Option<PrincipalRef>, VerificationUnavailable>;
}

#[cfg(test)]
mod direct_handle_tests {
    use super::DirectHandle;

    #[test]
    fn normalizes_valid_handles_and_rejects_emails_or_malformed_inputs() {
        assert_eq!(
            DirectHandle::parse("@Alice.Dev").expect("valid").as_str(),
            "alice.dev"
        );
        assert_eq!(
            DirectHandle::parse("  bob_42  ").expect("valid").as_str(),
            "bob_42"
        );
        for bad in ["ab", "", "user@company.com", "-leading", "a b", "@"] {
            assert!(DirectHandle::parse(bad).is_err(), "{bad} must fail");
        }
    }
}
