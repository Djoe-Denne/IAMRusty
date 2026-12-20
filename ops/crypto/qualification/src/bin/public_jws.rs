//! Verify a public RFC 9964 fixture, then emit the public SPKI for the
//! independent verifier. The CLI has no signing or token-issuance entry point.
use ml_dsa::{KeyInit as _, MlDsa87, Signature, Verifier as _, VerifyingKey};
use pkcs8::EncodePublicKey as _;
use std::io::{Read as _, Write as _};

fn main() -> Result<(), &'static str> {
    let mut bytes = vec![];
    std::io::stdin()
        .take(7391)
        .read_to_end(&mut bytes)
        .map_err(|_| "public input")?;
    if bytes.len() != 2592 + 171 + 4627 {
        return Err("public example length");
    }
    let (public, rest) = bytes.split_at(2592);
    let (input, signature) = rest.split_at(171);
    let key = VerifyingKey::<MlDsa87>::new_from_slice(public).map_err(|_| "AKP public key")?;
    let proof = Signature::try_from(signature).map_err(|_| "signature")?;
    key.verify(input, &proof)
        .map_err(|_| "RFC 9964 verification")?;
    let document = key.to_public_key_der().map_err(|_| "public encoding")?;
    std::io::stdout()
        .write_all(document.as_bytes())
        .map_err(|_| "output")
}
