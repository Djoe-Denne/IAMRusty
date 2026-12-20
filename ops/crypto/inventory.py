"""Reproduce the first-party cryptography inventory without copying source values.

Run on a clean checkout with the pinned SDK initialized. Each entry is a
location to review, not a claim that the matched code is reachable at runtime.
"""
import argparse
import collections
import json
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[2]
ROOTS = ("services", "runtime", "workers", "crates", "config", "contracts", "ops",
         "web", "scripts", ".github", "Cargo.toml", "justfile")
SUFFIXES = {".rs", ".toml", ".ts", ".tsx", ".js", ".cjs", ".mjs", ".py", ".sql", ".sh",
            ".ps1", ".tf", ".yml", ".yaml", ".tpl", ".php", ".in", ".json", ".proto"}
# Exact values, encoded key material, identifiers and surrounding text never
# enter the output. Include protocol fixtures, marked separately from services.
FAMILIES = {
    "password": r"argon2|bcrypt|scrypt|pbkdf|password[_-]?hash|password[_-]?verifi|pepper",
    "hmac": r"hmac|hkdf|hs(?:256|384|512)\b|keyed[_-]?hash",
    "sha1": r"sha[-_]?1\b",
    "sha2": r"sha[-_]?(?:2\b|224|256|384|512)|\bS256\b",
    "sha3": r"sha[-_]?3\b|sha3[_-](?:224|256|384|512)|shake(?:128|256)",
    "other-hash": r"md[245]\b|blake(?:2|3)|xxhash|siphash|keccak|xxh3\b",
    "envelope": r"\baead\b|aes[-_]?|chacha20|poly1305|gcm(?:96)?\b|ciphertext|key[_-]?wrap",
    "rsa": r"\brsa|rsa[-_]?pkcs|\b[pr]s(?:256|384|512)\b",
    "ec-signature": r"ecdsa|ed25519|ed448|eddsa|p[-_]?(?:256|384|521)\b|\bes(?:256|384|512)\b",
    "key-agreement": r"ecdh|x25519|secp(?:256|384|521)|x448|diffie.?hellman",
    "pq": r"ml[-_]?(?:kem|dsa)|slh[-_]?dsa|\bhqc\b|kyber|dilithium",
    "otp": r"\b[th]otp|otpauth|backup[_-]?codes?",
    "admission": r"jsonwebtoken|\bjwt\b|\bjwk[s]?\b|dpop|\bpkce\b|signature[_-]?algorithm|xmlsec|bergshamra",
    "custody": r"openbao|transit/|workloadidentity|private[_-]?key|key[_-]?version|key[_-]?file|\bhsm\b|\bkms\b",
    "random": r"osrng|csprng|getrandom|secure_random|systemrandom|randombytes|getrandomvalues|thread_rng|"
              r"rand::|secrets\.token_|randomuuid|uuid::new_v4|gen_random_uuid|uuid\.uuid4",
    "transport": r"\btls[_-]?|rustls|openssl|native[-_]tls|sslmode|ldaps|https_only|cipher[_-]?suites?|"
                 r"x509|ca_file|cert(?:ificate)?[_-]?(?:path|file)|verify[_-]?(?:peer|full)|tlsv1",
    "crypto-api": r"aws[-_]lc|ring::|crypto\.subtle|\b(?:encrypt|decrypt|digest|sign|verify)\(",
}
MATCH = re.compile("|".join(f"(?P<f{i}>{pattern})" for i, pattern in enumerate(FAMILIES.values())),
                   re.IGNORECASE | re.ASCII)
NAMES = tuple(FAMILIES)


def git(root, *args):
    return subprocess.check_output(["git", *args], cwd=root).decode("utf-8")


def tracked(root):
    for path in git(root, "ls-files", "-z", "--", *ROOTS).split("\0"):
        if (not path or path.startswith("ops/crypto/") or path.endswith("package-lock.json")
                or path.endswith(".lock.json") or path.endswith(".min.js")):
            continue
        file = root / path
        if file.suffix not in SUFFIXES and "Dockerfile" not in file.name and path != "justfile":
            continue
        if file.is_symlink() or not file.is_file() or not file.resolve().is_relative_to(root):
            raise ValueError(f"unreadable inventory input {path}")
        yield path, file


def boundary(path):
    parts = path.split("/")
    if "tests" in parts or "fixtures" in parts or re.search(r"(?:[/.-](?:spec|test)[./]|/tests?\.rs$)", path):
        return "fixture"
    if parts[0] in ("services", "workers", "crates", "runtime"):
        return parts[1]
    return parts[0]


def locations(text):
    references = collections.defaultdict(list)
    for number, line in enumerate(text.splitlines(), 1):
        families = {NAMES[int(hit.lastgroup[1:])] for hit in MATCH.finditer(line)}
        for family in families:
            references[family].append(number)
    return dict(sorted(references.items()))


def collect(root):
    inventory = {}
    inspected = 0
    for path, file in tracked(root):
        inspected += 1
        uses = locations(file.read_text(encoding="utf-8-sig"))
        if uses:
            inventory[path] = {"boundary": boundary(path), "lines": uses}
    sdk = git(root, "ls-files", "-s", "--", "rustycog").split()
    if len(sdk) != 4 or sdk[0] != "160000" or git(root / "rustycog", "rev-parse", "HEAD").strip() != sdk[1]:
        raise ValueError("the SDK must match the pinned gitlink")
    return {"schema": 1, "revision": git(root, "rev-parse", "HEAD").strip(),
            "sdk": sdk[1], "inspected": inspected, "files": inventory}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true", help="emit path, category and line numbers only")
    options = parser.parse_args()
    data = collect(ROOT)
    if options.json:
        print(json.dumps(data, sort_keys=True, separators=(",", ":")))
        return
    print(data["revision"], data["sdk"], data["inspected"], len(data["files"]))
    scopes = collections.defaultdict(collections.Counter)
    for record in data["files"].values():
        scopes[record["boundary"]].update(record["lines"].keys())
    for name in sorted(scopes):
        print(name, " ".join(f"{key}={value}" for key, value in sorted(scopes[name].items())))


if __name__ == "__main__":
    main()
