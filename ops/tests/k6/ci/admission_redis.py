"""Run-owned Redis 7.2.7 TLS + per-service ACL bootstrap for shared admission."""

import json
import re
import secrets

from binaries import require
from runtime import NS

REDIS_HOST = f"redis.{NS}.svc.cluster.local"
REDIS_URL = f"rediss://{REDIS_HOST}:6379"
SERVICES = ("iam", "ext-authz", "hive", "manifesto")
AUTHZ_SERVICES = ("hive", "manifesto")
ENV_PREFIX = {
    "iam": "IAM",
    "ext-authz": "EXT_AUTHZ",
    "hive": "HIVE",
    "manifesto": "MANIFESTO",
}
MOUNT_PATH = "/app/admission"
AUTHZ_MOUNT_PATH = "/app/authz"
CA_PATH = "/app/certs/ca.crt"
ACL_DIR = "/etc/redis-acl"


def env_vars(service):
    """Return the four fail-closed admission env entries for one service."""
    require(service in ENV_PREFIX, "E2E_ADMISSION_SERVICE")
    prefix = ENV_PREFIX[service]
    return [
        {"name": f"{prefix}_ADMISSION_REDIS_URL", "value": REDIS_URL},
        {"name": f"{prefix}_ADMISSION_REDIS_PASSWORD_FILE", "value": f"{MOUNT_PATH}/password"},
        {"name": f"{prefix}_ADMISSION_KEY_FILE", "value": f"{MOUNT_PATH}/key"},
        {"name": f"{prefix}_ADMISSION_REDIS_CA_FILE", "value": CA_PATH},
    ]


def volume_mount():
    return {"name": "admission", "mountPath": MOUNT_PATH, "readOnly": True}


def volume(secret_name):
    return {
        "name": "admission",
        "secret": {
            "secretName": secret_name,
            "defaultMode": 0o440,
            "items": [
                {"key": "password", "path": "password"},
                {"key": "key", "path": "key"},
            ],
        },
    }


def authz_volume_mount():
    return {"name": "authz", "mountPath": AUTHZ_MOUNT_PATH, "readOnly": True}


def authz_volume(secret_name):
    return {
        "name": "authz",
        "secret": {
            "secretName": secret_name,
            "defaultMode": 0o440,
            "items": [{"key": "password", "path": "password"}],
        },
    }


def _fresh_digest_key():
    key = secrets.token_bytes(32)
    require(len(key) == 32 and any(key), "E2E_ADMISSION_KEY")
    return key


