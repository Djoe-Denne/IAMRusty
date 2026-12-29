use chrono::{DateTime, Utc};
use delivery_envelope::{Binding, DeliveryError, Envelope, Purpose, SealingKey};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

use rustycog::core::error::ServiceError;
use rustycog::events::event::{BaseEvent, DomainEvent};

/// IAM domain events that can be published to external systems
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event_type", content = "data")]
pub enum IamDomainEvent {
    /// User signed up with email/password
    #[serde(rename = "user_signed_up")]
    UserSignedUp(UserSignedUpEvent),
    /// User verified their email
    #[serde(rename = "user_email_verified")]
    UserEmailVerified(UserEmailVerifiedEvent),
    /// User logged in successfully
    #[serde(rename = "user_logged_in")]
    UserLoggedIn(UserLoggedInEvent),
    /// User requested password reset
    #[serde(rename = "password_reset_requested")]
    PasswordResetRequested(PasswordResetRequestedEvent),
    /// User suspended their account (STORY-017 / STORY-019)
    #[serde(rename = "user_suspended")]
    UserSuspended(UserSuspendedEvent),
    /// User reactivated a suspended account (STORY-018 / STORY-019)
    #[serde(rename = "user_reactivated")]
    UserReactivated(UserReactivatedEvent),
    /// User entered pending deletion grace window (STORY-015 / STORY-019)
    #[serde(rename = "user_deletion_pending")]
    UserDeletionPending(UserDeletionPendingEvent),
    /// User cancelled a pending deletion before erasure (STORY-015 / STORY-019)
    #[serde(rename = "user_deletion_cancelled")]
    UserDeletionCancelled(UserDeletionCancelledEvent),
    /// Account was definitively erased after grace window (STORY-016 / STORY-019)
    #[serde(rename = "user_erased")]
    UserErased(UserErasedEvent),
    /// Single-use email verification code requested for passwordless reactivation/follow-up
    #[serde(rename = "account_lifecycle_challenge_requested")]
    AccountLifecycleChallengeRequested(AccountLifecycleChallengeRequestedEvent),
}

/// Event triggered when a user signs up with email and password
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSignedUpEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    /// User ID
    pub user_id: Uuid,
    /// User's email address
    pub email: String,
    /// Username
    pub username: String,
    /// Whether the email is verified
    pub email_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Envelope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
}

/// Event triggered when a user verifies their email
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserEmailVerifiedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    /// User ID
    pub user_id: Uuid,
    /// Email that was verified
    pub email: String,
}

/// Event triggered when a user logs in successfully
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserLoggedInEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    /// User ID
    pub user_id: Uuid,
    /// Email used for login
    pub email: String,
    /// Login method (`email_password`, `oauth_github`, `oauth_gitlab`, etc.)
    pub login_method: String,
}

/// Event name for a password reset request.
pub const PASSWORD_RESET_REQUESTED: &str = "password_reset_requested";

/// Event triggered when a user requests password reset
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasswordResetRequestedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    /// User ID
    pub user_id: Uuid,
    /// User's email address
    pub email: String,
    pub delivery: Envelope,
    /// When the token expires
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

/// Event name for an account suspension.
pub const USER_SUSPENDED: &str = "user_suspended";
/// Event name for an account reactivation.
pub const USER_REACTIVATED: &str = "user_reactivated";
/// Event name for entering pending deletion.
pub const USER_DELETION_PENDING: &str = "user_deletion_pending";
/// Event name for cancelling pending deletion.
pub const USER_DELETION_CANCELLED: &str = "user_deletion_cancelled";
/// Event name for definitive account erasure.
pub const USER_ERASED: &str = "user_erased";
/// Event name for a passwordless account-lifecycle verification code.
pub const ACCOUNT_LIFECYCLE_CHALLENGE_REQUESTED: &str = "account_lifecycle_challenge_requested";

