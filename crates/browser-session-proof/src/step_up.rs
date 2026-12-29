//! Scoped `< 300 s` Passkey/WebAuthn or TOTP step-up freshness policy (STORY-039.01 E2 / ADR 0511 Pillar 2).
//!
//! Enforces strict anti-fatigue step-up verification exclusively on the six
//! high-blast-radius administrative and account mutations without affecting
//! routine login continuity, reads, comments, or standard edits.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Maximum accepted age (strictly `< 300` seconds) for a step-up verification timestamp.
pub const STEP_UP_MAX_AGE_SECS: i64 = 300;
/// Machine-readable error code returned with `403 Forbidden` when fresh step-up is required.
pub const STEP_UP_REQUIRED_CODE: &str = "step_up_required";
/// Gateway-forwarded trusted header carrying the session's `step_up_verified_at` Unix timestamp.
pub const STEP_UP_VERIFIED_AT_HEADER: &str = "x-principal-step-up-verified-at";
/// Small bounded tolerance for clock skew between replicated IAM session storage and service nodes.
const MAX_FUTURE_SKEW_SECS: i64 = 5;

/// Closed catalog of high-blast-radius mutations requiring fresh step-up (`< 300 s`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighBlastRadiusAction {
    /// Organization deletion or archival (`Hive`).
    DeleteOrArchiveOrganization,
    /// Organization custody key rotation, mode change, or KMS withdrawal (`Hive`).
    OrganizationCustodyChange,
    /// Changing project visibility to `Public` or publishing/creating a public project (`Manifesto`).
    MakeProjectPublic,
    /// Creating, updating, or disabling enterprise SSO / directory connections (`Hive` / `IAMRusty`).
    EnterpriseDirectoryMutation,
    /// Changing primary verified email or password (`IAMRusty`).
    ChangePrimaryEmailOrPassword,
    /// Replacing or disabling MFA / recovery factors (`IAMRusty`).
    ChangeMfaOrRecoveryFactors,
    /// Deleting a project (`Manifesto`).
    DeleteProject,
    /// Transferring project ownership to another member (`Manifesto`).
    TransferProjectOwnership,
    /// Assigning or elevating an organization `Admin`/`Owner` role (`Hive`).
    ElevateOrganizationRole,
    /// Suspending or requesting deletion of a user account (`IAMRusty`).
    SuspendOrDeleteAccount,
}

impl HighBlastRadiusAction {
    /// Closed list of all protected high-blast-radius operations.
    pub const ALL: [Self; 10] = [
        Self::DeleteOrArchiveOrganization,
        Self::OrganizationCustodyChange,
        Self::MakeProjectPublic,
        Self::EnterpriseDirectoryMutation,
        Self::ChangePrimaryEmailOrPassword,
        Self::ChangeMfaOrRecoveryFactors,
        Self::DeleteProject,
        Self::TransferProjectOwnership,
        Self::ElevateOrganizationRole,
        Self::SuspendOrDeleteAccount,
    ];

    /// Stable machine identifier emitted in `403 step_up_required` payloads and telemetry.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DeleteOrArchiveOrganization => "delete_or_archive_organization",
            Self::OrganizationCustodyChange => "organization_custody_change",
            Self::MakeProjectPublic => "make_project_public",
            Self::EnterpriseDirectoryMutation => "enterprise_directory_mutation",
            Self::ChangePrimaryEmailOrPassword => "change_primary_email_or_password",
            Self::ChangeMfaOrRecoveryFactors => "change_mfa_or_recovery_factors",
            Self::DeleteProject => "delete_project",
            Self::TransferProjectOwnership => "transfer_project_ownership",
            Self::ElevateOrganizationRole => "elevate_organization_role",
            Self::SuspendOrDeleteAccount => "suspend_or_delete_account",
        }
    }
}

