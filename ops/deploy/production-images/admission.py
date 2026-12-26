"""Render and compare offline workload projections. No API or signature client."""

import copy
import json
from pathlib import Path
import re


POLICY = json.loads(Path(__file__).with_name("admission.json").read_text(encoding="utf-8"))
TARGETS = POLICY["targets"]


def _read_only_inputs(name, job):
    """Mount bindings and values belong to the eventual owner-approved profile."""
    paths = {"trust": "/app/trust"}
    env = {"SSL_CERT_FILE": "/app/trust/ca-bundle.crt", "SSL_CERT_DIR": "/etc/ssl/certs"}
    if not job:
        paths.update({"certs": "/app/certs", "openbao-ca": "/run/openbao-ca"})
        env["RUN_ENV"] = "production"
        if name != "ext-authz":
            paths["config"] = "/app/config"
        if name in {"iam", "hive", "telegraph", "manifesto"}:
            prefix = name.upper()
            env.update({
                f"{prefix}_SERVER__PORT": "0",
                f"{prefix}_SERVER__TLS_ENABLED": "true",
                f"{prefix}_SERVER__TLS_PORT": "8443",
                f"{prefix}_SERVER__TLS_REQUIRE_CLIENT_CERT": "true",
                f"{prefix}_SERVER__TLS_CERT_PATH": f"/app/certs/{name}-service.crt",
                f"{prefix}_SERVER__TLS_KEY_PATH": f"/app/certs/{name}-service.key",
                f"{prefix}_SERVER__TLS_CLIENT_CA_PATH": "/app/certs/ca.crt",
                f"{prefix}_AUTH__MESH__TRUSTED_GATEWAY_SAN": "envoy-mesh",
            })
        if name in {"iam", "monolith"}:
            paths.update({"iam-totp": "/run/iam-totp", "iam-verifier": "/run/iam-verifier"})
            env["IAM_TOTP_KEY_FILE"] = "/run/iam-totp/key"
        if name in {"hive", "monolith"}:
            paths["hive-external-link"] = "/run/hive-external-link"
            env["HIVE_EXTERNAL_LINK_KEY_FILE"] = "/run/hive-external-link/key"
        if name == "lazaret":
            paths["identity-ca"] = "/app/identity-ca"
            env.update(LAZARET_SERVER__TLS_ENABLED="true", LAZARET_SERVER__TLS_PORT="8080",
                       LAZARET_SERVER__PORT="8080",
                       LAZARET_SERVER__TLS_CERT_PATH="/app/certs/server.crt",
                       LAZARET_SERVER__TLS_KEY_PATH="/app/certs/server.key",
                       LAZARET_SERVER__TLS_CLIENT_CA_PATH="/app/identity-ca/ca.crt",
                       LAZARET_IDENTITY__CA_CERT_PEM_PATH="/app/identity-ca/ca.crt",
                       LAZARET_IDENTITY__CA_KEY_PEM_PATH="/app/identity-ca/ca.key")
        if name == "oauth":
            paths["oauth-openbao"] = "/run/oauth-openbao"
        if name == "monolith":
            env["OODHIVE_TLS_ENABLED"] = "true"
        if name == "web":
            env.update(
                AIFORALL_WEB_TLS_CERT_PATH="/app/certs/web.crt",
                AIFORALL_WEB_TLS_KEY_PATH="/app/certs/web.key",
                AIFORALL_WEB_TLS_CLIENT_CA_PATH="/app/certs/ca.crt",
            )
        if name == "ext-authz":
            env.update(EXT_AUTHZ_TLS_CERT="/app/certs/ext-authz.crt",
                       EXT_AUTHZ_TLS_KEY="/app/certs/ext-authz.key", EXT_AUTHZ_TLS_CA="/app/certs/ca.crt")
    return {
        "env": [{"name": key, "value": value} for key, value in env.items()],
        "volumeMounts": [{"name": key, "mountPath": value, "readOnly": True} for key, value in paths.items()],
    }


def _external_check(name, profile):
    # A kubelet HTTPS httpGet skips server certificate verification. Keep the
    # gate closed until an independent verifier reports this exact Pod ready.
    service = profile.get("service", name)
    check = {
        **POLICY["externalReadiness"],
        "serverName": service + ".{namespace}.svc.{clusterDomain}",
        "caFile": "/app/identity-ca/ca.crt" if name == "lazaret" else "/app/certs/ca.crt",
        "port": profile["port"], "path": profile["path"], "status": profile.get("status", 200),
    }
    if profile["mtls"]:
        check.update(clientCertificate="/app/certs/mesh-client.crt", clientKey="/app/certs/mesh-client.key")
    return check


def render(name, image=None):
    """Return a security projection with no namespace, volume sources or release values."""
    profile = TARGETS[name]
    job = profile.get("job", False)
    uid = profile["uid"]
    security = {**POLICY["securityContext"], "runAsUser": uid, "runAsGroup": uid}
    container = {
        "name": name, "image": image,
        "securityContext": {**security, **POLICY["containerSecurityContext"]},
    }
    pod = {
        "automountServiceAccountToken": False,
        "enableServiceLinks": False,
        "restartPolicy": "Never" if job else "Always",
        "securityContext": {**security, "fsGroup": uid},
        "containers": [container],
    }
    result = {"role": "Job" if job else "Deployment", "podSpec": pod}
    container.update(_read_only_inputs(name, job))
    if "port" in profile:
        check = _external_check(name, profile)
        result["externalReadiness"] = check
        pod["readinessGates"] = [{"conditionType": check["conditionType"]}]
    return copy.deepcopy(result)


def _same_json(actual, expected):
    # Python equality alone treats 1 as true and 0 as false.
    return json.dumps(actual, allow_nan=False, sort_keys=True) == json.dumps(expected, sort_keys=True)


def matches_fixture(name, request, evidence, authority=None):
    """Compare a projected request with independent synthetic verifier output.

    Only reserved .invalid fixtures can match. A match conveys no release
    authority. Verification evidence must never come from the workload.
    """
    if (POLICY["mode"] != "offline-fixture" or POLICY["releaseAuthority"] is not None
            or POLICY["failurePolicy"] != "Fail" or not isinstance(name, str) or name not in TARGETS
            or not isinstance(authority, dict) or set(authority) != {"repository", "identity", "issuer"}):
        return False
    try:
        repo = authority["repository"]
        if not re.fullmatch(r"[a-z0-9-]+\.invalid/" + re.escape(name), repo):
            return False
        if not re.fullmatch(r"https://[a-z0-9-]+\.invalid", authority["issuer"]):
            return False
        if not re.fullmatch(r"https://[a-z0-9-]+\.invalid/[\w./-]+", authority["identity"]):
            return False
        ref = request["podSpec"]["containers"][0]["image"]
        if not re.fullmatch(re.escape(repo) + r"@sha256:[0-9a-f]{64}", ref):
            return False
        verification = POLICY["verification"]
        expected = {
            "identity": authority["identity"], "issuer": authority["issuer"],
            **dict.fromkeys(verification["requiredClaims"], True),
            **dict.fromkeys(verification["boundSubjects"], ref),
        }
        return (verification["verifier"] == "cosign-keyless"
                and _same_json(evidence, expected) and _same_json(request, render(name, ref)))
    except (KeyError, IndexError, TypeError, ValueError, RecursionError):
        return False


if __name__ == "__main__":
    print(json.dumps({name: render(name) for name in TARGETS}, indent=2, sort_keys=True))
