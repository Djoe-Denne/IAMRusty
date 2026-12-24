use chrono::{DateTime, Utc};
use std::{
    cmp::Ordering,
    sync::{Arc, RwLock},
    time::Duration,
};
use uuid::Uuid;

const MAX_PROOF_AGE: Duration = Duration::from_secs(3);
const SNAPSHOT_BUDGET: Duration = Duration::from_millis(200);

pub fn canonical_epoch(text: &str) -> Option<u64> {
    let value = text.parse::<u64>().ok()?;
    (value.to_string() == text).then_some(value)
}

#[derive(Clone, Copy)]
pub struct Proof {
    pub(super) challenge: Uuid,
    pub(super) generation: Uuid,
    pub(super) started: Duration,
}

#[derive(Clone, Copy)]
pub struct Snapshot {
    pub(super) ready_generation: Option<Uuid>,
    pub(super) applied_challenge: Option<Uuid>,
    pub(super) epoch: Option<u64>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserSession {
    pub issuer: String,
    pub user_id: Uuid,
    pub auth_epoch: u64,
    pub public_jwk: String,
    pub expires_at: DateTime<Utc>,
    pub idle_expires_at: DateTime<Utc>,
    #[serde(default)]
    pub step_up_verified_at: Option<DateTime<Utc>>,
}

impl BrowserSession {
    pub(super) fn unexpired(&self, now: DateTime<Utc>) -> bool {
        now < self.expires_at && now < self.idle_expires_at
    }

    pub(super) fn usable_for(&self, now: DateTime<Utc>, confirming_logout: bool) -> bool {
        if confirming_logout {
            now < self.expires_at
        } else {
            self.unexpired(now)
        }
    }
}

pub struct BrowserSnapshot {
    pub proof: Snapshot,
    pub session: Option<(BrowserSession, bool)>,
}

pub enum BrowserDecision {
    Live(BrowserSession, Proof),
    Revoked,
    NotVisible,
    NeedAuthority,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Live,
    Revoked,
    NeedAuthority,
}

impl Proof {
    fn is_fresh(self, now: Duration) -> bool {
        now.checked_sub(self.started)
            .is_some_and(|age| age < MAX_PROOF_AGE)
    }

    fn attests(self, now: Duration, snapshot: &Snapshot) -> bool {
        self.is_fresh(now)
            && snapshot.ready_generation == Some(self.generation)
            && snapshot.applied_challenge == Some(self.challenge)
    }

    fn decide(&self, now: Duration, snapshot: &Snapshot, claim: Option<u64>) -> Decision {
        if !self.attests(now, snapshot) {
            return Decision::NeedAuthority;
        }
        let Some(epoch) = snapshot.epoch else {
            return Decision::NeedAuthority;
        };
        match claim.unwrap_or(0).cmp(&epoch) {
            Ordering::Less => Decision::Revoked,
            Ordering::Equal => Decision::Live,
            Ordering::Greater => Decision::NeedAuthority,
        }
    }

    fn decide_browser(
        self,
        now: Duration,
        utc: DateTime<Utc>,
        data: BrowserSnapshot,
        confirming_logout: bool,
    ) -> BrowserDecision {
        if !self.attests(now, &data.proof) {
            return BrowserDecision::NeedAuthority;
        }
        let Some((session, terminated)) = data.session else {
            return BrowserDecision::NotVisible;
        };
        if confirming_logout && session.usable_for(utc, true) {
            return BrowserDecision::Live(session, self);
        }
        if terminated || !session.unexpired(utc) {
            return BrowserDecision::Revoked;
        }
        match self.decide(now, &data.proof, Some(session.auth_epoch)) {
            Decision::Live => BrowserDecision::Live(session, self),
            Decision::Revoked => BrowserDecision::Revoked,
            Decision::NeedAuthority => BrowserDecision::NeedAuthority,
        }
    }
}

#[async_trait::async_trait]
pub trait ReplicaSource: Send + Sync {
    async fn snapshot(&self, challenge: Uuid, subject: Uuid) -> Option<Snapshot>;
    #[cfg(test)]
    async fn browser_snapshot(
        &self,
        _challenge: Uuid,
        _digest: [u8; 32],
    ) -> Option<BrowserSnapshot> {
        None
    }
    #[cfg(not(test))]
    async fn browser_snapshot(&self, challenge: Uuid, digest: [u8; 32]) -> Option<BrowserSnapshot>;
}

pub struct ReplicaAdmission {
    pub(super) clock: Arc<dyn Fn() -> Option<Duration> + Send + Sync>,
    pub(super) proof: RwLock<Option<Proof>>,
    pub(super) source: Arc<dyn ReplicaSource>,
}

impl ReplicaAdmission {
    fn current_proof(&self) -> Option<Proof> {
        *self
            .proof
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) async fn decide(
        &self,
        subject: Uuid,
        claim: Option<u64>,
    ) -> (Decision, Option<Proof>) {
        let Some(proof) = self.current_proof() else {
            return (Decision::NeedAuthority, None);
        };
        if !(self.clock)().is_some_and(|now| proof.is_fresh(now)) {
            return (Decision::NeedAuthority, None);
        }
        let result = tokio::time::timeout(
            SNAPSHOT_BUDGET,
            self.source.snapshot(proof.challenge, subject),
        )
        .await;
        if let (Ok(Some(snapshot)), Some(now)) = (result, (self.clock)()) {
            let decision = proof.decide(now, &snapshot, claim);
            let used = (decision == Decision::Live).then_some(proof);
            return (decision, used);
        }
        (Decision::NeedAuthority, None)
    }

