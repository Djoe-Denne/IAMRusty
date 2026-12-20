//! Detached CMS conformance experiment. The application cannot import this
//! workspace. Keys and issuer assignments come from the test owner, never CMS.
use cms::{
    content_info::{CmsVersion, ContentInfo},
    signed_data::{
        EncapsulatedContentInfo, SignedAttributes, SignedData, SignerIdentifier, SignerInfo,
        SignerInfos,
    },
};
use der::{
    asn1::{ObjectIdentifier as Oid, OctetString, SetOfVec},
    Any, Decode as _, Encode as _,
};
use ml_dsa::{Generate, MlDsa87};
use pkcs8::{DecodePublicKey, EncodePublicKey};
use sha2::{Digest as _, Sha512};
use sha3::{Digest as _, Sha3_512};
use signature::{Keypair, SignatureEncoding as _, Signer as _, Verifier as _};
use slh_dsa::{ParameterSet, Sha2_256f, Sha2_256s, Shake256f, Shake256s};
use spki::AlgorithmIdentifierOwned as Algorithm;
use x509_cert::{attr::Attribute, ext::pkix::SubjectKeyIdentifier};

type Checked<T> = Result<T, &'static str>;
const SIGNED: Oid = Oid::new_unwrap("1.2.840.113549.1.7.2");
const DATA: Oid = Oid::new_unwrap("1.2.840.113549.1.7.1");
const CONTENT_TYPE: Oid = Oid::new_unwrap("1.2.840.113549.1.9.3");
const MESSAGE_DIGEST: Oid = Oid::new_unwrap("1.2.840.113549.1.9.4");
const SHA512: Oid = Oid::new_unwrap("2.16.840.1.101.3.4.2.3");
const ML: Oid = Oid::new_unwrap("2.16.840.1.101.3.4.3.19");
const MAX_CMS_BYTES: usize = 56_000;

/// Closed set of category-5 experiments; selection is external to the envelope.
pub trait Suite: ParameterSet {
    const OID: Oid;
    const BYTES: usize;
}

macro_rules! suite {
    ($set:ty, $oid:literal, $length:literal) => {
        impl Suite for $set {
            const OID: Oid = Oid::new_unwrap($oid);
            const BYTES: usize = $length;
        }
    };
}
suite!(Sha2_256s, "2.16.840.1.101.3.4.3.24", 29792);
suite!(Sha2_256f, "2.16.840.1.101.3.4.3.25", 49856);
suite!(Shake256s, "2.16.840.1.101.3.4.3.30", 29792);
suite!(Shake256f, "2.16.840.1.101.3.4.3.31", 49856);

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Purpose {
    Artifact = 1,
    Document = 2,
    TrustManifest = 3,
    Privilege = 4,
    Session = 5,
}

/// Independent keys in one process. This experiment makes no HSM claim.
pub struct Pair<P: Suite> {
    ml: ml_dsa::SigningKey<MlDsa87>,
    slh: slh_dsa::SigningKey<P>,
    pins: Pins<P>,
}

pub struct Pins<P: Suite> {
    ml: ml_dsa::VerifyingKey<MlDsa87>,
    slh: slh_dsa::VerifyingKey<P>,
    identifiers: [[u8; 32]; 2],
}

fn algorithm(oid: Oid) -> Algorithm {
    Algorithm {
        oid,
        parameters: None,
    }
}

fn octets(data: &[u8]) -> Checked<OctetString> {
    OctetString::new(data).map_err(|_| "octets")
}

fn attribute(oid: Oid, value: Any) -> Checked<Attribute> {
    let values = SetOfVec::try_from(vec![value]).map_err(|_| "attribute value")?;
    Ok(Attribute { oid, values })
}

fn attributes(content: &[u8]) -> Checked<SignedAttributes> {
    if content.is_empty() || content.len() > 4096 {
        return Err("unsupported content length");
    }
    let hash = octets(&Sha512::digest(content))?;
    SignedAttributes::try_from(vec![
        attribute(
            CONTENT_TYPE,
            Any::encode_from(&DATA).map_err(|_| "content type")?,
        )?,
        attribute(
            MESSAGE_DIGEST,
            Any::encode_from(&hash).map_err(|_| "digest")?,
        )?,
    ])
    .map_err(|_| "signed attributes")
}

fn sid(id: &[u8; 32]) -> Checked<SignerIdentifier> {
    Ok(SignerIdentifier::SubjectKeyIdentifier(
        SubjectKeyIdentifier(octets(id)?),
    ))
}

fn signer(oid: Oid, key: &[u8; 32], attrs: SignedAttributes, bytes: &[u8]) -> Checked<SignerInfo> {
    Ok(SignerInfo {
        version: CmsVersion::V3,
        sid: sid(key)?,
        digest_alg: algorithm(SHA512),
        signed_attrs: Some(attrs),
        signature_algorithm: algorithm(oid),
        signature: octets(bytes)?,
        unsigned_attrs: None,
    })
}

