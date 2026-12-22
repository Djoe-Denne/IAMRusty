//! Service scope and validated, bounded fixed-window policies.

use std::env::VarError;

/// One configured service role per admission client and Redis ACL.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// Anonymous authentication attempts and sensitive account operations.
    Iam,
    /// Verified principal operations and established-session challenges.
    ExtAuthz,
    /// Organization authority for Hive resources.
    Hive,
    /// Organization authority for Manifesto resources.
    Manifesto,
}

impl Service {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Iam => "iam",
            Self::ExtAuthz => "ext-authz",
            Self::Hive => "hive",
            Self::Manifesto => "manifesto",
        }
    }

    pub(crate) fn setting(self, suffix: &str) -> Result<String, VarError> {
        let prefix = match self {
            Self::Iam => "IAM",
            Self::ExtAuthz => "EXT_AUTHZ",
            Self::Hive => "HIVE",
            Self::Manifesto => "MANIFESTO",
        };
        std::env::var(format!("{prefix}_ADMISSION_{suffix}"))
    }
}

/// Server-selected class. Arbitrary targets are never counter names.
#[derive(Clone, Copy)]
pub enum Operation {
    /// GET and HEAD share a read budget.
    Read,
    /// Every other admitted method uses the write budget.
    Write,
}

/// Limits for authenticated operations and non-authorizing session challenges.
#[derive(Clone, Copy)]
pub struct OperationPolicy {
    /// Reads per principal or authoritative organization.
    pub read_limit: u32,
    /// Mutations per principal or authoritative organization.
    pub write_limit: u32,
    /// Challenges per opaque session reference, separate from principal budgets.
    pub challenge_limit: u32,
    /// Duration measured by Redis from the first accepted request.
    pub window_seconds: u64,
}

impl Default for OperationPolicy {
    fn default() -> Self {
        Self {
            read_limit: 600,
            write_limit: 120,
            challenge_limit: 720,
            window_seconds: 60,
        }
    }
}

impl OperationPolicy {
    pub(crate) fn load(service: Service) -> Result<Self, &'static str> {
        Self::parse(|name| service.setting(name))
    }

    fn parse(read: impl Fn(&str) -> Result<String, VarError>) -> Result<Self, &'static str> {
        let value = |name, default| match read(name) {
            Ok(text) if text.bytes().all(|byte| byte.is_ascii_digit()) => text
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("invalid admission limit"),
            Err(VarError::NotPresent) => Ok(default),
            _ => Err("invalid admission limit"),
        };
        let defaults = Self::default();
        let seconds = value("WINDOW_SECONDS", 60)?;
        if seconds > 3600 {
            return Err("invalid admission window");
        }
        Ok(Self {
            read_limit: value("READ_LIMIT", defaults.read_limit)?,
            write_limit: value("WRITE_LIMIT", defaults.write_limit)?,
            challenge_limit: value("CHALLENGE_LIMIT", defaults.challenge_limit)?,
            window_seconds: u64::from(seconds),
        })
    }

    pub(crate) const fn limit(self, operation: Operation) -> u32 {
        match operation {
            Operation::Read => self.read_limit,
            Operation::Write => self.write_limit,
        }
    }
}

/// IAM's existing window and account cap, plus the network aggregate.
#[derive(Clone, Copy)]
pub struct SourcePolicy {
    /// Per-address cap.
    pub source_limit: u32,
    /// Per-IPv4 /24 or IPv6 /64 cap.
    pub subnet_limit: u32,
    /// Per-identifier cap when this operation provides an account identifier.
    pub account_limit: u32,
    /// Fixed window anchored by the first debit.
    pub window_seconds: u64,
}

impl SourcePolicy {
    pub(crate) fn valid(self) -> bool {
        self.source_limit > 0
            && self.subnet_limit > 0
            && self.account_limit > 0
            && (1..=3600).contains(&self.window_seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_budgets_have_defaults_but_malformed_values_are_fatal() {
        let policy = OperationPolicy::parse(|key| match key {
            "READ_LIMIT" => Ok("3".into()),
            "CHALLENGE_LIMIT" => Ok("5".into()),
            "WINDOW_SECONDS" => Ok("2".into()),
            _ => Err(VarError::NotPresent),
        })
        .unwrap();
        assert_eq!(policy.read_limit, 3);
        assert_eq!(policy.write_limit, 120);
        assert_eq!(policy.challenge_limit, 5);
        assert_eq!(policy.window_seconds, 2);
        for field in [
            "READ_LIMIT",
            "WRITE_LIMIT",
            "CHALLENGE_LIMIT",
            "WINDOW_SECONDS",
        ] {
            for invalid in ["", "0", " -1", "3s", "4294967296"] {
                assert!(OperationPolicy::parse(|key| {
                    if field == key {
                        Ok(invalid.into())
                    } else {
                        Err(VarError::NotPresent)
                    }
                })
                .is_err());
            }
        }
        assert!(OperationPolicy::parse(|_| Ok("3601".into())).is_err());
    }
}
