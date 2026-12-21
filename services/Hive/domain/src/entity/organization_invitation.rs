use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::entity::role_permission::RolePermission;
use rustycog::core::error::DomainError;

/// Organization invitation entity for inviting users to join an organization
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrganizationInvitation {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub organization_name: Option<String>,
    pub aggregate_id: String,
    pub role_permissions: Vec<RolePermission>,
    pub invited_by_user_id: Uuid,
    pub token_digest: String,
    pub status: InvitationStatus,
    pub expires_at: DateTime<Utc>,
    pub accepted_at: Option<DateTime<Utc>>,
    pub message: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Invitation status enumeration
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InvitationStatus {
    Pending,
    Accepted,
    Expired,
    Cancelled,
}

impl OrganizationInvitation {
    /// Default invitation expiry duration (7 days)
    pub const DEFAULT_EXPIRY_DAYS: i64 = 7;

    /// Create a new organization invitation
    ///
    /// # Errors
    ///
    /// Returns an error when the OS random source is unavailable.
    pub fn new(
        organization_id: Uuid,
        aggregate_id: String,
        role_permissions: Vec<RolePermission>,
        invited_by_user_id: Uuid,
        message: Option<String>,
    ) -> Result<Self, DomainError> {
        Self::issue(
            organization_id,
            aggregate_id,
            role_permissions,
            invited_by_user_id,
            message,
        )
        .map(|(invitation, _)| invitation)
    }

    /// Return the proof separately so the persistable entity never contains it.
    ///
    /// # Errors
    /// Returns an error when the OS random source is unavailable.
    pub fn issue(
        organization_id: Uuid,
        aggregate_id: String,
        role_permissions: Vec<RolePermission>,
        invited_by_user_id: Uuid,
        message: Option<String>,
    ) -> Result<(Self, Zeroizing<String>), DomainError> {
        let now = Utc::now();
        let expires_at = now + Duration::days(Self::DEFAULT_EXPIRY_DAYS);
        let mut bytes = Zeroizing::new([0_u8; 32]);
        rand::rngs::OsRng
            .try_fill_bytes(&mut *bytes)
            .map_err(|_| DomainError::internal_error("Invitation randomness unavailable"))?;
        let token = Zeroizing::new(hex::encode(*bytes));

        let invitation = Self {
            id: Uuid::new_v4(),
            organization_id,
            organization_name: None,
            aggregate_id,
            role_permissions,
            invited_by_user_id,
            token_digest: Self::digest(&token),
            status: InvitationStatus::Pending,
            expires_at,
            accepted_at: None,
            message,
            created_at: now,
        };
        Ok((invitation, token))
    }

    /// Accept the invitation
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the invitation is not pending or is expired.
    pub fn accept(&mut self) -> Result<(), DomainError> {
        match self.status {
            InvitationStatus::Pending => {
                if self.is_expired() {
                    self.status = InvitationStatus::Expired;
                    return Err(DomainError::business_rule_violation(
                        "Cannot accept expired invitation",
                    ));
                }

                self.status = InvitationStatus::Accepted;
                self.accepted_at = Some(Utc::now());
                Ok(())
            }
            InvitationStatus::Accepted => Err(DomainError::business_rule_violation(
                "Invitation has already been accepted",
            )),
            InvitationStatus::Expired => Err(DomainError::business_rule_violation(
                "Cannot accept expired invitation",
            )),
            InvitationStatus::Cancelled => Err(DomainError::business_rule_violation(
                "Cannot accept cancelled invitation",
            )),
        }
    }

    /// Cancel the invitation
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the invitation is not pending.
    pub fn cancel(&mut self) -> Result<(), DomainError> {
        match self.status {
            InvitationStatus::Pending => {
                self.status = InvitationStatus::Cancelled;
                Ok(())
            }
            InvitationStatus::Accepted => Err(DomainError::business_rule_violation(
                "Cannot cancel accepted invitation",
            )),
            InvitationStatus::Expired => Err(DomainError::business_rule_violation(
                "Cannot cancel expired invitation",
            )),
            InvitationStatus::Cancelled => Err(DomainError::business_rule_violation(
                "Invitation is already cancelled",
            )),
        }
    }

    /// Check if invitation is expired
    #[must_use]
    pub fn is_expired(&self) -> bool {
        Utc::now() >= self.expires_at
    }

    /// Check if invitation is pending and not expired
    #[must_use]
    pub fn is_valid(&self) -> bool {
        matches!(self.status, InvitationStatus::Pending) && !self.is_expired()
    }

    /// Check if invitation can be accepted
    #[must_use]
    pub fn can_be_accepted(&self) -> bool {
        self.is_valid()
    }

    /// Mark invitation as expired (called by background job)
    pub fn mark_expired(&mut self) {
        if matches!(self.status, InvitationStatus::Pending) && self.is_expired() {
            self.status = InvitationStatus::Expired;
        }
    }

    #[must_use]
    pub fn digest(proof: &str) -> String {
        hex::encode(Sha256::digest(proof.as_bytes()))
    }

    pub fn update_organization_name(&mut self, organization_name: &str) {
        self.organization_name = Some(organization_name.to_string());
    }
}

impl InvitationStatus {
    #[must_use]
    pub const fn as_str(&self) -> &str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issuing_separates_the_deliverable_proof_from_durable_state() {
        let (invitation, raw) = OrganizationInvitation::issue(
            Uuid::new_v4(),
            "invitee@example.test".into(),
            vec![],
            Uuid::new_v4(),
            None,
        )
        .unwrap();
        assert_eq!(raw.len(), 64);
        assert_eq!(
            invitation.token_digest,
            OrganizationInvitation::digest(&raw)
        );
        assert_ne!(invitation.token_digest, *raw);
        assert!(!serde_json::to_string(&invitation)
            .unwrap()
            .contains(raw.as_str()));
        assert!(!format!("{invitation:?}").contains(raw.as_str()));
        assert_ne!(
            OrganizationInvitation::digest(&invitation.token_digest),
            invitation.token_digest
        );
    }
}
