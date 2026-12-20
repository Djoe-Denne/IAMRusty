"""Version 1: enforce the deployed algorithm boundaries and the installed password profile.

The lexical checks are a change detector for known call forms. They supplement
the typed runtime policy, tests, and review of new primitives and dependencies.
Never print source lines or configuration values from a failed check.
"""
import re
import subprocess
import sys
import tomllib
from pathlib import Path
from urllib.parse import urlsplit
from uuid import UUID

ROOT = Path(__file__).resolve().parents[2]
KDF = "crates/password-kdf/src/lib.rs"
IAM = "services/IAMRusty/"
PROTECT = IAM + "infra/src/auth/password/transit.rs"
RECORD = IAM + "infra/src/auth/password/record.rs"
TRANSPORT = "crates/transit-transport/src/lib.rs"
HIVE_TRANSIT = "services/Hive/infra/src/custody/transit.rs"
PROFILE = "argon2id-v19-m524288-t3-p4"
PARAMETERS = {"MEMORY_KIB": 524288, "PASSES": 3, "LANES": 4, "SALT_BYTES": 16, "OUTPUT_BYTES": 32}
REQUIRED = {KDF, PROTECT, RECORD, TRANSPORT, HIVE_TRANSIT, "Cargo.toml", IAM + "config/example.toml",
            IAM + "config/test.toml", IAM + "infra/Cargo.toml", "services/WorkConnect/infra/Cargo.toml"}

# Scope existing interoperability contracts to their actual adapters.
# Rationale and review date: docs/contracts/cryptography-qualification.md.
ALGORITHMS = {
    KDF: {"Argon2id"},
    "crates/browser-session-proof/src/lib.rs": {"ES256"},
    "crates/browser-session-proof/src/browser_proof_tests.rs": {"ES256"},
    "workers/ext-authz/src/browser.rs": {"ES256"},
    "workers/ext-authz/src/check.rs": {"RS256"},
    IAM + "infra/src/token/jwt_encoder.rs": {"RS256", "HS256"},
    "services/Lazaret/infra/src/identity.rs": {"HS256", "EdDSA"},
    "services/Lazaret/infra/src/runtime_identity.rs": {"RS256"},
    "services/Lazaret/infra/src/runtime_ticket.rs": {"RS256"},
    "services/Lazaret/infra/src/manifesto_client.rs": {"HS256"},
}
OTP = {IAM + "infra/src/auth/totp.rs", "web/src/features/sign-in/AuthenticatorChange.tsx",
       "web/src/features/sign-in/browserClient.ts"}
AUTHENTICATED_ENCRYPTION = {"services/Hive/infra/src/custody/envelope.rs", IAM + "infra/src/auth/totp.rs",
                            IAM + "infra/src/repository/browser_session/preparation.rs"}
FORBIDDEN = re.compile(r"\b(?:md[245]|bcrypt|scrypt|pbkdf2|argon2[di]|[a-z]*chacha20|rc4)\b", re.I)
DES = re.compile(r"\b(?:DES(?:_EDE[23])?|(?:des|Des|TdesEde[23])\s*::)\b")
EXPERIMENTAL = re.compile(r"\b(?:ml[-_]?(?:dsa|kem)|slh[-_]?dsa|kyber|dilithium|hqc)[\w-]*", re.I)


class Rejected(ValueError):
    """Only fixed, non-secret reasons are suitable for CI."""


def require(condition, reason):
    if not condition:
        raise Rejected(reason)


