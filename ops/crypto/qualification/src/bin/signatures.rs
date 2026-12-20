//! Disposable signing and independent raw-message interoperability.
//! The CLI accepts only a named profile. It never signs caller-provided bytes.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ml_dsa::{Generate, MlDsa87};
use oodhive_crypto_qualification::report;
use pkcs8::{DecodePublicKey, EncodePublicKey};
use serde_json::json;
use signature::{Keypair, SignatureEncoding, Signer, Verifier};
use slh_dsa::{Sha2_256f, Sha2_256s, Shake256f, Shake256s};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};
use zeroize::Zeroizing;

type Checked<T> = Result<T, &'static str>;

fn message() -> [u8; 1024] {
    let mut bytes = [0; 1024];
    let prefix = b"oodhive-022-v1:disposable-signature:";
    bytes[..prefix.len()].copy_from_slice(prefix);
    bytes
}

fn openssl(root: &Path, args: &[&str], input: Option<&[u8]>) -> Checked<Zeroizing<Vec<u8>>> {
    let exe = PathBuf::from(std::env::var_os("OPENSSL").ok_or("OPENSSL required")?);
    if !exe.is_absolute() || !exe.is_file() {
        return Err("absolute OPENSSL executable required");
    }
    let mut child = Command::new(exe)
        .current_dir(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "OpenSSL start")?;
    let transferred = if let Some(data) = input {
        child.stdin.take().ok_or("OpenSSL pipe")?.write_all(data)
    } else {
        drop(child.stdin.take());
        Ok(())
    };
    let result = child.wait_with_output().map_err(|_| "OpenSSL join")?;
    let output = Zeroizing::new(result.stdout);
    if transferred.is_err() || !result.status.success() {
        return Err(match args.first() {
            Some(&"genpkey") => "OpenSSL key generation",
            Some(&"pkey") => "OpenSSL public encoding",
            _ if input.is_some() => "OpenSSL signing",
            _ => "OpenSSL verification",
        });
    }
    Ok(output)
}

fn interop<V, S>(algorithm: &str, public: &V, signature: &S) -> Checked<()>
where
    V: EncodePublicKey + DecodePublicKey + Verifier<S>,
    S: SignatureEncoding,
{
    let root = tempfile::tempdir().map_err(|_| "fixture directory")?;
    let dir = root.path();
    let der = public.to_public_key_der().map_err(|_| "SPKI encoding")?;
    for (name, data) in [
        ("public.der", der.as_bytes()),
        ("signature", signature.to_bytes().as_ref()),
        ("input", message().as_slice()),
    ] {
        fs::write(dir.join(name), data).map_err(|_| "public files")?;
    }
    openssl(
        dir,
        &[
            "pkeyutl",
            "-verify",
            "-rawin",
            "-pubin",
            "-keyform",
            "DER",
            "-inkey",
            "public.der",
            "-in",
            "input",
            "-sigfile",
            "signature",
        ],
        None,
    )?;
    // OpenSSL 3.5 pkeyutl requires a named key. Only an encrypted PKCS#8
    // fixture goes to disk; its fresh passphrase travels over a private pipe.
    let mut random = Zeroizing::new([0; 48]);
    getrandom::fill(&mut *random).map_err(|_| "fixture randomness")?;
    let mut pass = Zeroizing::new(STANDARD.encode(*random));
    pass.push('\n');
    let encrypted = openssl(
        dir,
        &[
            "genpkey",
            "-algorithm",
            algorithm,
            "-aes-256-cbc",
            "-pass",
            "stdin",
        ],
        Some(pass.as_bytes()),
    )?;
    if !encrypted.starts_with(b"-----BEGIN ENCRYPTED PRIVATE KEY-----") {
        return Err("unprotected fixture");
    }
    let mut file = tempfile::Builder::new()
        .prefix("disposable-")
        .tempfile_in(dir)
        .map_err(|_| "fixture file")?;
    file.write_all(&encrypted).map_err(|_| "fixture envelope")?;
    let key = file
        .path()
        .file_name()
        .and_then(|p| p.to_str())
        .ok_or("fixture name")?;
    let der = openssl(
        dir,
        &[
            "pkey", "-in", key, "-passin", "stdin", "-pubout", "-outform", "DER",
        ],
        Some(pass.as_bytes()),
    )?;
    let signature = openssl(
        dir,
        &[
            "pkeyutl", "-sign", "-rawin", "-inkey", key, "-passin", "stdin", "-in", "input",
        ],
        Some(pass.as_bytes()),
    )?;
    drop(pass);
    file.close().map_err(|_| "fixture removal")?;
    let other = V::from_public_key_der(&der).map_err(|_| "independent SPKI")?;
    let proof = S::try_from(signature.as_slice()).map_err(|_| "independent encoding")?;
    other
        .verify(&message(), &proof)
        .map_err(|_| "independent signature")?;
    if public.verify(&message(), &proof).is_ok() {
        return Err("unrelated signer accepted");
    }
    root.close().map_err(|_| "public fixture cleanup")
}

