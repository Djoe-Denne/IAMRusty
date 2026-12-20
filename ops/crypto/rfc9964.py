"""Verify only the published ML-DSA-87 public JWK and JWS in RFC 9964 Appendix A.1."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import urllib.request

RFC = "https://www.rfc-editor.org/rfc/rfc9964.txt"
HASHES = {
    "pub": "79fa4619095f2e5eb020c9d2f871046402d038090738417198a42dcfae63f99c",
    "jws": "7102258ffe720c7430bf087b3283867b559d7479d1142162369fec672e1804aa",
}


def decode(value):
    raw = base64.b64decode(value + "=" * (-len(value) % 4), altchars=b"-_", validate=True)
    if base64.urlsafe_b64encode(raw).decode("ascii").rstrip("=") != value:
        raise ValueError("noncanonical encoding")
    return raw


def example():
    with urllib.request.urlopen(RFC, timeout=30) as reply:
        text = reply.read(300001).decode("utf-8")
    appendix = text[text.rindex("A.1.  JOSE"):text.rindex("A.2.  COSE")]
    section = re.split(r'"alg"\s*:\s*"ML-DSA-87"', appendix, maxsplit=1)[1]
    values = {}
    for field, checksum in HASHES.items():
        match = re.search('"' + field + r'"\s*:\s*"([A-Za-z0-9._\s-]+)"', section)
        if not match:
            raise ValueError("missing public example")
        value = "".join(match[1].split())
        if hashlib.sha256(value.encode("ascii")).hexdigest() != checksum:
            raise ValueError("unexpected published field")
        values[field] = value
    header, payload, signature = values["jws"].split(".")
    bare = json.dumps({"alg": "ML-DSA-87", "kty": "AKP", "pub": values["pub"]},
                      sort_keys=True, separators=(",", ":")).encode("ascii")
    kid = base64.urlsafe_b64encode(hashlib.sha256(bare).digest()).decode("ascii").rstrip("=")
    if json.loads(decode(header)) != {"alg": "ML-DSA-87", "kid": kid}:
        raise ValueError("incorrect public thumbprint")
    return decode(values["pub"]), (header + "." + payload).encode("ascii"), decode(signature)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release-dir", type=Path, required=True)
    args = parser.parse_args()
    exe = (args.release_dir / ("public_jws.exe" if os.name == "nt" else "public_jws")).resolve(strict=True)
    openssl = Path(os.environ["OPENSSL"])
    if not openssl.is_absolute() or not openssl.is_file():
        raise ValueError("absolute OpenSSL path required")
    public, signing_input, signature = example()
    if (len(public), len(signing_input), len(signature)) != (2592, 171, 4627):
        raise ValueError("unexpected public example size")
    with tempfile.TemporaryDirectory(prefix="oodhive-rfc9964-") as directory:
        root = Path(directory)
        verified = subprocess.run([exe], input=public + signing_input + signature, cwd=root,
                                  check=True, capture_output=True, timeout=15)
        (root / "public.der").write_bytes(verified.stdout)
        (root / "message").write_bytes(signing_input)
        (root / "signature").write_bytes(signature)
        subprocess.run([openssl, "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                        "-inkey", "public.der", "-in", "message", "-sigfile", "signature"],
                       check=True, capture_output=True, timeout=15, cwd=root)
    print(json.dumps({"rfc": 9964, "appendix": "A.1", "algorithm": "ML-DSA-87",
                      "thumbprint": True, "rustcrypto": True, "openssl": True}))


if __name__ == "__main__":
    main()
