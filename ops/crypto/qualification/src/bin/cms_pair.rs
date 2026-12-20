//! Interop companion. Only a fixed public message can be signed. Files in
//! the caller's fresh disposable directory contain public material only.
use oodhive_crypto_qualification::{
    paired::{Pair, Pins, Purpose, Suite},
    report,
};
use serde_json::json;
use slh_dsa::{Sha2_256f, Sha2_256s, Shake256f, Shake256s};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
};

type Checked<T> = Result<T, &'static str>;

fn read(name: &str, max: u64) -> Checked<Vec<u8>> {
    let mut buffer = vec![];
    File::open(name)
        .map_err(|_| "public fixture absent")?
        .take(max + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| "public fixture read")?;
    if buffer.is_empty() || buffer.len() as u64 > max {
        return Err("public fixture size");
    }
    Ok(buffer)
}

fn write(name: &str, bytes: &[u8]) -> Checked<()> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(name)
        .map_err(|_| "public fixture collision")?
        .write_all(bytes)
        .map_err(|_| "public fixture write")
}

fn fixture<P: Suite>(mode: &str) -> Checked<()> {
    let body = b"oodhive-022-v1:disposable trust manifest\n";
    let cms = match mode {
        "issue" => {
            let pair = Pair::<P>::generate()?;
            let keys = pair.pins().public_keys()?;
            write("ml.der", &keys[0])?;
            write("slh.der", &keys[1])?;
            let content = pair.pins().content(Purpose::TrustManifest, 1, body)?;
            let cms = pair.sign(&content)?;
            pair.pins().verify(&content, &cms)?;
            write("content", &content)?;
            write("pair.der", &cms)?;
            cms
        }
        "prepare" | "accept" => {
            let pins =
                Pins::<P>::from_keys(&read("ml.der", 4096)?, &read("slh.der", 256)?, [1, 2])?;
            let content = pins.content(Purpose::TrustManifest, 1, body)?;
            if mode == "prepare" {
                return write("content", &content);
            }
            let cms = read("pair.der", 56000)?;
            pins.verify(&content, &cms)?;
            if pins.verify(&content, &read("one.der", 56000)?).is_ok() {
                return Err("single signer passed");
            }
            cms
        }
        _ => return Err("invalid control"),
    };
    report(&json!({"cms_bytes":cms.len(),"raw_bytes":4627+P::BYTES,"signers":2,"verified":true}))
}

fn run() -> Checked<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [profile, mode] = args.as_slice() else {
        return Err("profile and mode required");
    };
    match profile.as_str() {
        "SLH-DSA-SHAKE-256s" => fixture::<Shake256s>(mode),
        "SLH-DSA-SHAKE-256f" => fixture::<Shake256f>(mode),
        "SLH-DSA-SHA2-256s" => fixture::<Sha2_256s>(mode),
        "SLH-DSA-SHA2-256f" => fixture::<Sha2_256f>(mode),
        _ => Err("not an admitted CMS suite"),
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