/// Event triggered when an account is suspended (reversible).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSuspendedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub user_id: Uuid,
    pub issuer: String,
    pub suspended_at: DateTime<Utc>,
}

/// Event triggered when a suspended account is reactivated.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserReactivatedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub user_id: Uuid,
    pub issuer: String,
    pub reactivated_at: DateTime<Utc>,
}

/// Event triggered when an account becomes hidden in pending deletion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserDeletionPendingEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub user_id: Uuid,
    pub issuer: String,
    pub deletion_requested_at: DateTime<Utc>,
    pub erasure_due_at: DateTime<Utc>,
}

/// Event triggered when a pending deletion is cancelled before erasure.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserDeletionCancelledEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub user_id: Uuid,
    pub issuer: String,
    pub cancelled_at: DateTime<Utc>,
}

/// Event triggered on definitive account erasure (contains zero PII).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserErasedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub user_id: Uuid,
    pub issuer: String,
    pub erased_at: DateTime<Utc>,
}

/// Event carrying a sealed single-use code for passwordless account reactivation or follow-up.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountLifecycleChallengeRequestedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub user_id: Uuid,
    pub email: String,
    pub purpose: String,
    pub delivery: Envelope,
    pub expires_at: DateTime<Utc>,
}

// Event constructors
impl UserSignedUpEvent {
    /// An already verified account has no verification capability.
    #[must_use]
    pub fn verified(user_id: Uuid, email: String, username: String) -> Self {
        let mut base = BaseEvent::new("user_signed_up".to_string(), user_id);
        base.version = 2;
        Self {
            base,
            user_id,
            email,
            username,
            email_verified: true,
            delivery: None,
            expires_at: None,
        }
    }

    /// # Errors
    /// Returns an error if the verification proof cannot be sealed for Telegraph.
    pub fn verification(
        user_id: Uuid,
        email: String,
        username: String,
        proof: &str,
        expires_at: DateTime<Utc>,
        key: &SealingKey,
    ) -> Result<Self, DeliveryError> {
        let mut event = Self::verified(user_id, email, username);
        let binding = Binding {
            purpose: Purpose::SignUp,
            event_id: event.base.event_id,
            aggregate_id: user_id,
            invitation_id: None,
            recipient: &event.email,
            expires_at,
        };
        event.delivery = Some(key.seal(&binding, proof)?);
        event.expires_at = Some(expires_at);
        event.email_verified = false;
        Ok(event)
    }
}

impl UserEmailVerifiedEvent {
    /// Create a new `UserEmailVerified` event
    #[must_use]
    pub fn new(user_id: Uuid, email: String) -> Self {
        Self {
            base: BaseEvent::new("user_email_verified".to_string(), user_id),
            user_id,
            email,
        }
    }
}

impl UserLoggedInEvent {
    /// Create a new `UserLoggedIn` event
    #[must_use]
    pub fn new(user_id: Uuid, email: String, login_method: String) -> Self {
        Self {
            base: BaseEvent::new("user_logged_in".to_string(), user_id),
            user_id,
            email,
            login_method,
        }
    }
}

impl PasswordResetRequestedEvent {
    /// # Errors
    /// Returns an error if the reset proof cannot be sealed for Telegraph.
    pub fn new(
        user_id: Uuid,
        email: String,
        proof: &str,
        expires_at: DateTime<Utc>,
        key: &SealingKey,
    ) -> Result<Self, DeliveryError> {
        let mut base = BaseEvent::new(PASSWORD_RESET_REQUESTED.to_owned(), user_id);
        base.version = 2;
        let binding = Binding {
            purpose: Purpose::PasswordReset,
            event_id: base.event_id,
            aggregate_id: user_id,
            invitation_id: None,
            recipient: &email,
            expires_at,
        };
        let delivery = key.seal(&binding, proof)?;
        Ok(Self {
            base,
            user_id,
            email,
            delivery,
            expires_at,
        })
    }
}

