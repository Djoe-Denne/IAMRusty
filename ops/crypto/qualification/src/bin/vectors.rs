//! Public NIST signature verification vectors only. No signing material.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ml_dsa::{KeyInit as _, MlDsa87};
use serde_json::{json, Value};
use slh_dsa::{ParameterSet, Sha2_256f, Sha2_256s, Shake256f, Shake256s};
use std::{collections::BTreeMap, io::Read};

struct Example {
    key: Vec<u8>,
    message: Vec<u8>,
    context: Vec<u8>,
    signature: Vec<u8>,
}

impl Example {
    fn read(value: &Value) -> Result<Self, &'static str> {
        let field = |key: &str, max| {
            let bytes = STANDARD
                .decode(value[key].as_str().ok_or("missing field")?)
                .map_err(|_| "public encoding")?;
            if bytes.len() > max {
                return Err("public example size");
            }
            Ok(bytes)
        };
        Ok(Self {
            key: field("pk", 2592)?,
            message: field("message", 8192)?,
            context: field("context", 255)?,
            signature: field("signature", 49857)?,
        })
    }

    fn ml(&self) -> bool {
        let Ok(key) = ml_dsa::VerifyingKey::<MlDsa87>::new_from_slice(&self.key) else {
            return false;
        };
        let Ok(proof) = ml_dsa::Signature::<MlDsa87>::try_from(self.signature.as_slice()) else {
            return false;
        };
        key.verify_with_context(&self.message, &self.context, &proof)
    }

    fn slh<P: ParameterSet>(&self) -> bool {
        let Ok(key) = slh_dsa::VerifyingKey::<P>::try_from(self.key.as_slice()) else {
            return false;
        };
        let Ok(proof) = slh_dsa::Signature::<P>::try_from(self.signature.as_slice()) else {
            return false;
        };
        key.try_verify_with_context(&self.message, &self.context, &proof)
            .is_ok()
    }
}

fn run() -> Result<(), &'static str> {
    let mut bytes = vec![];
    std::io::stdin()
        .take(6_000_001)
        .read_to_end(&mut bytes)
        .map_err(|_| "read")?;
    let examples: Vec<Value> = serde_json::from_slice(&bytes).map_err(|_| "public examples")?;
    if bytes.len() > 6_000_000 || examples.len() != 71 {
        return Err("unexpected public example count");
    }
    let mut groups = BTreeMap::new();
    for row in &examples {
        let name = row["algorithm"].as_str().ok_or("profile")?;
        let case = Example::read(row)?;
        let actual = match name {
            "ML-DSA-87" => case.ml(),
            "SLH-DSA-SHA2-256s" => case.slh::<Sha2_256s>(),
            "SLH-DSA-SHA2-256f" => case.slh::<Sha2_256f>(),
            "SLH-DSA-SHAKE-256s" => case.slh::<Shake256s>(),
            "SLH-DSA-SHAKE-256f" => case.slh::<Shake256f>(),
            _ => return Err("unsupported profile"),
        };
        if row["expected"].as_bool() != Some(actual) {
            return Err("NIST result mismatch");
        }
        groups.entry(name).or_insert([0usize; 2])[usize::from(actual)] += 1;
    }
    if groups.len() != 5
        || groups.iter().any(|(name, counts)| {
            *counts
                != if *name == "ML-DSA-87" {
                    [12, 3]
                } else {
                    [12, 2]
                }
        })
    {
        return Err("incomplete public controls");
    }
    let confirmed: usize = groups.values().map(|n| n[1]).sum();
    let rejected: usize = groups.values().map(|n| n[0]).sum();
    oodhive_crypto_qualification::report(
        &json!({"groups": groups.len(), "confirmed":confirmed, "rejected":rejected}),
    )
}

fn main() -> Result<(), &'static str> {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(run)
        .map_err(|_| "start")?
        .join()
        .map_err(|_| "join")?
}
