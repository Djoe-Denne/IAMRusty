//! Progressive Client-Integrity Organization Policy (STORY-041.02 E2-E3 / ADR 0511 Pillar 8.4).
//!
//! Organizations default to `Standard` (100% unrestricted normal browser compatibility).
//! Security-sensitive organizations may opt into `StrictVerifiedClientRequired`, which
//! degrades unverified browsers cleanly to `DegradedReadOnlyNonCustody` mode rather than
//! locking members out with an opaque error.

use serde::{Deserialize, Serialize};

/// Machine error code returned when a strict-policy organization blocks an admin or
/// custody mutation from an unverified browser while keeping read-only access available.
pub const CLIENT_INTEGRITY_DEGRADED_CODE: &str = "client_integrity_degraded_read_only";

/// Organization-level progressive client-integrity setting configured by Owners in Hive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientIntegrityPolicy {
    /// Default: standard desktop and mobile browsers have full unrestricted access.
    #[default]
    Standard,
    /// Opt-in: Owner/Admin mutations and private custody access require a verified client.
    StrictVerifiedClientRequired,
}

/// Cryptographically attested client integrity tier bound to the active browser/desktop session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientAttestationLevel {
    /// Standard desktop or mobile browser without out-of-band verifier attestation.
    UnverifiedStandardBrowser,
    /// Browser verified via out-of-band Manifest V3 Store extension / enterprise attestation.
    ExtensionVerifiedBrowser,
    /// Zero-remote-JS offline-signed Tauri desktop shell with host-bound attestation.
    TauriDesktopVerified,
}

/// Action sensitivity class evaluated against [`ClientIntegrityPolicy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientActionClass {
    /// Read-only non-custody views (dashboard, project metadata, notifications).
    ReadOnlyNonCustody,
    /// Owner/Admin organization mutations or private custody secret access.
    AdminOrCustodySensitive,
}

/// Resulting access mode communicated to the client and enforcement layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ClientAccessDecision {
    /// Full access granted under the organization's policy.
    FullAccess,
    /// Graceful read-only non-custody degraded mode (never an opaque lockout).
    DegradedReadOnlyNonCustody { error_code: &'static str },
}

impl ClientIntegrityPolicy {
    /// Evaluate whether `attestation` receives full access or graceful read-only degradation.
    #[must_use]
    pub const fn evaluate(
        self,
        attestation: ClientAttestationLevel,
        action: ClientActionClass,
    ) -> ClientAccessDecision {
        match (self, attestation, action) {
            (
                Self::StrictVerifiedClientRequired,
                ClientAttestationLevel::UnverifiedStandardBrowser,
                ClientActionClass::AdminOrCustodySensitive,
            ) => ClientAccessDecision::DegradedReadOnlyNonCustody {
                error_code: CLIENT_INTEGRITY_DEGRADED_CODE,
            },
            _ => ClientAccessDecision::FullAccess,
        }
    }

    /// Return `true` when the client session should display the graceful read-only banner.
    #[must_use]
    pub const fn is_degraded_session(self, attestation: ClientAttestationLevel) -> bool {
        matches!(
            (self, attestation),
            (
                Self::StrictVerifiedClientRequired,
                ClientAttestationLevel::UnverifiedStandardBrowser
            )
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClientAccessDecision, ClientActionClass, ClientAttestationLevel, ClientIntegrityPolicy,
        CLIENT_INTEGRITY_DEGRADED_CODE,
    };

    #[test]
    fn defaults_to_standard_unrestricted_and_degrades_strict_unverified_gracefully() {
        assert_eq!(
            ClientIntegrityPolicy::default(),
            ClientIntegrityPolicy::Standard
        );

        // Standard mode never degrades any browser or action.
        for att in [
            ClientAttestationLevel::UnverifiedStandardBrowser,
            ClientAttestationLevel::ExtensionVerifiedBrowser,
            ClientAttestationLevel::TauriDesktopVerified,
        ] {
            assert!(!ClientIntegrityPolicy::Standard.is_degraded_session(att));
            assert_eq!(
                ClientIntegrityPolicy::Standard
                    .evaluate(att, ClientActionClass::AdminOrCustodySensitive),
                ClientAccessDecision::FullAccess
            );
        }

        // Strict mode permits verified Extension and Tauri Desktop clients fully.
        for verified in [
            ClientAttestationLevel::ExtensionVerifiedBrowser,
            ClientAttestationLevel::TauriDesktopVerified,
        ] {
            assert!(
                !ClientIntegrityPolicy::StrictVerifiedClientRequired.is_degraded_session(verified)
            );
            assert_eq!(
                ClientIntegrityPolicy::StrictVerifiedClientRequired
                    .evaluate(verified, ClientActionClass::AdminOrCustodySensitive),
                ClientAccessDecision::FullAccess
            );
        }

        // Strict mode degrades unverified browsers cleanly: reads allowed, admin/custody degraded.
        assert!(ClientIntegrityPolicy::StrictVerifiedClientRequired
            .is_degraded_session(ClientAttestationLevel::UnverifiedStandardBrowser));
        assert_eq!(
            ClientIntegrityPolicy::StrictVerifiedClientRequired.evaluate(
                ClientAttestationLevel::UnverifiedStandardBrowser,
                ClientActionClass::ReadOnlyNonCustody,
            ),
            ClientAccessDecision::FullAccess
        );
        assert_eq!(
            ClientIntegrityPolicy::StrictVerifiedClientRequired.evaluate(
                ClientAttestationLevel::UnverifiedStandardBrowser,
                ClientActionClass::AdminOrCustodySensitive,
            ),
            ClientAccessDecision::DegradedReadOnlyNonCustody {
                error_code: CLIENT_INTEGRITY_DEGRADED_CODE,
            }
        );
    }
}