impl UserSuspendedEvent {
    #[must_use]
    pub fn new(user_id: Uuid, issuer: String, suspended_at: DateTime<Utc>) -> Self {
        Self {
            base: BaseEvent::new(USER_SUSPENDED.to_owned(), user_id),
            user_id,
            issuer,
            suspended_at,
        }
    }
}

impl UserReactivatedEvent {
    #[must_use]
    pub fn new(user_id: Uuid, issuer: String, reactivated_at: DateTime<Utc>) -> Self {
        Self {
            base: BaseEvent::new(USER_REACTIVATED.to_owned(), user_id),
            user_id,
            issuer,
            reactivated_at,
        }
    }
}

impl UserDeletionPendingEvent {
    #[must_use]
    pub fn new(
        user_id: Uuid,
        issuer: String,
        deletion_requested_at: DateTime<Utc>,
        erasure_due_at: DateTime<Utc>,
    ) -> Self {
        Self {
            base: BaseEvent::new(USER_DELETION_PENDING.to_owned(), user_id),
            user_id,
            issuer,
            deletion_requested_at,
            erasure_due_at,
        }
    }
}

impl UserDeletionCancelledEvent {
    #[must_use]
    pub fn new(user_id: Uuid, issuer: String, cancelled_at: DateTime<Utc>) -> Self {
        Self {
            base: BaseEvent::new(USER_DELETION_CANCELLED.to_owned(), user_id),
            user_id,
            issuer,
            cancelled_at,
        }
    }
}

impl UserErasedEvent {
    #[must_use]
    pub fn new(user_id: Uuid, issuer: String, erased_at: DateTime<Utc>) -> Self {
        Self {
            base: BaseEvent::new(USER_ERASED.to_owned(), user_id),
            user_id,
            issuer,
            erased_at,
        }
    }
}

impl AccountLifecycleChallengeRequestedEvent {
    /// # Errors
    /// Returns an error if the single-use challenge code cannot be sealed for Telegraph.
    pub fn new(
        user_id: Uuid,
        email: String,
        purpose: String,
        code: &str,
        expires_at: DateTime<Utc>,
        key: &SealingKey,
    ) -> Result<Self, DeliveryError> {
        let mut base = BaseEvent::new(ACCOUNT_LIFECYCLE_CHALLENGE_REQUESTED.to_owned(), user_id);
        base.version = 2;
        let binding = Binding {
            purpose: Purpose::AccountLifecycleChallenge,
            event_id: base.event_id,
            aggregate_id: user_id,
            invitation_id: None,
            recipient: &email,
            expires_at,
        };
        let delivery = key.seal(&binding, code)?;
        Ok(Self {
            base,
            user_id,
            email,
            purpose,
            delivery,
            expires_at,
        })
    }
}

// DomainEvent trait implementations
impl DomainEvent for UserSignedUpEvent {
    fn event_type(&self) -> &str {
        &self.base.event_type
    }

    fn event_id(&self) -> Uuid {
        self.base.event_id
    }

    fn aggregate_id(&self) -> Uuid {
        self.base.aggregate_id
    }

    fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.base.occurred_at
    }

    fn version(&self) -> u32 {
        self.base.version
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        serde_json::to_string(self)
            .map_err(|e| ServiceError::internal(format!("Failed to serialize event: {e}")))
    }

    fn metadata(&self) -> HashMap<String, String> {
        self.base.metadata.clone()
    }
}

impl DomainEvent for UserEmailVerifiedEvent {
    fn event_type(&self) -> &str {
        &self.base.event_type
    }

    fn event_id(&self) -> Uuid {
        self.base.event_id
    }

    fn aggregate_id(&self) -> Uuid {
        self.base.aggregate_id
    }

    fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.base.occurred_at
    }

    fn version(&self) -> u32 {
        self.base.version
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        serde_json::to_string(self)
            .map_err(|e| ServiceError::internal(format!("Failed to serialize event: {e}")))
    }

    fn metadata(&self) -> HashMap<String, String> {
        self.base.metadata.clone()
    }
}

impl DomainEvent for UserLoggedInEvent {
    fn event_type(&self) -> &str {
        &self.base.event_type
    }

    fn event_id(&self) -> Uuid {
        self.base.event_id
    }

    fn aggregate_id(&self) -> Uuid {
        self.base.aggregate_id
    }

    fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.base.occurred_at
    }

    fn version(&self) -> u32 {
        self.base.version
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        serde_json::to_string(self)
            .map_err(|e| ServiceError::internal(format!("Failed to serialize event: {e}")))
    }

    fn metadata(&self) -> HashMap<String, String> {
        self.base.metadata.clone()
    }
}

impl DomainEvent for PasswordResetRequestedEvent {
    fn event_type(&self) -> &str {
        &self.base.event_type
    }

    fn event_id(&self) -> Uuid {
        self.base.event_id
    }

    fn aggregate_id(&self) -> Uuid {
        self.base.aggregate_id
    }

    fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.base.occurred_at
    }

    fn version(&self) -> u32 {
        self.base.version
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        serde_json::to_string(self)
            .map_err(|e| ServiceError::internal(format!("Failed to serialize event: {e}")))
    }

    fn metadata(&self) -> HashMap<String, String> {
        self.base.metadata.clone()
    }
}

macro_rules! impl_base_domain_event {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl DomainEvent for $ty {
                fn event_type(&self) -> &str {
                    &self.base.event_type
                }
                fn event_id(&self) -> Uuid {
                    self.base.event_id
                }
                fn aggregate_id(&self) -> Uuid {
                    self.base.aggregate_id
                }
                fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
                    self.base.occurred_at
                }
                fn version(&self) -> u32 {
                    self.base.version
                }
                fn to_json(&self) -> Result<String, ServiceError> {
                    serde_json::to_string(self).map_err(|e| {
                        ServiceError::internal(format!("Failed to serialize event: {e}"))
                    })
                }
                fn metadata(&self) -> HashMap<String, String> {
                    self.base.metadata.clone()
                }
            }
        )+
    };
}

impl_base_domain_event!(
    UserSuspendedEvent,
    UserReactivatedEvent,
    UserDeletionPendingEvent,
    UserDeletionCancelledEvent,
    UserErasedEvent,
    AccountLifecycleChallengeRequestedEvent,
);

impl DomainEvent for IamDomainEvent {
    fn event_type(&self) -> &str {
        match self {
            Self::UserSignedUp(event) => event.event_type(),
            Self::UserEmailVerified(event) => event.event_type(),
            Self::UserLoggedIn(event) => event.event_type(),
            Self::PasswordResetRequested(event) => event.event_type(),
            Self::UserSuspended(event) => event.event_type(),
            Self::UserReactivated(event) => event.event_type(),
            Self::UserDeletionPending(event) => event.event_type(),
            Self::UserDeletionCancelled(event) => event.event_type(),
            Self::UserErased(event) => event.event_type(),
            Self::AccountLifecycleChallengeRequested(event) => event.event_type(),
        }
    }

    fn event_id(&self) -> Uuid {
        match self {
            Self::UserSignedUp(event) => event.event_id(),
            Self::UserEmailVerified(event) => event.event_id(),
            Self::UserLoggedIn(event) => event.event_id(),
            Self::PasswordResetRequested(event) => event.event_id(),
            Self::UserSuspended(event) => event.event_id(),
            Self::UserReactivated(event) => event.event_id(),
            Self::UserDeletionPending(event) => event.event_id(),
            Self::UserDeletionCancelled(event) => event.event_id(),
            Self::UserErased(event) => event.event_id(),
            Self::AccountLifecycleChallengeRequested(event) => event.event_id(),
        }
    }

