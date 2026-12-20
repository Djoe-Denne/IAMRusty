//! Synthetic writer and proof decisions. No transport, cookie or production issuer.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine as _};
use hmac::{Hmac, Mac as _};
use oodhive_crypto_qualification::paired::{Pins, Purpose, Suite};
use serde_json::json;
use sha2::Sha512;
use sha3::{Digest as _, Sha3_512};
use zeroize::Zeroizing;

pub type Checked<T> = Result<T, &'static str>;
pub type Index = [u8; 64];
type Stamp = Hmac<Sha512>;

#[derive(Clone)]
pub struct Snapshot {
    pub index: Index,
    pub binding: [u8; 32],
    pub id: [u8; 16],
    pub epoch: u64,
    pub policy: u64,
    pub lookup_version: u32,
    pub scope: &'static str,
    pub profile: &'static str,
    pub issued: u64,
    pub expires: u64,
}

impl Snapshot {
    pub fn new(index: Index, profile: &'static str, ordinal: u64) -> Checked<Self> {
        let mut binding = [0; 32];
        let mut id = [0; 16];
        getrandom::fill(&mut binding).map_err(|_| "fixture binding")?;
        getrandom::fill(&mut id).map_err(|_| "fixture identity")?;
        let issued = 1_800_000_000 + ordinal;
        Ok(Self {
            index,
            binding,
            id,
            epoch: 5,
            policy: 3,
            lookup_version: 1,
            scope: "fixture:read",
            profile,
            issued,
            expires: issued + 300,
        })
    }

    pub fn bytes(&self) -> Checked<Vec<u8>> {
        // The lab uses a closed, deterministic JSON vocabulary. The verifier
        // reconstructs these bytes from independent expected state.
        let value = json!({
            "iss": "https://issuer.example.invalid/laboratory",
            "aud": "https://reader.example.invalid", "sub": "synthetic-account",
            "purpose": "disposable-session-admission-v1", "profile": self.profile,
            "jti": B64.encode(self.id), "binding": B64.encode(self.binding),
            "lookup": B64.encode(self.index), "lookup_version": self.lookup_version,
            "account_epoch": self.epoch, "policy_epoch": self.policy, "scope": self.scope,
            "iat": self.issued, "exp": self.expires,
        });
        serde_json::to_vec(&value).map_err(|_| "fixture serialization")
    }
}

#[derive(Clone, Copy)]
pub struct Current {
    pub committed: bool,
    pub factor_complete: bool,
    pub proof_confirmed: bool,
    pub allowed: bool,
    pub writer_live: bool,
    pub key_active: bool,
    pub profile_active: bool,
    pub now: u64,
    pub fresh_before: u64,
    pub account_epoch: u64,
    pub policy_epoch: u64,
}

impl Current {
    pub fn live(record: &Snapshot) -> Self {
        Self {
            committed: true,
            factor_complete: true,
            proof_confirmed: true,
            allowed: true,
            writer_live: true,
            key_active: true,
            profile_active: true,
            now: record.issued + 1,
            fresh_before: record.issued + 5,
            account_epoch: record.epoch,
            policy_epoch: record.policy,
        }
    }

    pub fn require(self, value: &Snapshot) -> Checked<()> {
        if self.committed
            && self.factor_complete
            && self.proof_confirmed
            && self.allowed
            && self.writer_live
            && self.key_active
            && self.profile_active
            && self.now >= value.issued
            && self.now < value.expires
            && self.now < self.fresh_before
            && self.account_epoch == value.epoch
            && self.policy_epoch == value.policy
        {
            Ok(())
        } else {
            Err("no live admission")
        }
    }

    pub fn controls(self, value: &Snapshot) -> Checked<()> {
        self.require(value)?;
        for unavailable in [
            Self {
                committed: false,
                ..self
            },
            Self {
                factor_complete: false,
                ..self
            },
            Self {
                proof_confirmed: false,
                ..self
            },
            Self {
                allowed: false,
                ..self
            },
            Self {
                writer_live: false,
                ..self
            },
            Self {
                key_active: false,
                ..self
            },
            Self {
                profile_active: false,
                ..self
            },
            Self {
                account_epoch: value.epoch + 1,
                ..self
            },
            Self {
                policy_epoch: value.policy + 1,
                ..self
            },
            Self {
                now: self.fresh_before,
                ..self
            },
            Self {
                now: value.expires,
                fresh_before: value.expires + 1,
                ..self
            },
            Self {
                now: value.issued - 1,
                ..self
            },
        ] {
            if unavailable.require(value).is_ok() {
                return Err("live-state decision failed");
            }
        }
        Ok(())
    }
}

