//! Token-free password preparation for browser-session finalization.
//!
//! This snapshot is internal authentication material, not a session or an
//! authorization decision. A writer must recheck it, account eligibility,
//! current factor enrollment and deadlines when committing a session.

use uuid::Uuid;

/// Byte bounds for a submitted password. Existing passwords are never
/// trimmed or subjected to the policy for new registrations.
#[must_use]
pub const fn accepts_password_input(password: &str) -> bool {
    !password.is_empty() && password.len() <= 4096
}

/// A verified credential snapshot. Deliberately neither serializable nor Debug.
pub struct PreparedPasswordAuthentication {
    pub user_id: Uuid,
    pub auth_epoch: u64,
    pub verified_email_id: Uuid,
    pub password_hash: String,
}

#[cfg(test)]
mod tests {
    use super::accepts_password_input;

    #[test]
    fn candidate_bounds_are_in_bytes_and_do_not_apply_signup_rules() {
        assert!(!accepts_password_input(""));
        assert!(accepts_password_input(" "));
        let mut candidate = "é".repeat(2048);
        assert!(accepts_password_input(&candidate));
        candidate.push('x');
        assert!(!accepts_password_input(&candidate));
    }
}