    fn aggregate_id(&self) -> Uuid {
        match self {
            Self::UserSignedUp(event) => event.aggregate_id(),
            Self::UserEmailVerified(event) => event.aggregate_id(),
            Self::UserLoggedIn(event) => event.aggregate_id(),
            Self::PasswordResetRequested(event) => event.aggregate_id(),
            Self::UserSuspended(event) => event.aggregate_id(),
            Self::UserReactivated(event) => event.aggregate_id(),
            Self::UserDeletionPending(event) => event.aggregate_id(),
            Self::UserDeletionCancelled(event) => event.aggregate_id(),
            Self::UserErased(event) => event.aggregate_id(),
            Self::AccountLifecycleChallengeRequested(event) => event.aggregate_id(),
        }
    }

    fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
        match self {
            Self::UserSignedUp(event) => event.occurred_at(),
            Self::UserEmailVerified(event) => event.occurred_at(),
            Self::UserLoggedIn(event) => event.occurred_at(),
            Self::PasswordResetRequested(event) => event.occurred_at(),
            Self::UserSuspended(event) => event.occurred_at(),
            Self::UserReactivated(event) => event.occurred_at(),
            Self::UserDeletionPending(event) => event.occurred_at(),
            Self::UserDeletionCancelled(event) => event.occurred_at(),
            Self::UserErased(event) => event.occurred_at(),
            Self::AccountLifecycleChallengeRequested(event) => event.occurred_at(),
        }
    }

    fn version(&self) -> u32 {
        match self {
            Self::UserSignedUp(event) => event.version(),
            Self::UserEmailVerified(event) => event.version(),
            Self::UserLoggedIn(event) => event.version(),
            Self::PasswordResetRequested(event) => event.version(),
            Self::UserSuspended(event) => event.version(),
            Self::UserReactivated(event) => event.version(),
            Self::UserDeletionPending(event) => event.version(),
            Self::UserDeletionCancelled(event) => event.version(),
            Self::UserErased(event) => event.version(),
            Self::AccountLifecycleChallengeRequested(event) => event.version(),
        }
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        serde_json::to_string(self)
            .map_err(|e| ServiceError::internal(format!("Failed to serialize event: {e}")))
    }

    fn metadata(&self) -> HashMap<String, String> {
        match self {
            Self::UserSignedUp(event) => event.metadata(),
            Self::UserEmailVerified(event) => event.metadata(),
            Self::UserLoggedIn(event) => event.metadata(),
            Self::PasswordResetRequested(event) => event.metadata(),
            Self::UserSuspended(event) => event.metadata(),
            Self::UserReactivated(event) => event.metadata(),
            Self::UserDeletionPending(event) => event.metadata(),
            Self::UserDeletionCancelled(event) => event.metadata(),
            Self::UserErased(event) => event.metadata(),
            Self::AccountLifecycleChallengeRequested(event) => event.metadata(),
        }
    }
}

// Convenience methods for IamDomainEvent
impl IamDomainEvent {
    /// Get the user ID associated with this event
    #[must_use]
    pub const fn user_id(&self) -> Uuid {
        match self {
            Self::UserSignedUp(event) => event.user_id,
            Self::UserEmailVerified(event) => event.user_id,
            Self::UserLoggedIn(event) => event.user_id,
            Self::PasswordResetRequested(event) => event.user_id,
            Self::UserSuspended(event) => event.user_id,
            Self::UserReactivated(event) => event.user_id,
            Self::UserDeletionPending(event) => event.user_id,
            Self::UserDeletionCancelled(event) => event.user_id,
            Self::UserErased(event) => event.user_id,
            Self::AccountLifecycleChallengeRequested(event) => event.user_id,
        }
    }
}

impl From<IamDomainEvent> for Box<dyn DomainEvent + 'static> {
    fn from(event: IamDomainEvent) -> Self {
        Box::new(event)
    }
}