    pub(super) async fn lookup_browser(
        &self,
        digest: [u8; 32],
        confirming_logout: bool,
    ) -> BrowserDecision {
        let Some(proof) = self.current_proof() else {
            return BrowserDecision::NeedAuthority;
        };
        if !(self.clock)().is_some_and(|now| proof.is_fresh(now)) {
            return BrowserDecision::NeedAuthority;
        }
        let snapshot = tokio::time::timeout(
            SNAPSHOT_BUDGET,
            self.source.browser_snapshot(proof.challenge, digest),
        )
        .await;
        match (snapshot, (self.clock)()) {
            (Ok(Some(snapshot)), Some(now)) => {
                proof.decide_browser(now, Utc::now(), snapshot, confirming_logout)
            }
            _ => BrowserDecision::NeedAuthority,
        }
    }

    pub(super) fn proof_still_valid(&self, proof: Proof) -> bool {
        (self.clock)().is_some_and(|now| proof.is_fresh(now))
            && self
                .current_proof()
                .is_some_and(|current| current.generation == proof.generation)
    }

    pub(super) fn proof_age(&self) -> Option<Duration> {
        (self.clock)()?.checked_sub(self.current_proof()?.started)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BrowserDecision, BrowserSession, BrowserSnapshot, Decision, Proof, ReplicaAdmission,
        ReplicaSource, Snapshot,
    };
    use chrono::{DateTime, TimeDelta};
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        Arc, RwLock,
    };
    use std::time::Duration;
    use uuid::Uuid;

    fn fixture(epoch: Option<u64>) -> (Proof, Snapshot) {
        let proof = Proof {
            challenge: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            started: Duration::from_secs(10),
        };
        let snapshot = Snapshot {
            ready_generation: Some(proof.generation),
            applied_challenge: Some(proof.challenge),
            epoch,
        };
        (proof, snapshot)
    }

    struct SnapshotSource(Snapshot);

    #[async_trait::async_trait]
    impl ReplicaSource for SnapshotSource {
        async fn snapshot(&self, _challenge: Uuid, _subject: Uuid) -> Option<Snapshot> {
            Some(self.0)
        }
    }

    #[test]
    fn browser_snapshot_needs_matching_checkpoint_and_epoch_before_using_session_state() {
        let (proof, snapshot) = fixture(Some(7));
        let now = DateTime::from_timestamp(1_800_000_000, 0).expect("fixture time");
        let browser = |proof, idle_expires_at, terminated| BrowserSnapshot {
            proof,
            session: Some((
                BrowserSession {
                    issuer: "https://iam.example.invalid".into(),
                    user_id: Uuid::new_v4(),
                    auth_epoch: 7,
                    public_jwk: String::new(),
                    expires_at: now + TimeDelta::hours(12),
                    idle_expires_at,
                    step_up_verified_at: Some(now),
                },
                terminated,
            )),
        };
        let idle = now + TimeDelta::minutes(30);
        let decide = |snapshot| proof.decide_browser(Duration::from_secs(12), now, snapshot, false);

        assert!(matches!(
            decide(browser(snapshot, idle, false)),
            BrowserDecision::Live(..)
        ));
        assert!(matches!(
            decide(browser(snapshot, now, false)),
            BrowserDecision::Revoked
        ));
        assert!(matches!(
            decide(browser(snapshot, idle, true)),
            BrowserDecision::Revoked
        ));
        let advanced = Snapshot {
            epoch: Some(8),
            ..snapshot
        };
        assert!(matches!(
            decide(browser(advanced, idle, false)),
            BrowserDecision::Revoked
        ));
        assert!(matches!(
            proof.decide_browser(
                Duration::from_secs(12),
                now,
                browser(advanced, now, true),
                true
            ),
            BrowserDecision::Live(..)
        ));
        let wrong_checkpoint = Snapshot {
            applied_challenge: None,
            ..snapshot
        };
        assert!(matches!(
            decide(browser(wrong_checkpoint, idle, true)),
            BrowserDecision::NeedAuthority
        ));
        let missing_epoch = Snapshot {
            epoch: None,
            ..snapshot
        };
        assert!(matches!(
            decide(browser(missing_epoch, idle, false)),
            BrowserDecision::NeedAuthority
        ));
        assert!(matches!(
            decide(BrowserSnapshot {
                proof: snapshot,
                session: None
            }),
            BrowserDecision::NotVisible
        ));
    }