fn envelope(signers: Vec<SignerInfo>) -> Checked<Vec<u8>> {
    let data = SignedData {
        version: CmsVersion::V3,
        digest_algorithms: SetOfVec::try_from(vec![algorithm(SHA512)]).map_err(|_| "digest set")?,
        encap_content_info: EncapsulatedContentInfo {
            econtent_type: DATA,
            econtent: None,
        },
        certificates: None,
        crls: None,
        signer_infos: SignerInfos(SetOfVec::try_from(signers).map_err(|_| "signer set")?),
    };
    ContentInfo {
        content_type: SIGNED,
        content: Any::encode_from(&data).map_err(|_| "signed data")?,
    }
    .to_der()
    .map_err(|_| "CMS")
}

fn decode(bytes: &[u8]) -> Checked<Vec<SignerInfo>> {
    if bytes.len() > MAX_CMS_BYTES {
        return Err("CMS length");
    }
    let object = ContentInfo::from_der(bytes).map_err(|_| "outer DER")?;
    let data: SignedData = object.content.decode_as().map_err(|_| "signed DER")?;
    if object.content_type != SIGNED || data.signer_infos.0.len() != 2 {
        return Err("require two signers");
    }
    let signers = data.signer_infos.0.iter().cloned().collect::<Vec<_>>();
    // Rebuilding the outer structure enforces the closed detached profile,
    // including the version, digest set, no certificates/CRLs and canonical DER.
    if envelope(signers.clone())? != bytes {
        return Err("unsupported envelope");
    }
    Ok(signers)
}

fn identifier(spki: &[u8]) -> [u8; 32] {
    let mut id = [0; 32];
    id.copy_from_slice(&Sha3_512::digest(spki)[..32]);
    id
}

impl<P: Suite> Pair<P> {
    pub fn generate() -> Checked<Self> {
        let ml = ml_dsa::SigningKey::<MlDsa87>::generate();
        let slh = slh_dsa::SigningKey::<P>::new(&mut rand::rng());
        let first = ml
            .verifying_key()
            .to_public_key_der()
            .map_err(|_| "ML SPKI")?;
        let second = slh
            .verifying_key()
            .to_public_key_der()
            .map_err(|_| "SLH SPKI")?;
        let pins = Pins::from_keys(first.as_bytes(), second.as_bytes(), [1, 2])?;
        Ok(Self { ml, slh, pins })
    }

    pub fn pins(&self) -> &Pins<P> {
        &self.pins
    }

    pub fn sign(&self, content: &[u8]) -> Checked<Vec<u8>> {
        let attrs = attributes(content)?;
        let input = attrs.to_der().map_err(|_| "attribute set")?;
        let a: ml_dsa::Signature<MlDsa87> = self.ml.try_sign(&input).map_err(|_| "ML signing")?;
        let b: slh_dsa::Signature<P> = self.slh.try_sign(&input).map_err(|_| "SLH signing")?;
        envelope(vec![
            signer(
                ML,
                &self.pins.identifiers[0],
                attrs.clone(),
                a.to_bytes().as_ref(),
            )?,
            signer(
                P::OID,
                &self.pins.identifiers[1],
                attrs,
                b.to_bytes().as_ref(),
            )?,
        ])
    }
}

impl<P: Suite> Pins<P> {
    pub fn from_keys(first: &[u8], second: &[u8], owners: [u32; 2]) -> Checked<Self> {
        let identifiers = [identifier(first), identifier(second)];
        if owners.contains(&0)
            || owners[0] == owners[1]
            || identifiers[0] == identifiers[1]
            || P::ALGORITHM_OID.as_bytes() != P::OID.as_bytes()
        {
            return Err("independent owners and keys required");
        }
        let ml =
            ml_dsa::VerifyingKey::<MlDsa87>::from_public_key_der(first).map_err(|_| "ML key")?;
        let slh = slh_dsa::VerifyingKey::<P>::from_public_key_der(second).map_err(|_| "SLH key")?;
        let pins = Self {
            ml,
            slh,
            identifiers,
        };
        let canonical = pins.public_keys()?;
        if canonical[0] != first || canonical[1] != second {
            return Err("noncanonical SPKI");
        }
        Ok(pins)
    }

    pub fn public_keys(&self) -> Checked<[Vec<u8>; 2]> {
        Ok([
            self.ml
                .to_public_key_der()
                .map_err(|_| "ML SPKI")?
                .as_bytes()
                .to_vec(),
            self.slh
                .to_public_key_der()
                .map_err(|_| "SLH SPKI")?
                .as_bytes()
                .to_vec(),
        ])
    }