fn measure<K, S>(
    generate: impl Fn() -> K,
    algorithm: &str,
    bytes: usize,
    cross: bool,
) -> Checked<()>
where
    K: Keypair + Signer<S>,
    K::VerifyingKey: Verifier<S> + EncodePublicKey + DecodePublicKey,
    S: SignatureEncoding,
{
    let payload = message();
    let mut keygen = Vec::new();
    let mut sign = Vec::new();
    let mut verify = Vec::new();
    for _ in 0..if cross { 1 } else { 11 } {
        let start = Instant::now();
        let signing = generate();
        let public = signing.verifying_key();
        keygen.push(start.elapsed().as_nanos());
        let start = Instant::now();
        let signature = signing.try_sign(&payload).map_err(|_| "sign")?;
        sign.push(start.elapsed().as_nanos());
        drop(signing);
        if signature.encoded_len() != bytes {
            return Err("wrong wire size");
        }
        let start = Instant::now();
        public.verify(&payload, &signature).map_err(|_| "verify")?;
        verify.push(start.elapsed().as_nanos());
        let mut unrelated = payload;
        unrelated[0] ^= 1;
        if public.verify(&unrelated, &signature).is_ok() {
            return Err("wrong message accepted");
        }
        if cross {
            interop(algorithm, &public, &signature)?;
        }
    }
    report(&json!({
        "algorithm": algorithm, "keygen_ns": keygen, "sign_ns": sign, "verify_ns": verify,
        "verified": true, "interop":cross, "signature_bytes": bytes, "message_bytes":payload.len(),
    }))
}

fn run() -> Checked<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (name, cross) = match args.as_slice() {
        [algorithm] => (algorithm.as_str(), false),
        [algorithm, check] if check == "--interop" => (algorithm.as_str(), true),
        _ => return Err("expected algorithm and optional --interop"),
    };
    macro_rules! slh {
        ($p:ty, $size:expr) => {
            measure::<_, slh_dsa::Signature<$p>>(
                || slh_dsa::SigningKey::<$p>::new(&mut rand::rng()),
                name,
                $size,
                cross,
            )
        };
    }
    match name {
        "ML-DSA-87" => measure::<_, ml_dsa::Signature<MlDsa87>>(
            ml_dsa::SigningKey::<MlDsa87>::generate,
            name,
            4627,
            cross,
        ),
        "SLH-DSA-SHAKE-256s" => slh!(Shake256s, 29792),
        "SLH-DSA-SHAKE-256f" => slh!(Shake256f, 49856),
        "SLH-DSA-SHA2-256s" => slh!(Sha2_256s, 29792),
        "SLH-DSA-SHA2-256f" => slh!(Sha2_256f, 49856),
        _ => Err("profile unavailable"),
    }
}

fn main() -> Checked<()> {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(run)
        .map_err(|_| "start")?
        .join()
        .map_err(|_| "join")?
}
