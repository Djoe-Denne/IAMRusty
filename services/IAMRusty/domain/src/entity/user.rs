use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use uuid::Uuid;

/// Authoritative lifecycle state of an oodhive platform account (ADR 0425).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccountLifecycleStatus {
    /// Ordinary active account.
    #[default]
    Active,
    /// Temporarily suspended; reversible without unarchiving organizations/projects.
    Suspended,
    /// Hidden and inaccessible pending definitive erasure after the grace period.
    PendingDeletion,
    /// Definitively erased; all PII removed, tombstone ID preserved only for integrity.
    Erased,
}

impl AccountLifecycleStatus {
    /// Canonical wire and database representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Suspended => "suspended",
            Self::PendingDeletion => "pending_deletion",
            Self::Erased => "erased",
        }
    }

    /// True only when ordinary sign-in and active sessions are permitted.
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }
}

impl FromStr for AccountLifecycleStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(Self::Active),
            "suspended" => Ok(Self::Suspended),
            "pending_deletion" => Ok(Self::PendingDeletion),
            "erased" => Ok(Self::Erased),
            other => Err(format!("invalid account lifecycle status: {other}")),
        }
    }
}

/// Represents a user in the system
///
/// Users can link multiple OAuth providers and have multiple email addresses.
/// Email addresses are stored separately in the `UserEmail` entity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct User {
    /// Unique identifier for the user
    pub id: Uuid,

    /// Username (optional until registration is completed)
    pub username: Option<String>,

    /// URL to the user's avatar
    pub avatar_url: Option<String>,

    /// Password hash (for email/password authentication)
    pub password_hash: Option<String>,
    /// Account generation advanced only by recovery or lifecycle revocation.
    #[serde(skip)]
    pub auth_epoch: u64,

    /// Authoritative account lifecycle state (ADR 0425).
    #[serde(default)]
    pub lifecycle_status: AccountLifecycleStatus,
    /// When the account was suspended, if currently suspended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspended_at: Option<DateTime<Utc>>,
    /// When account deletion entered pending state, if pending or erased.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletion_requested_at: Option<DateTime<Utc>>,
    /// When definitive erasure becomes due, if in `pending_deletion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erasure_due_at: Option<DateTime<Utc>>,
    /// When definitive erasure completed, if `erased`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erased_at: Option<DateTime<Utc>>,

    /// When the user was created
    pub created_at: DateTime<Utc>,

    /// When the user was last updated
    pub updated_at: DateTime<Utc>,
}

impl User {
    /// Creates a new user without username (incomplete registration)
    #[must_use]
    pub fn new_incomplete(avatar_url: Option<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            username: None,
            avatar_url,
            password_hash: None,
            auth_epoch: 0,
            lifecycle_status: AccountLifecycleStatus::Active,
            suspended_at: None,
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Creates a new user with username (complete registration)
    #[must_use]
    pub fn new(username: String, avatar_url: Option<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            username: Some(username),
            avatar_url,
            password_hash: None,
            auth_epoch: 0,
            lifecycle_status: AccountLifecycleStatus::Active,
            suspended_at: None,
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Creates a new user with password authentication but no username (incomplete registration)
    #[must_use]
    pub fn new_incomplete_with_password(password_hash: String, avatar_url: Option<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            username: None,
            avatar_url,
            password_hash: Some(password_hash),
            auth_epoch: 0,
            lifecycle_status: AccountLifecycleStatus::Active,
            suspended_at: None,
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Creates a new user with password authentication and username (complete registration)
    #[must_use]
    pub fn new_with_password(
        username: String,
        password_hash: String,
        avatar_url: Option<String>,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            username: Some(username),
            avatar_url,
            password_hash: Some(password_hash),
            auth_epoch: 0,
            lifecycle_status: AccountLifecycleStatus::Active,
            suspended_at: None,
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Updates user information, typically when linking a new provider
    pub fn update_profile(&mut self, username: Option<String>, avatar_url: Option<String>) {
        if let Some(username) = username {
            self.username = Some(username);
        }
        if let Some(avatar_url) = avatar_url {
            self.avatar_url = Some(avatar_url);
        }
        self.updated_at = Utc::now();
    }

    /// Complete registration by setting username
    pub fn complete_registration(&mut self, username: String) {
        self.username = Some(username);
        self.updated_at = Utc::now();
    }

    /// Check if the user has completed registration (has username)
    #[must_use]
    pub const fn is_registration_complete(&self) -> bool {
        self.username.is_some()
    }

    /// Check if the user has started but not completed registration
    #[must_use]
    pub const fn is_registration_incomplete(&self) -> bool {
        self.username.is_none()
    }

    /// Updates the user's password hash
    pub fn update_password(&mut self, password_hash: String) {
        self.password_hash = Some(password_hash);
        self.updated_at = Utc::now();
    }

    /// Checks if the user has password authentication enabled
    #[must_use]
    pub const fn has_password(&self) -> bool {
        self.password_hash.is_some()
    }

    /// True only when ordinary sign-in and active sessions are allowed.
    #[must_use]
    pub const fn can_authenticate(&self) -> bool {
        self.lifecycle_status.is_active()
    }
}

#[cfg(test)]
mod tests {
    use super::{AccountLifecycleStatus, User};
    use std::str::FromStr;

    #[test]
    fn lifecycle_status_round_trips_and_gates_ordinary_authentication() {
        for (raw, status, active) in [
            ("active", AccountLifecycleStatus::Active, true),
            ("suspended", AccountLifecycleStatus::Suspended, false),
            (
                "pending_deletion",
                AccountLifecycleStatus::PendingDeletion,
                false,
            ),
            ("erased", AccountLifecycleStatus::Erased, false),
        ] {
            assert_eq!(AccountLifecycleStatus::from_str(raw).unwrap(), status);
            assert_eq!(status.as_str(), raw);
            assert_eq!(status.is_active(), active);
        }
        assert!(AccountLifecycleStatus::from_str("unknown").is_err());

        let mut user = User::new("alice".into(), None);
        assert!(user.can_authenticate());
        user.lifecycle_status = AccountLifecycleStatus::PendingDeletion;
        assert!(!user.can_authenticate());
    }
}