    /// Application content for the detached id-data object. All sizes and
    /// byte order are fixed. Signatures are over the DER SET OF attributes.
    pub fn content(&self, purpose: Purpose, epoch: u64, body: &[u8]) -> Checked<Vec<u8>> {
        if body.is_empty() || body.len() > 3900 || epoch == 0 {
            return Err("invalid content");
        }
        let mut frame = b"oodhive:cms-all:v1\0".to_vec();
        frame.push(purpose as u8);
        frame.extend_from_slice(&epoch.to_be_bytes());
        for (algorithm, key) in [ML, P::OID].iter().zip(&self.identifiers) {
            frame.extend_from_slice(&algorithm.to_der().map_err(|_| "algorithm DER")?);
            frame.extend_from_slice(key);
        }
        frame.extend_from_slice(
            &u16::try_from(body.len())
                .map_err(|_| "payload length")?
                .to_be_bytes(),
        );
        frame.extend_from_slice(body);
        Ok(frame)
    }

    pub fn verify(&self, content: &[u8], cms: &[u8]) -> Checked<()> {
        let signers = decode(cms)?;
        let attrs = attributes(content)?;
        let input = attrs.to_der().map_err(|_| "attributes")?;
        let first = select(&signers, &attrs, &self.identifiers[0], ML, 4627)?;
        let second = select(&signers, &attrs, &self.identifiers[1], P::OID, P::BYTES)?;
        let ml = ml_dsa::Signature::<MlDsa87>::try_from(first).map_err(|_| "ML signature")?;
        let slh = slh_dsa::Signature::<P>::try_from(second).map_err(|_| "SLH signature")?;
        let verified = (
            self.ml.verify(&input, &ml).is_ok(),
            self.slh.verify(&input, &slh).is_ok(),
        );
        require_all(verified)
    }
}

fn require_all(verified: (bool, bool)) -> Checked<()> {
    (verified.0 && verified.1)
        .then_some(())
        .ok_or("both signatures required")
}

fn select<'a>(
    signers: &'a [SignerInfo],
    attrs: &SignedAttributes,
    key: &[u8; 32],
    oid: Oid,
    length: usize,
) -> Checked<&'a [u8]> {
    let info = signers
        .iter()
        .find(|i| i.signature_algorithm == algorithm(oid))
        .ok_or("missing suite")?;
    if info.version != CmsVersion::V3
        || info.sid != sid(key)?
        || info.digest_alg != algorithm(SHA512)
        || info.signed_attrs.as_ref() != Some(attrs)
        || info.unsigned_attrs.is_some()
        || info.signature.as_bytes().len() != length
    {
        return Err("unexpected signer or content");
    }
    Ok(info.signature.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{decode, envelope, octets, require_all, Pair, Pins, Purpose, Sha2_256f, ML};

    #[test]
    fn no_single_family_result_authenticates_an_object() {
        for result in [(true, false), (false, true), (false, false)] {
            assert!(require_all(result).is_err());
        }
        assert!(require_all((true, true)).is_ok());
    }

    #[test]
    fn both_live_pinned_signers_must_cover_the_same_exact_content() {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(check_both)
            .unwrap()
            .join()
            .unwrap();
    }

    fn check_both() {
        let pair = Pair::<Sha2_256f>::generate().unwrap();
        let pins = pair.pins();
        let [a, b] = pins.public_keys().unwrap();
        assert!(Pins::<Sha2_256f>::from_keys(&a, &b, [7, 7]).is_err());
        assert!(Pins::<Sha2_256f>::from_keys(&a, &a, [7, 8]).is_err());
        let content = pins
            .content(Purpose::Session, 1, b"synthetic object")
            .unwrap();
        let signed = pair.sign(&content).unwrap();
        pins.verify(&content, &signed).unwrap();
        let replacement = Pair::<Sha2_256f>::generate().unwrap();
        assert!(replacement.pins().verify(&content, &signed).is_err());
        let other = pins
            .content(Purpose::Session, 2, b"synthetic object")
            .unwrap();
        let also = decode(&pair.sign(&other).unwrap()).unwrap();
        assert!(pins.verify(&other, &signed).is_err());
        let changed = pins
            .content(Purpose::Artifact, 1, b"synthetic object")
            .unwrap();
        assert!(pins.verify(&changed, &signed).is_err());
        let valid = decode(&signed).unwrap();
        for index in 0..2 {
            let mut candidates = valid.clone();
            candidates.remove(index);
            assert!(pins
                .verify(&content, &envelope(candidates).unwrap())
                .is_err());
            let mut candidates = valid.clone();
            let second = also
                .iter()
                .find(|info| info.signature_algorithm == candidates[index].signature_algorithm)
                .unwrap();
            candidates[index].signature = second.signature.clone();
            assert!(pins
                .verify(&content, &envelope(candidates).unwrap())
                .is_err());
            let mut candidates = valid.clone();
            let signature = candidates[index].signature.as_bytes();
            candidates[index].signature = octets(&signature[1..]).unwrap();
            assert!(pins
                .verify(&content, &envelope(candidates).unwrap())
                .is_err());
        }
        let mut duplicate = valid;
        duplicate
            .iter_mut()
            .find(|i| i.signature_algorithm.oid != ML)
            .unwrap()
            .signature_algorithm
            .oid = ML;
        assert!(pins
            .verify(&content, &envelope(duplicate).unwrap())
            .is_err());
        assert!(pins.verify(&content, &vec![0; 56001]).is_err());
    }
}
