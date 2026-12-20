"""Disposable session lookup fixture; private data travels only over the local TLS connection and child pipe."""
import base64
from contextlib import contextmanager
import json
import secrets
import sys
import time

from measure import ROOT, percentiles

sys.path.insert(0, str(ROOT / "ops/tests"))
from custody.openbao import FixtureError, require, temporary_authority

KEY = "session-lookup"
PATH = "transit/hmac/" + KEY + "/sha2-512"


def permission(provider, allowed):
    permission_name = "update" if allowed else "deny"
    policy = f'path "{PATH}" {{ capabilities = ["{permission_name}"] }}\n'
    provider.request("PUT", "sys/policies/acl/session-index", {"policy": policy})


def provision(provider):
    provider.request("POST", "transit/keys/" + KEY, {
        "type": "hmac", "key_size": 64, "exportable": False, "allow_plaintext_backup": False,
        "deletion_allowed": False,
    })
    permission(provider, True)
    auth = provider.request("POST", "auth/token/create", {
        "policies": ["session-index"], "no_default_policy": True, "renewable": False, "ttl": "15m",
    })
    metadata = provider.metadata(KEY, None)
    require(metadata["type"] == "hmac" and metadata["name"] == KEY and metadata["key_size"] == 64
            and metadata["latest_version"] == 1 and not metadata["exportable"]
            and not metadata["allow_plaintext_backup"] and not metadata["deletion_allowed"],
            "unexpected lookup policy")
    return auth["auth"]["client_token"]


def request(reference, version):
    message = b"oodhive:lab:session-lookup:v1\0" + version.to_bytes(4, "big") + reference
    return {"input": base64.b64encode(message).decode("ascii"), "key_version": version}


def lookup(provider, token, reference, version):
    body = request(reference, version)
    start = time.perf_counter_ns()
    result = provider.request("POST", PATH, body, token=token)
    elapsed = time.perf_counter_ns() - start
    tag = result["data"]["hmac"]
    require(tag.startswith((f"bao:v{version}:", f"vault:v{version}:")), "lookup version")
    index = base64.b64decode(tag.split(":")[-1], validate=True)
    require(len(index) == 64, "lookup width")
    return index, elapsed


def samples(provider, token, size):
    require(size in (32, 64), "reference length")
    observations = []
    indices = []
    for _ in range(11):
        reference = base64.urlsafe_b64encode(secrets.token_bytes(size)).rstrip(b"=")
        first, elapsed = lookup(provider, token, reference, 1)
        second, repeated = lookup(provider, token, reference, 1)
        require(secrets.compare_digest(first, second) and first not in indices, "lookup correlation")
        indices.append(first)
        observations.extend((elapsed, repeated))
    require(len(reference) == (43 if size == 32 else 86), "reference encoding")
    return b"".join(indices), reference, {
        "reference_bytes": size, "encoded_bytes": len(reference), "cold_ns": observations[0],
        "warm": percentiles(observations[1:]), "lookup_ns": observations,
    }


def rollover(provider, token, reference):
    first, _ = lookup(provider, token, reference, 1)
    provider.rotate(KEY)
    next_id, _ = lookup(provider, token, reference, 2)
    during, _ = lookup(provider, token, reference, 1)
    require(secrets.compare_digest(during, first) and not secrets.compare_digest(next_id, first),
            "lookup overlap")
    permission(provider, False)
    provider.request("POST", PATH, request(reference, 2), token=token, status=(403,))
    permission(provider, True)
    provider.request("POST", f"transit/keys/{KEY}/config",
                     {"min_encryption_version": 2, "min_decryption_version": 2})
    provider.request("POST", PATH, request(reference, 1), token=token, status=(400,))
    active, _ = lookup(provider, token, reference, 2)
    require(secrets.compare_digest(active, next_id), "current lookup after retirement")


@contextmanager
def experiment():
    with temporary_authority() as (provider, _, _):
        token = provision(provider)
        first, reference, small = samples(provider, token, 32)
        second, _, large = samples(provider, token, 64)
        summary = {"lookup": [small, large], "provider": "OpenBao 2.6.2"}
        yield (first, second), summary
        rollover(provider, token, reference)
        summary.update(overlap=True, refusal=True, retirement=True)


if __name__ == "__main__":
    try:
        with experiment() as (_, summary):
            pass
        print(json.dumps(summary))
    except FixtureError as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
    except Exception:
        print("session fixture unavailable", file=sys.stderr)
        sys.exit(1)