/// Interactive verification factors capable of refreshing `step_up_verified_at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepUpFactor {
    /// Primary phishing-resistant `WebAuthn` / Passkey user-verification assertion.
    PasskeyWebAuthn,
    /// Secondary TOTP authenticator code consumption fallback.
    Totp,
}

/// Fail-closed `403 Forbidden` payload returned when step-up verification is missing or stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct StepUpRequiredError {
    /// Stable machine-readable code (`"step_up_required"`).
    pub error_code: &'static str,
    /// High-blast-radius action that triggered the step-up denial.
    pub action: HighBlastRadiusAction,
    /// Maximum allowed age in seconds for a valid step-up timestamp.
    pub max_age_secs: i64,
}

/// Enforce that `step_up_verified_at` is present and strictly younger than 300 seconds.
///
/// # Errors
/// Returns [`StepUpRequiredError`] (`error_code = "step_up_required"`) when missing,
/// at or beyond 300 seconds old, or implausibly far in the future.
pub fn require_fresh_step_up(
    action: HighBlastRadiusAction,
    step_up_verified_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<(), StepUpRequiredError> {
    let denied = StepUpRequiredError {
        error_code: STEP_UP_REQUIRED_CODE,
        action,
        max_age_secs: STEP_UP_MAX_AGE_SECS,
    };
    let Some(verified_at) = step_up_verified_at else {
        return Err(denied);
    };
    if verified_at > now + Duration::seconds(MAX_FUTURE_SKEW_SECS) {
        return Err(denied);
    }
    let age = now.signed_duration_since(verified_at);
    if age >= Duration::seconds(STEP_UP_MAX_AGE_SECS) {
        return Err(denied);
    }
    Ok(())
}

/// Parse a gateway-forwarded `x-principal-step-up-verified-at` header (Unix seconds or RFC 3339).
#[must_use]
pub fn parse_step_up_verified_at(raw: Option<&str>) -> Option<DateTime<Utc>> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<i64>() {
        return DateTime::from_timestamp(secs, 0);
    }
    DateTime::parse_from_rfc3339(trimmed)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

/// Return `true` when `RUN_ENV` is unset or anything outside explicit local dev/test profiles.
pub use security_invariants::is_hardened_runtime;

/// Enforce `< 300 s` step-up freshness for gateway-admitted requests (`x-principal-iss`
/// present) or any request supplying `x-principal-step-up-verified-at`.
///
/// Rejects missing, duplicate, malformed, stale (`>= 300 s`), or future-skewed headers fail-closed.
/// When `hardened` is `true` (all non-dev/test runtimes), missing gateway principal headers
/// also fail closed so a misconfigured non-mesh listener can never bypass step-up checks.
///
/// # Errors
/// Returns [`StepUpRequiredError`] (`error_code = "step_up_required"`) when step-up is missing or stale.
pub fn check_header_step_up(
    action: HighBlastRadiusAction,
    has_principal_headers: bool,
    step_up_header_count: usize,
    step_up_header: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), StepUpRequiredError> {
    check_header_step_up_mode(
        action,
        has_principal_headers,
        step_up_header_count,
        step_up_header,
        now,
        is_hardened_runtime(std::env::var("RUN_ENV").ok().as_deref()),
    )
}

/// Explicit-mode variant of [`check_header_step_up`] for deterministic tests.
///
/// # Errors
/// Returns [`StepUpRequiredError`] when step-up is missing, duplicate, malformed, stale, or future-skewed.
pub fn check_header_step_up_mode(
    action: HighBlastRadiusAction,
    has_principal_headers: bool,
    step_up_header_count: usize,
    step_up_header: Option<&str>,
    now: DateTime<Utc>,
    hardened: bool,
) -> Result<(), StepUpRequiredError> {
    if !hardened && !has_principal_headers && step_up_header_count == 0 {
        return Ok(());
    }
    if step_up_header_count != 1 {
        return Err(StepUpRequiredError {
            error_code: STEP_UP_REQUIRED_CODE,
            action,
            max_age_secs: STEP_UP_MAX_AGE_SECS,
        });
    }
    let verified_at = parse_step_up_verified_at(step_up_header);
    require_fresh_step_up(action, verified_at, now)
}

#[cfg(test)]
mod tests {
    use super::{
        parse_step_up_verified_at, require_fresh_step_up, HighBlastRadiusAction, StepUpFactor,
        STEP_UP_MAX_AGE_SECS, STEP_UP_REQUIRED_CODE,
    };
    use chrono::{DateTime, Duration, Utc};

    #[test]
    fn enforces_strict_sub_300s_step_up_across_all_six_high_blast_radius_actions() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).expect("now");
        assert_eq!(HighBlastRadiusAction::ALL.len(), 10);
        for action in HighBlastRadiusAction::ALL {
            assert_ne!(action.as_str(), "");
            // Missing timestamp fails closed.
            let missing = require_fresh_step_up(action, None, now).expect_err("missing denied");
            assert_eq!(missing.error_code, STEP_UP_REQUIRED_CODE);
            assert_eq!(missing.action, action);
            assert_eq!(missing.max_age_secs, STEP_UP_MAX_AGE_SECS);
            // Exactly 300s old fails closed.
            assert!(
                require_fresh_step_up(action, Some(now - Duration::seconds(300)), now).is_err()
            );
            // Implausibly far in the future fails closed.
            assert!(require_fresh_step_up(action, Some(now + Duration::seconds(60)), now).is_err());
            // 299s old succeeds.
            assert!(require_fresh_step_up(action, Some(now - Duration::seconds(299)), now).is_ok());
        }
        assert_ne!(StepUpFactor::PasskeyWebAuthn, StepUpFactor::Totp);
    }

    #[test]
    fn parses_unix_and_rfc3339_step_up_headers_and_rejects_garbage() {
        let expected = DateTime::from_timestamp(1_800_000_000, 0).expect("ts");
        assert_eq!(
            parse_step_up_verified_at(Some("1800000000")),
            Some(expected)
        );
        assert_eq!(
            parse_step_up_verified_at(Some(&expected.to_rfc3339())),
            Some(expected)
        );
        assert_eq!(parse_step_up_verified_at(None), None);
        assert_eq!(parse_step_up_verified_at(Some("   ")), None);
        assert_eq!(parse_step_up_verified_at(Some("not-a-timestamp")), None);
        assert!(parse_step_up_verified_at(Some(&Utc::now().to_rfc3339())).is_some());
    }

    #[test]
    fn header_step_up_check_rejects_missing_duplicate_and_stale_headers() {
        use super::{check_header_step_up_mode, is_hardened_runtime};
        let now = DateTime::from_timestamp(1_800_000_000, 0).expect("now");
        let fresh = (now - Duration::seconds(60)).timestamp().to_string();
        let stale = (now - Duration::seconds(300)).timestamp().to_string();
        let action = HighBlastRadiusAction::DeleteOrArchiveOrganization;
        assert!(check_header_step_up_mode(action, true, 1, Some(&fresh), now, true).is_ok());
        assert!(check_header_step_up_mode(action, true, 0, None, now, true).is_err());
        assert!(check_header_step_up_mode(action, true, 2, Some(&fresh), now, true).is_err());
        assert!(check_header_step_up_mode(action, true, 1, Some(&stale), now, true).is_err());
        assert!(check_header_step_up_mode(action, false, 1, Some(&stale), now, true).is_err());
        // Hardened mode rejects direct requests without gateway principal headers.
        assert!(check_header_step_up_mode(action, false, 0, None, now, true).is_err());
        assert!(check_header_step_up_mode(action, false, 0, None, now, false).is_ok());
        assert!(is_hardened_runtime(None));
        assert!(is_hardened_runtime(Some("production")));
        assert!(!is_hardened_runtime(Some("test")));
        assert!(!is_hardened_runtime(Some("development")));
    }
}
