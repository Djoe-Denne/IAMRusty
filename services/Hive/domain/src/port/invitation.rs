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