/// This key is verifier-owned and independent of both signing keys, the
/// lookup authority and the untrusted cache. Cache data has no write access.
pub struct CacheKey(Zeroizing<Index>);

pub struct Entry {
    until: u64,
    tag: [u8; 64],
}

impl CacheKey {
    pub fn new() -> Checked<Self> {
        let mut bytes = Zeroizing::new([0; 64]);
        getrandom::fill(&mut *bytes).map_err(|_| "cache randomness")?;
        Ok(Self(bytes))
    }

    fn stamp(&self, content: &[u8], cms: &[u8], until: u64) -> Checked<Stamp> {
        let mut stamp = Stamp::new_from_slice(self.0.as_slice()).map_err(|_| "cache key")?;
        stamp.update(b"oodhive:lab:verified-cms:v1\0");
        stamp.update(&Sha3_512::digest(content));
        stamp.update(&Sha3_512::digest(cms));
        stamp.update(&until.to_be_bytes());
        Ok(stamp)
    }

    pub fn verify_or_fill<P: Suite>(
        &self,
        pins: &Pins<P>,
        value: &Snapshot,
        state: Current,
        cms: &[u8],
        entry: Option<&Entry>,
    ) -> Checked<Option<Entry>> {
        state.require(value)?;
        if cms.is_empty() || cms.len() > 56_000 {
            return Err("authorization length");
        }
        let content = pins.content(Purpose::Session, value.policy, &value.bytes()?)?;
        if let Some(hit) = entry {
            if hit.until <= state.now || hit.until > value.expires {
                return Err("cache expired");
            }
            self.stamp(&content, cms, hit.until)?
                .verify_slice(&hit.tag)
                .map_err(|_| "invalid cached result")?;
            return Ok(None);
        }
        pins.verify(&content, cms)?;
        let until = value.expires.min(state.fresh_before).min(state.now + 4);
        let tag = self
            .stamp(&content, cms, until)?
            .finalize()
            .into_bytes()
            .into();
        Ok(Some(Entry { until, tag }))
    }
}

#[cfg(test)]
mod tests {
    use super::{CacheKey, Current, Snapshot};
    use oodhive_crypto_qualification::paired::{Pair, Purpose};
    use slh_dsa::Sha2_256f;

    #[test]
    fn cache_does_not_replace_current_authority_or_validate_partial_work() {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(check_cache)
            .unwrap()
            .join()
            .unwrap();
    }

    fn check_cache() {
        let value = Snapshot::new([1; 64], "fixture", 0).unwrap();
        let state = Current::live(&value);
        state.controls(&value).unwrap();
        let pair = Pair::<Sha2_256f>::generate().unwrap();
        let pins = pair.pins();
        let content = pins
            .content(Purpose::Session, value.policy, &value.bytes().unwrap())
            .unwrap();
        let signed = pair.sign(&content).unwrap();
        let owner = CacheKey::new().unwrap();
        assert!(owner
            .verify_or_fill(pins, &value, state, b"partial", None)
            .is_err());
        let mut entry = owner
            .verify_or_fill(pins, &value, state, &signed, None)
            .unwrap()
            .unwrap();
        let check = |state| owner.verify_or_fill(pins, &value, state, &signed, Some(&entry));
        assert!(matches!(check(state), Ok(None)));
        assert!(check(Current {
            profile_active: false,
            ..state
        })
        .is_err());
        assert!(check(Current {
            proof_confirmed: false,
            ..state
        })
        .is_err());
        assert!(check(Current {
            writer_live: false,
            ..state
        })
        .is_err());
        assert!(check(Current {
            now: entry.until,
            fresh_before: entry.until + 1,
            ..state
        })
        .is_err());
        let changed = Snapshot {
            scope: "fixture:other",
            ..value.clone()
        };
        assert!(owner
            .verify_or_fill(pins, &changed, state, &signed, Some(&entry))
            .is_err());
        assert!(owner
            .verify_or_fill(pins, &value, state, b"other", Some(&entry))
            .is_err());
        assert!(CacheKey::new()
            .unwrap()
            .verify_or_fill(pins, &value, state, &signed, Some(&entry))
            .is_err());
        entry.tag[0] ^= 1;
        assert!(owner
            .verify_or_fill(pins, &value, state, &signed, Some(&entry))
            .is_err());
    }
}