def check_verifier(path, policy):
    if path == IAM + "config/test.toml":
        require(policy == {"profile": "isolated_fixture"}, "isolated test fixture only")
        return
    fields = {"profile", "origin", "ca_file", "token_file", "key_id", "workers", "version", "tls_group"}
    require(path.startswith(IAM + "config/") and isinstance(policy, dict)
            and fields <= policy.keys() <= fields | {"previous_until"}
            and policy["profile"] == "standard" and policy["tls_group"] == "X25519MLKEM768",
            "unapproved password profile or configuration field")
    require(type(policy["workers"]) is int and 1 <= policy["workers"] <= 8
            and type(policy["version"]) is int and 1 <= policy["version"] <= 2_147_483_647,
            "invalid verifier resource or version bounds")
    if "previous_until" in policy:
        require(policy["version"] > 1 and type(policy["previous_until"]) is int
                and policy["previous_until"] > 0, "invalid version overlap")
    try:
        url = urlsplit(policy["origin"])
        valid = (url.scheme == "https" and url.hostname and not url.username and not url.password
                 and not url.path and not url.fragment and not url.query and "@" not in url.netloc
                 and policy["origin"] == "https://" + url.netloc and url.port != 0
                 and UUID(policy["key_id"]).int != 0
                 and all(isinstance(policy[key], str) and policy[key].startswith("/")
                         for key in ("ca_file", "token_file"))
                 and policy["ca_file"] != policy["token_file"])
    except (ValueError, AttributeError, TypeError):
        valid = False
    require(valid, "invalid verifier origin, key identity or files")


def check_config(path, value):
    if isinstance(value, list):
        for item in value:
            check_config(path, item)
    if not isinstance(value, dict):
        return
    for key, entry in value.items():
        if key == "allowed_algorithms":
            require(entry == ["RS256"] or (path.endswith("/config/test.toml")
                    and entry == ["RS256", "HS256"]), "unapproved JWT configuration")
        elif key == "password_verifier":
            check_verifier(path, entry)
        elif key == "custody" and path.startswith("services/Hive/config/"):
            require(isinstance(entry, list) and all(isinstance(item, dict)
                    and item.get("tls_group") == "X25519MLKEM768" for item in entry),
                    "unapproved custody transport")
        else:
            check_config(path, entry)


def check_manifest(path, data):
    if path == "Cargo.toml":
        require(data["workspace"]["dependencies"]["argon2"] ==
                {"version": "=0.5.3", "default-features": False, "features": ["zeroize"]},
                "unapproved Argon2 package")
    if path in {IAM + "infra/Cargo.toml", "services/WorkConnect/infra/Cargo.toml"}:
        require(data["dependencies"].get("password-kdf") == {"path": "../../../crates/password-kdf"},
                "password KDF must be shared")
    for group in (data, *data.get("target", {}).values()):
        for name, spec in group.get("dependencies", {}).items():
            resolved = spec.get("package", name) if isinstance(spec, dict) else name
            require(resolved.lower() != "des" and not FORBIDDEN.fullmatch(resolved)
                    and not EXPERIMENTAL.fullmatch(resolved),
                    "unapproved primitive dependency")
            if resolved == "argon2":
                require(path == "crates/password-kdf/Cargo.toml" and spec == {"workspace": True},
                        "Argon2 dependency outside the password boundary")


