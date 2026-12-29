use rustycog::core::error::DomainError;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectStatus {
    Draft,
    Active,
    Archived,
    Suspended,
}

impl ProjectStatus {
    /// Check if this status can transition to the target status
    #[must_use]
    pub fn can_transition_to(&self, target: &Self) -> bool {
        match (self, target) {
            // Draft→Active|Archived, Active→Archived|Suspended, Suspended→Active|Archived
            // Allowing Draft→Archived lets project owners independently archive unpublished
            // projects to resolve STORY-015/STORY-017 account lifecycle responsibilities.
            (Self::Draft | Self::Suspended, Self::Active | Self::Archived)
            | (Self::Active, Self::Archived | Self::Suspended) => true,
            // Same status is always allowed (no-op)
            (current, target) if current == target => true,
            // All other transitions are invalid
            _ => false,
        }
    }

    /// Attempt to transition to the target status.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the transition from the current status to `target` is not allowed.
    pub fn transition_to(&self, target: Self) -> Result<Self, DomainError> {
        if self.can_transition_to(&target) {
            Ok(target)
        } else {
            Err(DomainError::business_rule_violation(&format!(
                "Cannot transition project from {self:?} to {target:?}"
            )))
        }
    }

    /// Explicitly unarchive an archived project (`STORY-018`).
    ///
    /// Kept distinct from [`Self::transition_to`] so `/resume` cannot bypass
    /// parent-organization and `archive_reason` checks.
    ///
    /// # Errors
    /// Returns [`DomainError`] if the project is not currently archived.
    pub fn unarchive(&self) -> Result<Self, DomainError> {
        if *self == Self::Archived {
            Ok(Self::Active)
        } else {
            Err(DomainError::business_rule_violation(
                "Only archived projects can be unarchived",
            ))
        }
    }

    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Archived => "archived",
            Self::Suspended => "suspended",
        }
    }
}

impl FromStr for ProjectStatus {
    type Err = DomainError;

    /// Parse a project status from a string.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `s` is not a recognized project status.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "draft" => Ok(Self::Draft),
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            "suspended" => Ok(Self::Suspended),
            _ => Err(DomainError::invalid_input(&format!(
                "Invalid project status: {s}"
            ))),
        }
    }
}

impl std::fmt::Display for ProjectStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_valid_transitions() {
        assert!(ProjectStatus::Draft.can_transition_to(&ProjectStatus::Active));
        assert!(ProjectStatus::Draft.can_transition_to(&ProjectStatus::Archived));
        assert!(ProjectStatus::Active.can_transition_to(&ProjectStatus::Archived));
        assert!(ProjectStatus::Active.can_transition_to(&ProjectStatus::Suspended));
    }

    #[test]
    fn test_invalid_transitions() {
        assert!(ProjectStatus::Suspended.can_transition_to(&ProjectStatus::Active));
        assert!(ProjectStatus::Suspended.can_transition_to(&ProjectStatus::Archived));
        assert!(!ProjectStatus::Draft.can_transition_to(&ProjectStatus::Suspended));
        assert!(!ProjectStatus::Archived.can_transition_to(&ProjectStatus::Active));
        assert!(!ProjectStatus::Suspended.can_transition_to(&ProjectStatus::Draft));
    }

    #[test]
    fn test_same_status_allowed() {
        assert!(ProjectStatus::Draft.can_transition_to(&ProjectStatus::Draft));
        assert!(ProjectStatus::Active.can_transition_to(&ProjectStatus::Active));
    }

    #[test]
    fn unarchive_is_distinct_from_resume_transition() {
        assert!(!ProjectStatus::Archived.can_transition_to(&ProjectStatus::Active));
        assert_eq!(
            ProjectStatus::Archived.unarchive().expect("unarchive ok"),
            ProjectStatus::Active
        );
        assert!(ProjectStatus::Suspended.unarchive().is_err());
        assert!(ProjectStatus::Active.unarchive().is_err());
    }
}
