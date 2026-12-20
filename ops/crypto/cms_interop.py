"""Verify detached CMS in both directions using only ephemeral fixture identities."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile

from conformance import SIGNATURES


class FixtureError(Exception):
    """Public stage only; cryptographic input and tool output remain private."""


def run(directory, binary, stage, *args, data=b""):
    env = {k: v for k, v in os.environ.items()
           if k.upper() in ("SYSTEMROOT", "WINDIR", "TMP", "TEMP", "PATH", "HOME")}
    outcome = subprocess.run([binary, *args], input=data, capture_output=True, check=False,
                             cwd=directory, env=env, timeout=90)
    if outcome.returncode:
        # Numeric library codes are safe to decode with `openssl errstr`.
        codes = re.findall(rb":error:([0-9A-Fa-f]{8}):", outcome.stderr)
        labels = [tag for tag in ("outer DER", "signed DER", "unsupported envelope",
                                  "require two signers", "missing suite", "unexpected signer or content",
                                  "both signatures required", "unsupported content length")
                  if f'Error: "{tag}"'.encode("ascii") in outcome.stderr]
        reason = " ".join([str(outcome.returncode), *(s.decode("ascii") for s in codes[:4]), *labels])
        raise FixtureError(f"{stage} ({reason})")
    return outcome.stdout


def key(openssl, directory, name, algorithm):
    password = base64.b64encode(secrets.token_bytes(48)) + b"\n"
    encrypted = run(directory, openssl, "key generation", "genpkey", "-algorithm", algorithm,
                    "-aes-256-cbc", "-pass", "stdin", data=password)
    if not encrypted.startswith(b"-----BEGIN ENCRYPTED PRIVATE KEY-----"):
        raise FixtureError("encrypted disposable fixture required")
    path = directory / (name + ".p8")
    with path.open("xb") as file:
        path.chmod(0o600)
        file.write(encrypted)
    return password


def issue_certificate(openssl, directory, name, serial, root_password):
    spki = (directory / (name + ".der")).read_bytes()
    ski = hashlib.sha3_512(spki).digest()[:32].hex()
    (directory / (name + ".ext")).write_text(
        "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
        f"extendedKeyUsage=emailProtection\nsubjectKeyIdentifier={ski}\nauthorityKeyIdentifier=keyid:always\n",
        encoding="ascii")
    run(directory, openssl, "SPKI encoding", "pkey", "-pubin", "-inform", "DER", "-in", name + ".der",
        "-pubout", "-out", name + ".pub")
    run(directory, openssl, "certificate", "x509", "-new", "-force_pubkey", name + ".pub",
        "-subj", "/CN=Disposable-" + name, "-CA", "root.pem", "-CAkey", "root.p8", "-passin", "stdin",
        "-set_serial", str(serial), "-days", "1", "-extfile", name + ".ext", "-out", name + ".pem",
        data=root_password)


def openssl_pair(openssl, directory, passwords):
    for i, name in enumerate(("ml", "slh")):
        action = ("-sign", "-in", "content") if i == 0 else ("-resign", "-inform", "DER", "-in", "one.der")
        run(directory, openssl, "CMS " + name, "cms", *action, "-binary", "-outform", "DER", "-md", "sha512",
            "-nocerts", "-keyid", "-nosmimecap", "-no_signing_time", "-signer", name + ".pem",
            "-inkey", name + ".p8", "-passin", "stdin", "-out", "one.der" if i == 0 else "pair.der",
            data=passwords[name])


def direction(openssl, binary, variant, source):
    with tempfile.TemporaryDirectory(prefix="oodhive-cms-") as tmp:
        root = Path(tmp)
        secret = key(openssl, root, "root", SIGNATURES[0])
        # A workstation's default v3_ca can derive its authority identifier
        # before a command-line subject identifier override takes effect.
        (root / "ca.cnf").write_text(
            "[req]\ndistinguished_name=dn\nprompt=no\nx509_extensions=ca\n"
            "[dn]\nCN=Disposable CMS CA\n[ca]\nbasicConstraints=critical,CA:TRUE,pathlen:0\n"
            "keyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=" + secrets.token_hex(32)
            + "\nauthorityKeyIdentifier=keyid:always\n", encoding="ascii")
        run(root, openssl, "CA", "req", "-new", "-x509", "-config", "ca.cnf", "-key", "root.p8",
            "-passin", "stdin", "-days", "1", "-out", "root.pem", data=secret)
        run(root, openssl, "root self-signature", "verify", "-check_ss_sig", "-no-CApath",
            "-no-CAstore", "-CAfile", "root.pem", "root.pem")
        if source == "rust":
            observation = run(root, binary, "Rust issuance", variant, "issue")
        else:
            passwords = {}
            for name, algorithm in (("ml", SIGNATURES[0]), ("slh", variant)):
                passwords[name] = key(openssl, root, name, algorithm)
                run(root, openssl, "public key", "pkey", "-in", name + ".p8", "-passin", "stdin",
                    "-pubout", "-outform", "DER", "-out", name + ".der", data=passwords[name])
            run(root, binary, "pinned content", variant, "prepare")
        for i, name in enumerate(("ml", "slh"), 2):
            issue_certificate(openssl, root, name, i, secret)
        run(root, openssl, "signer chains", "verify", "-no-CApath", "-no-CAstore", "-CAfile", "root.pem",
            "-purpose", "smimesign", "ml.pem", "slh.pem")
        (root / "signers.pem").write_bytes((root / "ml.pem").read_bytes() + (root / "slh.pem").read_bytes())
        if source == "openssl":
            openssl_pair(openssl, root, passwords)
            observation = run(root, binary, "Rust ALL verification", variant, "accept")
        recovered = run(root, openssl, "OpenSSL CMS verification", "cms", "-verify", "-verify_retcode",
                        "-inform", "DER", "-binary", "-content", "content", "-in", "pair.der",
                        "-CAfile", "root.pem", "-no-CApath", "-no-CAstore", "-nointern", "-certfile", "signers.pem")
        actual = json.loads(observation)
        size = (root / "pair.der").stat().st_size
        raw = 34419 if variant.endswith("s") else 54483
        if recovered != (root / "content").read_bytes() or not raw < size <= 56000 or actual != {
                "cms_bytes": size, "raw_bytes": raw, "signers": 2, "verified": True}:
            raise FixtureError("CMS result")
        return {"source": source, "profile": variant, "cms_bytes": size, "raw_bytes": raw,
                "signers": 2, "verified": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release-dir", type=Path, required=True)
    parser.add_argument("profile", choices=SIGNATURES[1:])
    args = parser.parse_args()
    binary = (args.release_dir / ("cms_pair.exe" if os.name == "nt" else "cms_pair")).resolve(strict=True)
    openssl = Path(os.environ["OPENSSL"])
    if not openssl.is_absolute() or not openssl.is_file():
        raise FixtureError("absolute OpenSSL path required")
    version = run(binary.parent, openssl, "version", "version").split()[:2]
    if version != [b"OpenSSL", b"3.5.4"]:
        raise FixtureError("expected OpenSSL 3.5.4")
    for source in ("rust", "openssl"):
        print(json.dumps(direction(openssl, binary, args.profile, source)), flush=True)


if __name__ == "__main__":
    try:
        main()
    except FixtureError as error:
        print("CMS fixture failed at " + str(error), file=sys.stderr)
        sys.exit(1)
    except Exception:
        print("CMS fixture failed before a verified result", file=sys.stderr)
        sys.exit(1)