    #[tokio::test]
    async fn final_proof_check_accepts_renewal_but_rejects_expiry_and_changed_generation() {
        let (proof, snapshot) = fixture(Some(0));
        let clock = Arc::new(AtomicU64::new(12_999));
        let admission = ReplicaAdmission {
            clock: Arc::new({
                let clock = clock.clone();
                move || Some(Duration::from_millis(clock.load(Ordering::SeqCst)))
            }),
            proof: RwLock::new(Some(proof)),
            source: Arc::new(SnapshotSource(snapshot)),
        };
        let (decision, consumed) = admission.decide(Uuid::new_v4(), None).await;
        assert_eq!(decision, Decision::Live);
        let consumed = consumed.expect("matching snapshot returns a proof");
        let renewed = Proof {
            challenge: Uuid::new_v4(),
            ..proof
        };
        *admission.proof.write().expect("update proof") = Some(renewed);
        assert!(admission.proof_still_valid(consumed));
        clock.store(13_000, Ordering::SeqCst);
        assert!(!admission.proof_still_valid(consumed));
        clock.store(12_999, Ordering::SeqCst);
        *admission.proof.write().expect("replace generation") = Some(Proof {
            generation: Uuid::new_v4(),
            ..renewed
        });
        assert!(!admission.proof_still_valid(consumed));
    }

    #[test]
    fn replica_decides_only_inside_the_strict_proof_age() {
        let (proof, snapshot) = fixture(Some(4));
        assert_eq!(
            proof.decide(proof.started + Duration::from_secs(3), &snapshot, Some(4)),
            Decision::NeedAuthority
        );
        assert_eq!(
            proof.decide(Duration::from_millis(9_999), &snapshot, Some(4)),
            Decision::NeedAuthority,
            "a regressed clock cannot renew proof"
        );
        assert_eq!(
            proof.decide(
                proof.started + Duration::from_millis(2_999),
                &snapshot,
                Some(4),
            ),
            Decision::Live,
            "a verified replica inside the proof window decides without IAM"
        );
    }

    #[test]
    fn replica_requires_the_same_ready_generation_and_applied_challenge() {
        let (proof, snapshot) = fixture(Some(4));
        for untrusted in [
            Snapshot {
                ready_generation: None,
                ..snapshot
            },
            Snapshot {
                ready_generation: Some(Uuid::new_v4()),
                ..snapshot
            },
            Snapshot {
                applied_challenge: None,
                ..snapshot
            },
            Snapshot {
                applied_challenge: Some(Uuid::new_v4()),
                ..snapshot
            },
        ] {
            assert_eq!(
                proof.decide(proof.started, &untrusted, Some(4)),
                Decision::NeedAuthority
            );
        }
    }

    #[test]
    fn replica_compares_each_claim_to_an_existing_account_epoch() {
        let (proof, snapshot) = fixture(Some(4));
        assert_eq!(
            proof.decide(proof.started, &snapshot, Some(5)),
            Decision::NeedAuthority
        );
        assert_eq!(
            proof.decide(proof.started, &snapshot, Some(3)),
            Decision::Revoked
        );
        assert_eq!(
            proof.decide(proof.started, &snapshot, None),
            Decision::Revoked
        );
        for epoch in [None, Some(0)] {
            let snapshot = Snapshot { epoch, ..snapshot };
            let expected = if epoch.is_some() {
                Decision::Live
            } else {
                Decision::NeedAuthority
            };
            assert_eq!(proof.decide(proof.started, &snapshot, None), expected);
        }
    }
}