def check_source(path, text):
    require(not FORBIDDEN.search(text) and not DES.search(text), "unapproved primitive")
    require(not EXPERIMENTAL.search(text), "unqualified algorithm outside the laboratory")
    if re.search(r"\bsha[-_]?1\b|\bHMAC_SHA1", text, re.I):
        require(path in OTP, "SHA-1 outside the TOTP compatibility boundary")
    for name in re.findall(r"\bAlgorithm\s*::\s*(\w+)", text):
        require(name in ALGORITHMS.get(path, set()), "algorithm outside its adapter")
    for cipher in re.findall(r"\bAES_\d+_\w+", text):
        require(path in AUTHENTICATED_ENCRYPTION and cipher == "AES_256_GCM",
                "unapproved data protection algorithm")
    if re.search(r"\b(?:Argon2|argon2)\s*::|\buse\s+argon2\b", text):
        require(path == KDF, "Argon2 outside the fixed derivation")
    if path == KDF:
        for key, expected in PARAMETERS.items():
            found = re.findall(rf"pub\s+const\s+{key}\s*:\s*(?:u32|usize)\s*=\s*([0-9_]+)\s*;", text)
            require(len(found) == 1 and int(found[0]) == expected, "changed password cost, salt or output size")
        # A corresponding reference implementation in the test module must
        # never satisfy a required production setting.
        compact = re.sub(r"\s+", "", text.partition("#[cfg(test)]")[0])
        require(f'PROFILE:&str="{PROFILE}";' in compact
                and "Params::new(MEMORY_KIB,PASSES,LANES,Some(OUTPUT_BYTES))" in compact
                and "Argon2::new(Algorithm::Argon2id,Version::V0x13,params)" in compact
                and compact.count("Argon2::") == compact.count("Params::") == 1
                and ".hash_password_into_with_memory(" in compact, "incorrect installed password profile")
    if path == PROTECT:
        for action in ("hmac", "verify"):
            require(re.findall(rf'"/v1/transit/{action}/[^"]+"', text)
                    == [f'"/v1/transit/{action}/iam-password/sha2-512"'], "incorrect verifier purpose or MAC")
    if path in {PROTECT, HIVE_TRANSIT}:
        require("transit_transport::client(" in text and "Client::builder" not in text
                and "Client::new" not in text, "missing common private-root transport")
    if path == TRANSPORT:
        compact = re.sub(r"\s+", "", text.partition("#[cfg(test)]")[0])
        required = ('BASELINE:&str="X25519MLKEM768";', "group!=BASELINE", "RootCertStore::empty()",
                    "provider.kx_groups=vec![kx_group::X25519MLKEM768];",
                    "provider.cipher_suites=vec![cipher_suite::TLS13_AES_256_GCM_SHA384];",
                    ".with_protocol_versions(&[&TLS13])", ".use_preconfigured_tls(tls)", ".https_only(true)",
                    ".no_proxy()", ".redirect(redirect::Policy::none())", ".retry(reqwest::retry::never())")
        require(all(fragment in compact for fragment in required) and "danger_accept" not in compact
                and compact.count(".kx_groups") == 1 and compact.count(".cipher_suites") == 1,
                "Transit transport policy")
    if path == RECORD:
        require("user.as_bytes()" in text and "raw.len() > 255" in text and "$oodhive-v1$" in text,
                "verifier record binding")


def check(path, text):
    if path.endswith(".toml"):
        data = tomllib.loads(text)
        if path.endswith("Cargo.toml"):
            check_manifest(path, data)
        else:
            if path in {IAM + "config/example.toml", IAM + "config/test.toml"}:
                require("password_verifier" in data, "missing explicit verifier")
            check_config(path, data)
    else:
        check_source(path, text)


def main():
    files = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard",
                                     "--", "crates", "services", "runtime", "workers", "web/src", "Cargo.toml"],
                                    cwd=ROOT).decode("utf-8").split("\0")
    examined = set()
    errors = 0
    for path in sorted(set(files)):
        fixture = re.search(r"(?:^|[/.])(?:tests?|fixtures?|spec|benches)(?:[/.]|$)", path)
        if not path.endswith((".rs", ".toml", ".ts", ".tsx")) or (fixture and not path.endswith("/config/test.toml")):
            continue
        file = ROOT / path
        try:
            require(file.is_file() and not file.is_symlink() and file.resolve().is_relative_to(ROOT),
                    "missing or linked input")
            check(path, file.read_text(encoding="utf-8-sig"))
            examined.add(path)
        except (OSError, ValueError, TypeError, KeyError, AttributeError) as error:
            reason = str(error) if isinstance(error, Rejected) else "invalid policy input"
            print(f"{ascii(path)}: {reason}", file=sys.stderr)
            errors += 1
    if errors or not REQUIRED <= examined:
        raise SystemExit("Cryptography policy v1 refused the candidate")
    print(f"Cryptography policy v1: {len(examined)} first-party inputs accepted")


if __name__ == "__main__":
    main()
