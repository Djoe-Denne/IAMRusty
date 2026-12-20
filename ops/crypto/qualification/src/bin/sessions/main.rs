//! Local timing model with synthetic live-state observations and no network API.
mod admission;
mod jws;
#[cfg(test)]
mod rotation;

use admission::{CacheKey, Checked, Current, Index, Snapshot};
use jws::Comparator;
use oodhive_crypto_qualification::{
    paired::{Pair, Purpose, Suite},
    report,
};
use serde_json::{json, Value};
use slh_dsa::{Sha2_256f, Sha2_256s, Shake256f, Shake256s};
use std::{io::Read, time::Instant};

fn timed<T>(values: &mut Vec<u128>, operation: impl FnOnce() -> Checked<T>) -> Checked<T> {
    let start = Instant::now();
    let result = operation()?;
    values.push(start.elapsed().as_nanos());
    Ok(result)
}

fn full<P: Suite>(
    pair: &Pair<P>,
    expected: &Snapshot,
    current: Current,
    signed: &[u8],
) -> Checked<()> {
    current.require(expected)?;
    let data = pair
        .pins()
        .content(Purpose::Session, expected.policy, &expected.bytes()?)?;
    pair.pins().verify(&data, signed)
}

fn controls<P: Suite>(
    pair: &Pair<P>,
    key: &CacheKey,
    record: &Snapshot,
    signed: &[u8],
    entry: &admission::Entry,
) -> Checked<()> {
    let state = Current::live(record);
    state.controls(record)?;
    let mut other = record.clone();
    other.binding[0] ^= 1;
    let mut renewed = record.clone();
    renewed.index[0] ^= 1;
    for changed in [
        other,
        renewed,
        Snapshot {
            scope: "fixture:other",
            ..record.clone()
        },
        Snapshot {
            lookup_version: 2,
            ..record.clone()
        },
    ] {
        if full(pair, &changed, state, signed).is_ok()
            || key
                .verify_or_fill(pair.pins(), &changed, state, signed, Some(entry))
                .is_ok()
        {
            return Err("binding control");
        }
    }
    for refused in [
        Current {
            allowed: false,
            ..state
        },
        Current {
            writer_live: false,
            ..state
        },
        Current {
            key_active: false,
            ..state
        },
        Current {
            profile_active: false,
            ..state
        },
        Current {
            policy_epoch: record.policy + 1,
            ..state
        },
    ] {
        if key
            .verify_or_fill(pair.pins(), record, refused, signed, Some(entry))
            .is_ok()
        {
            return Err("cached live-state control");
        }
    }
    Ok(())
}

fn both<P: Suite>(records: &[Snapshot]) -> Checked<Value> {
    let (mut issue, mut admit, mut fill, mut read, mut miss) =
        (vec![], vec![], vec![], vec![], vec![]);
    let pair = Pair::<P>::generate()?;
    let cache = CacheKey::new()?;
    let pins = pair.pins();
    let mut length = 0;
    for record in records {
        let state = Current::live(record);
        let signed = timed(&mut issue, || {
            let content = pins.content(Purpose::Session, record.policy, &record.bytes()?)?;
            pair.sign(&content)
        })?;
        length = signed.len();
        timed(&mut admit, || full(&pair, record, state, &signed))?;
        let entry = timed(&mut fill, || {
            cache.verify_or_fill(pins, record, state, &signed, None)
        })?
        .ok_or("missing cache entry")?;
        let result = timed(&mut read, || {
            cache.verify_or_fill(pins, record, state, &signed, Some(&entry))
        })?;
        if result.is_some() {
            return Err("cache hit was not observed");
        }
        // A missing cache may require both checks again, never just one.
        timed(&mut miss, || full(&pair, record, state, &signed))?;
        controls(&pair, &cache, record, &signed, &entry)?;
    }
    Ok(json!({
        "issue_ns":issue, "admit_ns":admit, "cache_fill_ns":fill, "cache_read_ns":read,
        "cache_miss_ns":miss, "cms_bytes":length,
    }))
}

fn opaque(records: &[Snapshot]) -> Checked<Value> {
    let (mut issue, mut admit) = (vec![], vec![]);
    let mut size = 0;
    for value in records {
        let state = Current::live(value);
        let stored = timed(&mut issue, || value.bytes())?;
        size = stored.len();
        timed(&mut admit, || {
            state.require(value)?;
            if stored != value.bytes()? {
                return Err("independent state mismatch");
            }
            Ok(())
        })?;
        state.controls(value)?;
    }
    Ok(json!({"issue_ns":issue, "admit_ns":admit, "payload_bytes":size}))
}

fn distributed(records: &[Snapshot]) -> Checked<Value> {
    let (mut issue, mut admit) = (vec![], vec![]);
    let issuer = Comparator::new()?;
    let mut size = 0;
    for value in records {
        let state = Current::live(value);
        let artifact = timed(&mut issue, || issuer.issue(value))?;
        size = size.max(artifact.len());
        timed(&mut admit, || issuer.verify(value, state, &artifact))?;
        state.controls(value)?;
        let other = Snapshot {
            scope: "fixture:other",
            ..value.clone()
        };
        if issuer.verify(&other, state, &artifact).is_ok() {
            return Err("distributed scope control");
        }
    }
    Ok(json!({
        "issue_ns":issue, "admit_ns":admit, "jwt_bytes":size,
        "jwks_bytes":issuer.jwks_bytes, "signature_chars":6170,
    }))
}

fn run() -> Checked<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [reference, mode] = args.as_slice() else {
        return Err("fixture width and mode required");
    };
    let (width, chars) = match reference.as_str() {
        "32" => (32, 43),
        "64" => (64, 86),
        _ => return Err("reference width"),
    };
    let profile = match mode.as_str() {
        "opaque" => "lab-opaque-v1",
        "ML-DSA-87" => "lab-jws-v1",
        "SLH-DSA-SHA2-256s" | "SLH-DSA-SHA2-256f" | "SLH-DSA-SHAKE-256s" | "SLH-DSA-SHAKE-256f" => {
            "lab-cms-all-v1"
        }
        _ => return Err("mode"),
    };
    let mut records: Vec<Snapshot> = Vec::new();
    for i in 0..11 {
        let mut index: Index = [0; 64];
        std::io::stdin()
            .read_exact(&mut index)
            .map_err(|_| "missing disposable index")?;
        if index == [0; 64] || records.iter().any(|r| r.index == index) {
            return Err("invalid lookup control");
        }
        records.push(Snapshot::new(index, profile, i)?);
    }
    let mut data = match mode.as_str() {
        "opaque" => opaque(&records),
        "ML-DSA-87" => distributed(&records),
        "SLH-DSA-SHA2-256s" => both::<Sha2_256s>(&records),
        "SLH-DSA-SHA2-256f" => both::<Sha2_256f>(&records),
        "SLH-DSA-SHAKE-256s" => both::<Shake256s>(&records),
        "SLH-DSA-SHAKE-256f" => both::<Shake256f>(&records),
        _ => return Err("unsupported"),
    }?;
    data["mode"] = json!(mode);
    data["reference_bytes"] = json!(width);
    data["reference_chars"] = json!(chars);
    data["lookup_bytes"] = json!(64);
    data["confirmed"] = json!(records.len());
    data["negative_controls"] = json!(true);
    report(&data)
}

fn main() -> Checked<()> {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(run)
        .map_err(|_| "start")?
        .join()
        .map_err(|_| "join")?
}
