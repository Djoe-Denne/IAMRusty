//! A test owner selects the only eligible verification keys. Untrusted CMS
//! bytes and cache entries cannot select an authority or extend overlap.
use super::admission::{Checked, Current, Snapshot};
use oodhive_crypto_qualification::paired::{Pair, Purpose, Suite};

struct Deployment<P: Suite> {
    epoch: u64,
    keys: Pair<P>,
    previous: Option<(u64, Pair<P>, u64)>,
    enabled: bool,
}

impl<P: Suite> Deployment<P> {
    fn advance(&mut self, next: u64, now: u64, until: Option<u64>) -> Checked<()> {
        if next != self.epoch.checked_add(1).ok_or("epoch exhausted")?
            || until.is_some_and(|end| !self.enabled || end <= now || end - now > 60)
        {
            return Err("unapproved activation");
        }
        let old = std::mem::replace(&mut self.keys, Pair::generate()?);
        self.previous = until.map(|end| (self.epoch, old, end));
        self.epoch = next;
        self.enabled = true;
        Ok(())
    }

    fn retire(&mut self) {
        self.previous = None;
        self.enabled = false;
    }

    fn prepare(&self, value: &Snapshot, ready: [bool; 2]) -> Checked<Vec<u8>> {
        if !self.enabled || value.policy != self.epoch || ready != [true, true] {
            return Err("issuance unavailable");
        }
        let content = self
            .keys
            .pins()
            .content(Purpose::Session, self.epoch, &value.bytes()?)?;
        self.keys.sign(&content)
    }

    fn admit(&self, value: &Snapshot, state: Current, signed: &[u8]) -> Checked<()> {
        if !self.enabled {
            return Err("retired");
        }
        let keys = if value.policy == self.epoch {
            &self.keys
        } else {
            let (generation, prior, end) = self.previous.as_ref().ok_or("not in overlap")?;
            if value.policy != *generation || state.now >= *end {
                return Err("expired overlap");
            }
            prior
        };
        state.require(value)?;
        let pins = keys.pins();
        let content = pins.content(Purpose::Session, value.policy, &value.bytes()?)?;
        pins.verify(&content, signed)
    }
}

#[test]
fn progressive_activation_emergency_change_and_retirement_require_fresh_signatures() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(check_cutover)
        .unwrap()
        .join()
        .unwrap();
}

fn check_cutover() {
    let original = Snapshot::new([1; 64], "lab-cms-all-v1", 0).unwrap();
    let live = Current::live(&original);
    let mut deployment = Deployment {
        epoch: original.policy,
        keys: Pair::<slh_dsa::Sha2_256f>::generate().unwrap(),
        previous: None,
        enabled: true,
    };
    for availability in [[true, false], [false, true], [false, false]] {
        assert!(deployment.prepare(&original, availability).is_err());
    }
    let before = deployment.prepare(&original, [true; 2]).unwrap();
    deployment.admit(&original, live, &before).unwrap();
    let uncommitted = Current {
        committed: false,
        ..live
    };
    assert!(deployment.admit(&original, uncommitted, &before).is_err());
    assert!(deployment
        .advance(4, live.now, Some(live.now + 61))
        .is_err());
    let cutoff = live.now + 2;
    deployment.advance(4, live.now, Some(cutoff)).unwrap();
    deployment.admit(&original, live, &before).unwrap();
    assert!(deployment.prepare(&original, [true; 2]).is_err());
    assert!(deployment
        .admit(
            &original,
            Current {
                now: cutoff,
                ..live
            },
            &before
        )
        .is_err());
    let next = Snapshot {
        policy: 4,
        ..original.clone()
    };
    let replacement = deployment.prepare(&next, [true; 2]).unwrap();
    deployment
        .admit(&next, Current::live(&next), &replacement)
        .unwrap();
    assert!(deployment
        .admit(&next, Current::live(&next), &before)
        .is_err());
    deployment.advance(5, live.now, None).unwrap();
    assert!(deployment
        .admit(&next, Current::live(&next), &replacement)
        .is_err());
    let current = Snapshot {
        policy: 5,
        ..original
    };
    let fresh = deployment.prepare(&current, [true; 2]).unwrap();
    deployment
        .admit(&current, Current::live(&current), &fresh)
        .unwrap();
    deployment.retire();
    assert!(deployment
        .admit(&current, Current::live(&current), &fresh)
        .is_err());
    assert!(deployment.prepare(&current, [true; 2]).is_err());
    assert!(deployment.advance(4, live.now, None).is_err());
    assert!(deployment.advance(6, live.now, Some(cutoff)).is_err());
    deployment.advance(6, live.now, None).unwrap();
    assert!(deployment
        .admit(&current, Current::live(&current), &fresh)
        .is_err());
}
