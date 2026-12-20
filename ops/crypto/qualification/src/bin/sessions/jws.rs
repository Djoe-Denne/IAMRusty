//! RFC 9964 single-signature size and processing comparator. No platform
//! issuer, endpoint or key registry accepts this laboratory type.
use super::admission::{Checked, Current, Snapshot};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine as _};
use ml_dsa::{Generate, KeyInit, MlDsa87, Signature, SigningKey, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use signature::{Keypair, SignatureEncoding as _, Signer as _, Verifier as _};

pub struct Comparator {
    key: SigningKey<MlDsa87>,
    public: VerifyingKey<MlDsa87>,
    header: String,
    pub jwks_bytes: usize,
}

impl Comparator {
    pub fn new() -> Checked<Self> {
        let key = SigningKey::<MlDsa87>::generate();
        let raw = key.verifying_key().encode();
        let encoded = B64.encode(raw.as_slice());
        let bare = format!(r#"{{"alg":"ML-DSA-87","kty":"AKP","pub":"{encoded}"}}"#);
        let kid = B64.encode(Sha256::digest(bare.as_bytes()));
        let header = B64.encode(format!(
            r#"{{"alg":"ML-DSA-87","kid":"{kid}","typ":"oodhive-lab+jwt"}}"#
        ));
        let jwks = serde_json::to_vec(&json!({"keys":[{
            "kty":"AKP","alg":"ML-DSA-87","pub":encoded,
            "kid":kid,"use":"sig"
        }]}))
        .map_err(|_| "JWKS encoding")?;
        let public = Self::import(&jwks, &kid)?;
        Ok(Self {
            key,
            public,
            header,
            jwks_bytes: jwks.len(),
        })
    }

    fn import(jwks: &[u8], kid: &str) -> Checked<VerifyingKey<MlDsa87>> {
        if jwks.len() > 1_048_576 {
            return Err("JWKS budget");
        }
        let doc: Value = serde_json::from_slice(jwks).map_err(|_| "JWKS")?;
        let keys = doc["keys"].as_array().ok_or("keys")?;
        let [key] = keys.as_slice() else {
            return Err("ambiguous test issuer");
        };
        if key.as_object().map(serde_json::Map::len) != Some(5)
            || key["kty"] != "AKP"
            || key["alg"] != "ML-DSA-87"
            || key["kid"] != kid
            || kid.len() != 43
            || key["use"] != "sig"
        {
            return Err("unexpected public key profile");
        }
        let encoded = key["pub"].as_str().ok_or("public key")?;
        let bare = format!(r#"{{"alg":"ML-DSA-87","kty":"AKP","pub":"{encoded}"}}"#);
        if B64.encode(Sha256::digest(bare.as_bytes())) != kid {
            return Err("unexpected thumbprint");
        }
        let bytes = B64.decode(encoded).map_err(|_| "AKP")?;
        if bytes.len() != 2592 {
            return Err("public key length");
        }
        VerifyingKey::new_from_slice(&bytes).map_err(|_| "public key")
    }

    fn input(&self, claims: &Snapshot) -> Checked<String> {
        Ok(format!("{}.{}", self.header, B64.encode(claims.bytes()?)))
    }

    pub fn issue(&self, claims: &Snapshot) -> Checked<String> {
        let input = self.input(claims)?;
        let signature: Signature<MlDsa87> = self
            .key
            .try_sign(input.as_bytes())
            .map_err(|_| "JWS signing")?;
        let bytes = signature.to_bytes();
        if bytes.len() != 4627 {
            return Err("JWS signature length");
        }
        Ok(format!("{input}.{}", B64.encode(bytes.as_slice())))
    }

    pub fn verify(&self, claims: &Snapshot, state: Current, wire: &str) -> Checked<()> {
        state.require(claims)?;
        if wire.len() > 8192 || !wire.is_ascii() {
            return Err("local test budget");
        }
        let (input, encoded) = wire.rsplit_once('.').ok_or("compact form")?;
        if encoded.len() != 6170 || input != self.input(claims)? {
            return Err("unexpected signed input");
        }
        let bytes = B64.decode(encoded).map_err(|_| "wire encoding")?;
        let proof = Signature::try_from(bytes.as_slice()).map_err(|_| "signature encoding")?;
        self.public
            .verify(input.as_bytes(), &proof)
            .map_err(|_| "JWS verification")
    }
}

#[cfg(test)]
mod tests {
    use super::{Comparator, Current, Snapshot};

    #[test]
    fn single_signature_does_not_replace_an_authority_or_browser_proof() {
        let claims = Snapshot::new([2; 64], "lab-jws", 0).unwrap();
        let state = Current::live(&claims);
        let issuer = Comparator::new().unwrap();
        let signed = issuer.issue(&claims).unwrap();
        issuer.verify(&claims, state, &signed).unwrap();
        assert!(issuer
            .verify(
                &claims,
                Current {
                    proof_confirmed: false,
                    ..state
                },
                &signed
            )
            .is_err());
        assert!(issuer
            .verify(
                &claims,
                Current {
                    key_active: false,
                    ..state
                },
                &signed
            )
            .is_err());
        assert!(Comparator::new()
            .unwrap()
            .verify(&claims, state, &signed)
            .is_err());
        assert!(Comparator::import(br#"{"keys":[]}"#, "missing").is_err());
    }
}
