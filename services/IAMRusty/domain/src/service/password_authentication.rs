//! Token-free password preparation for browser-session finalization.
//!
//! This snapshot is internal authentication material, not a session or an
//! authorization decision. A writer must recheck it, account eligibility,
//! current factor enrollment and deadlines when committing a session.

use uuid::Uuid;

/// A verified credential snapshot. Deliberately neither serializable nor Debug.
pub struct PreparedPasswordAuthentication {
    pub user_id: Uuid,
    pub auth_epoch: u64,
    pub verified_email_id: Uuid,
    pub password_hash: String,
}