class AdmissionRedis:
    """Least-privilege Redis 7.2.7 ACLs and per-service secrets for one run."""

    def __init__(self, run_id):
        require(isinstance(run_id, str) and re.fullmatch(r"[0-9a-f]{32}", run_id), "E2E_ADMISSION_RUN_ID")
        self.run_id = run_id
        self.name = "k6-" + run_id
        self.probe_password = secrets.token_hex(32)
        self.passwords = {service: secrets.token_hex(32) for service in SERVICES}
        self.authz_passwords = {service: secrets.token_hex(32) for service in AUTHZ_SERVICES}
        self.keys = {service: _fresh_digest_key() for service in SERVICES}
        all_passwords = {
            self.probe_password,
            *self.passwords.values(),
            *self.authz_passwords.values(),
        }
        require(len(all_passwords) == len(SERVICES) + len(AUTHZ_SERVICES) + 1, "E2E_ADMISSION_PASSWORDS")

    def acl_text(self):
        lines = [
            "user default off",
            f"user probe on >{self.probe_password} resetkeys resetchannels -@all +hello +ping",
        ]
        for service in SERVICES:
            password = self.passwords[service]
            lines.append(
                f"user admission-{service} on >{password} resetkeys "
                f"~admission:v1:{{{service}}}:* resetchannels "
                "-@all +hello +ping +eval +evalsha +get +pttl +set"
            )
        lines.append(
            f"user authz-hive on >{self.authz_passwords['hive']} resetkeys resetchannels "
            "&authz:v1:wake:hive -@all +hello +ping +publish +subscribe +unsubscribe"
        )
        lines.append(
            f"user authz-manifesto on >{self.authz_passwords['manifesto']} resetkeys resetchannels "
            "&authz:v1:wake:hive &authz:v1:wake:manifesto -@all +hello +ping +publish +subscribe +unsubscribe"
        )
        return "\n".join(lines) + "\n"

    def redis_options(self, item):
        """Harden rendered kind-minimal Redis objects before creating them."""
        name = item["metadata"]["name"]
        if name == "kind-local-redis-tls" and item["kind"] == "ConfigMap":
            conf = item["data"]["redis.conf"]
            require(
                "protected-mode yes" in conf or "protected-mode no" in conf,
                "E2E_REDIS_CONFIG_BASELINE",
            )
            hardened = conf.replace("protected-mode no", "protected-mode yes", 1)
            if not hardened.endswith("\n"):
                hardened += "\n"
            for directive in (
                "maxmemory 128mb",
                "maxmemory-policy noeviction",
                f"aclfile {ACL_DIR}/users.acl",
            ):
                if directive not in hardened.splitlines():
                    hardened += directive + "\n"
            item["data"]["redis.conf"] = hardened
        elif name == "redis" and item["kind"] == "Deployment":
            pod = item["spec"]["template"]["spec"]
            redis, = [c for c in pod["containers"] if c["name"] == "redis"]
            acl_secret = f"{self.name}-redis-acl"
            auth_entry = {
                "name": "REDISCLI_AUTH",
                "valueFrom": {"secretKeyRef": {"name": acl_secret, "key": "probe-password"}},
            }
            env = redis.setdefault("env", [])
            replaced_env = False
            for idx, entry in enumerate(env):
                if entry.get("name") == "REDISCLI_AUTH":
                    env[idx] = auth_entry
                    replaced_env = True
                    break
            if not replaced_env:
                env.append(auth_entry)
            mounts = redis.setdefault("volumeMounts", [])
            acl_mount = {"name": "acl", "mountPath": ACL_DIR, "readOnly": True}
            if not any(m.get("name") == "acl" for m in mounts):
                mounts.append(acl_mount)
            acl_vol = {
                "name": "acl",
                "secret": {
                    "secretName": acl_secret,
                    "defaultMode": 0o440,
                    "items": [{"key": "users.acl", "path": "users.acl"}],
                },
            }
            volumes = pod.setdefault("volumes", [])
            replaced_vol = False
            for idx, vol in enumerate(volumes):
                if vol.get("name") == "acl":
                    volumes[idx] = acl_vol
                    replaced_vol = True
                    break
            if not replaced_vol:
                volumes.append(acl_vol)
            probe_cmd = redis["readinessProbe"]["exec"]["command"]
            require("--raw PING" in probe_cmd[-1], "E2E_REDIS_PROBE_BASELINE")
            if "--user probe --raw PING" not in probe_cmd[-1]:
                probe_cmd[-1] = probe_cmd[-1].replace("--raw PING", "--user probe --raw PING", 1)

    def provision(self, campaign):
        """Create the ACL secret and four disjoint per-service secrets."""
        campaign.secret(
            f"{self.name}-redis-acl",
            {"users.acl": self.acl_text(), "probe-password": self.probe_password},
        )
        for service in SERVICES:
            campaign.secret(
                f"{self.name}-admission-{service}",
                {"password": self.passwords[service], "key": self.keys[service]},
            )
        for service in AUTHZ_SERVICES:
            campaign.secret(
                f"{self.name}-authz-{service}",
                {"password": self.authz_passwords[service]},
            )

    def rotate_window_secret(self, campaign, service, suffix):
        """Create a fresh HMAC key secret for an isolated qualification window."""
        require(service in SERVICES and re.fullmatch(r"[a-z0-9-]{1,16}", suffix), "E2E_ADMISSION_ROTATE")
        secret_name = f"{self.name}-admission-{service}-{suffix}"
        campaign.secret(
            secret_name,
            {"password": self.passwords[service], "key": _fresh_digest_key()},
        )
        return secret_name


def patch_window_deployment(campaign, deployment_name, container_name, old_secret, new_secret, env_name, env_value):
    """Atomically switch one deployment's admission key secret and limit override."""
    receipt = campaign.receipt("Deployment", deployment_name)
    raw = campaign.r.k([
        "get", "deployment", deployment_name,
        "-o", "jsonpath={.spec.template.spec.volumes}",
    ])
    volumes = json.loads(raw.decode("utf-8"))
    matches = [idx for idx, item in enumerate(volumes) if item.get("name") == "admission"]
    require(len(matches) == 1, "E2E_ADMISSION_VOLUME_MISSING")
    vol_idx = matches[0]
    patch = [
        {"op": "test", "path": "/metadata/uid", "value": receipt["uid"]},
        {"op": "test", "path": "/spec/template/spec/containers/0/name", "value": container_name},
        {"op": "test", "path": f"/spec/template/spec/volumes/{vol_idx}/name", "value": "admission"},
        {"op": "test", "path": f"/spec/template/spec/volumes/{vol_idx}/secret/secretName", "value": old_secret},
        {"op": "replace", "path": f"/spec/template/spec/volumes/{vol_idx}/secret/secretName", "value": new_secret},
        {"op": "add", "path": "/spec/template/spec/containers/0/env/-",
         "value": {"name": env_name, "value": str(env_value)}},
    ]
    campaign.r.k([
        "patch", "deployment", deployment_name,
        "--type=json", "-p", json.dumps(patch), "-o", "name",
    ])
