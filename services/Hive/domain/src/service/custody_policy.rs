//! Custody transitions use only verified observations and the reviewed generation.
use crate::port::custody::{Action, Fault, Phase};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActiveKey {
    pub reference: Uuid,
    pub version: i32,
}

#[derive(Clone, Copy)]
pub struct Policy {
    pub phase: Phase,
    pub key: Option<ActiveKey>,
    pub minimum_available: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Work {
    Withdraw,
    Verify { reference: Option<Uuid> },
    Rotate { version: i32 },
    Rewrap { snapshot: Option<Uuid> },
    Capture(Uuid),
    Check(Uuid),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Outcome {
    pub phase: Phase,
    pub verified: bool,
    pub reason: &'static str,
}

impl Policy {
    /// # Errors
    /// Refuses stale generations, disallowed transitions and invalid stored state.
    pub fn plan(self, action: Action, generation: i64) -> Result<Work, Fault> {
        action.admit(self.phase, generation)?;
        if self.key.is_none() != (self.phase == Phase::SetupRequired) {
            return Err(Fault::Integrity);
        }
        Ok(match action {
            Action::Report => return Err(Fault::Conflict),
            Action::Withdraw { .. } => Work::Withdraw,
            Action::Verify { reference, .. } => Work::Verify { reference },
            Action::Restore { .. } => Work::Verify { reference: None },
            Action::Rotate { version, .. } => Work::Rotate { version },
            Action::Advance { .. } => Work::Rewrap { snapshot: None },
            Action::RewrapBackup { snapshot, .. } => Work::Rewrap {
                snapshot: Some(snapshot),
            },
            Action::Backup { snapshot, .. } => Work::Capture(snapshot),
            Action::CheckBackup { snapshot, .. } => Work::Check(snapshot),
        })
    }

    /// # Errors
    /// A later observation cannot bring back a destroyed version.
    pub const fn observe(self, minimum_available: i32) -> Result<i32, Fault> {
        if minimum_available < self.minimum_available {
            return Err(Fault::Integrity);
        }
        Ok(minimum_available)
    }

    /// # Errors
    /// An existing binding stays pinned until its exact successor is verified.
    pub fn verification_version(self, work: Work, latest: i32) -> Result<i32, Fault> {
        let version = match work {
            Work::Verify { .. } => self.key.map_or(latest, |key| key.version),
            Work::Rotate { version }
                if version == latest && self.key.is_some_and(|key| version > key.version) =>
            {
                version
            }
            _ => return Err(Fault::Conflict),
        };
        if version < self.minimum_available {
            return Err(Fault::Lost);
        }
        if version <= 0 || version > latest {
            return Err(Fault::Integrity);
        }
        Ok(version)
    }

    /// # Errors
    /// Only a usable active key can receive rewrapped dependencies.
    pub fn rotation_window(self) -> Result<std::ops::Range<i32>, Fault> {
        let active = self.key.ok_or(Fault::Integrity)?;
        if self.phase != Phase::Ready {
            return Err(Fault::Denied);
        }
        if active.version < self.minimum_available {
            return Err(Fault::Lost);
        }
        Ok(self.minimum_available.max(1)..active.version)
    }

    /// Losing history does not disable a surviving active key. A temporary
    /// refusal never certifies destruction or undoes a deliberate withdrawal.
    #[must_use]
    pub fn failure(self, error: Fault) -> Option<Phase> {
        if !matches!(
            error,
            Fault::Ineligible
                | Fault::Refused
                | Fault::Integrity
                | Fault::Lost
                | Fault::Unavailable
        ) {
            return None;
        }
        Some(match self.key {
            Some(key) if key.version < self.minimum_available => Phase::Lost,
            Some(_)
                if error != Fault::Lost
                    && !matches!(self.phase, Phase::Withdrawn | Phase::Lost) =>
            {
                Phase::Unavailable
            }
            _ => self.phase,
        })
    }

    #[must_use]
    pub fn complete(self, work: Work, failure: Option<Fault>) -> Outcome {
        if let Some(error) = failure {
            let alternative = matches!(work, Work::Verify { reference: Some(id) }
                if self.key.is_some_and(|key| key.reference != id));
            let phase = if alternative {
                self.phase
            } else {
                self.failure(error).unwrap_or(self.phase)
            };
            return Outcome {
                phase,
                verified: false,
                reason: error.label(),
            };
        }
        let (phase, verified) = match work {
            Work::Withdraw => (Phase::Withdrawn, false),
            Work::Verify { .. } | Work::Rotate { .. } => (Phase::Ready, true),
            Work::Rewrap { .. } | Work::Check(_) | Work::Capture(_) => (self.phase, false),
        };
        Outcome {
            phase,
            verified,
            reason: "passed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, ActiveKey, Fault, Phase, Policy, Uuid, Work};

    fn ready() -> Policy {
        Policy {
            phase: Phase::Ready,
            key: Some(ActiveKey {
                reference: Uuid::new_v4(),
                version: 3,
            }),
            minimum_available: 2,
        }
    }

    #[test]
    fn rotation_skips_destroyed_history_but_never_skips_an_active_key_loss() {
        let mut policy = ready();
        assert_eq!(policy.rotation_window(), Ok(2..3));
        assert_eq!(policy.observe(1), Err(Fault::Integrity));
        assert_eq!(policy.failure(Fault::Lost), Some(Phase::Ready));
        assert_eq!(policy.failure(Fault::Refused), Some(Phase::Unavailable));
        assert_eq!(policy.failure(Fault::Storage), None);
        let next = policy
            .plan(
                Action::Rotate {
                    generation: 7,
                    version: 4,
                },
                7,
            )
            .unwrap();
        assert_eq!(policy.verification_version(next, 5), Err(Fault::Conflict));
        assert_eq!(policy.verification_version(next, 4), Ok(4));
        assert_eq!(
            policy.verification_version(Work::Rotate { version: 3 }, 3),
            Err(Fault::Conflict)
        );
        policy.minimum_available = 4;
        assert_eq!(policy.rotation_window(), Err(Fault::Lost));
        assert_eq!(policy.failure(Fault::Lost), Some(Phase::Lost));
    }

    #[test]
    fn recovery_needs_an_explicit_action_and_a_successful_test() {
        let mut policy = ready();
        let unrelated = Work::Verify {
            reference: Some(Uuid::new_v4()),
        };
        assert_eq!(
            policy.complete(unrelated, Some(Fault::Ineligible)).phase,
            Phase::Ready
        );
        let withdraw = policy.plan(Action::Withdraw { generation: 7 }, 7).unwrap();
        policy.phase = policy.complete(withdraw, None).phase;
        assert_eq!(policy.phase, Phase::Withdrawn);
        assert_eq!(policy.rotation_window(), Err(Fault::Denied));
        assert_eq!(
            policy.plan(Action::Advance { generation: 8 }, 8),
            Err(Fault::Conflict)
        );
        let restore = policy.plan(Action::Restore { generation: 8 }, 8).unwrap();
        assert_eq!(policy.verification_version(restore, 4), Ok(3));
        assert_eq!(
            policy.complete(restore, Some(Fault::Unavailable)).phase,
            Phase::Withdrawn
        );
        let outcome = policy.complete(restore, None);
        assert!(outcome.verified);
        assert_eq!(outcome.phase, Phase::Ready);
    }
}
