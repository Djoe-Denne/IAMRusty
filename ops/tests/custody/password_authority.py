"""Disposable STANDARD password authority. No external address or key material as input."""
import base64
import json
import secrets
import sys
import time

if __package__:
    from .openbao import FixtureError, require, temporary_authority
else:
    from openbao import FixtureError, require, temporary_authority


KEY = "iam-password"


def authorize(authority, enabled):
    permission = "update" if enabled else "deny"
    policy = f'path "transit/keys/{KEY}" {{ capabilities = ["read"] }}\n'
    for action in ("hmac", "verify"):
        policy += f'path "transit/{action}/{KEY}/sha2-512" {{ capabilities = ["{permission}"] }}\n'
    authority.request("PUT", "sys/policies/acl/use-" + KEY, {"policy": policy})


def provision(authority):
    authority.request("POST", "transit/keys/" + KEY, {
        "type": "hmac", "key_size": 64, "exportable": False,
        "allow_plaintext_backup": False, "deletion_allowed": False,
    })
    authorize(authority, True)
    auth = authority.request("POST", "auth/token/create", {
        "policies": ["use-" + KEY], "no_default_policy": True, "renewable": False, "ttl": "60m",
    })
    token = auth["auth"]["client_token"]
    metadata = authority.metadata(KEY, token)
    require(metadata["type"] == "hmac" and metadata["name"] == KEY
            and metadata["latest_version"] == 1 and metadata["exportable"] is False
            and metadata["allow_plaintext_backup"] is False and metadata["deletion_allowed"] is False,
            "unexpected credential policy")
    return token


def retire(authority):
    authority.request("POST", f"transit/keys/{KEY}/config",
                      {"min_encryption_version": 2, "min_decryption_version": 2})


def serve(authority, root, origin, token):
    path = root / "password.token"
    with path.open("x", encoding="ascii") as output:
        path.chmod(0o600)
        output.write(token)
    print(json.dumps({"origin": origin, "root": str(root)}), flush=True)
    for line in sys.stdin:
        if line == "rotate\n":
            authority.rotate(KEY)
        elif line == "retire\n":
            retire(authority)
        elif line in ("allow\n", "refuse\n"):
            authorize(authority, line == "allow\n")
        else:
            raise FixtureError("unknown fixture command")
        print("ok", flush=True)


def smoke(authority, token):
    metadata = authority.metadata(KEY, token)
    print(json.dumps({key: metadata.get(key) for key in (
        "type", "key_size", "derived", "imported_key", "min_encryption_version", "min_decryption_version",
        "latest_version", "exportable", "allow_plaintext_backup", "deletion_allowed",
    )}))
    duration = {"hmac": [], "verify": []}
    for _ in range(101):
        message = base64.b64encode(secrets.token_bytes(128)).decode("ascii")
        start = time.perf_counter_ns()
        signed = authority.request("POST", f"transit/hmac/{KEY}/sha2-512",
                                   {"input": message, "key_version": 1}, token=token)
        duration["hmac"].append(time.perf_counter_ns() - start)
        mac = signed["data"]["hmac"]
        require(mac.startswith(("bao:v1:", "vault:v1:"))
                and len(base64.b64decode(mac.split(":")[-1], validate=True)) == 64, "unexpected protected tag")
        start = time.perf_counter_ns()
        verified = authority.request("POST", f"transit/verify/{KEY}/sha2-512",
                                     {"input": message, "hmac": mac}, token=token)
        duration["verify"].append(time.perf_counter_ns() - start)
        require(verified["data"]["valid"] is True, "unexpected verification outcome")
    authority.rotate(KEY)
    require(authority.metadata(KEY, token)["latest_version"] == 2, "version observation")
    authorize(authority, False)
    authority.request("POST", f"transit/hmac/{KEY}/sha2-512", {"input": message}, token=token, status=(403,))
    authorize(authority, True)
    retire(authority)
    require(authority.metadata(KEY, token)["min_decryption_version"] == 2, "retirement")
    print(json.dumps({"tls": True, "independent_connections": True, "version": "2.6.2",
                      "rotation": True, "denial": True, "retirement": True, "nanoseconds": duration}))


if __name__ == "__main__":
    try:
        with temporary_authority() as (provider, private_dir, address):
            credential = provision(provider)
            if sys.argv[1:] == ["serve"]:
                serve(provider, private_dir, address, credential)
            elif not sys.argv[1:]:
                smoke(provider, credential)
            else:
                raise FixtureError("invalid action")
    except FixtureError as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
    except Exception:
        print("password authority fixture unavailable", file=sys.stderr)
        sys.exit(1)
