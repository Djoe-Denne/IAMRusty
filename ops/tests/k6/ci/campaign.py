"""Hosted Ubuntu parent for the disposable backend k6 campaign, no Cargo."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from functools import partial
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import time
import urllib.parse
import urllib.error
import urllib.request
import ssl
import uuid

import yaml

from artifacts import premerge_job
import admission_redis
from binaries import RECOVERY_ROLE, ROLES, ROOT, Refused, command, require, sha, strict_json
import browser as browser_profile
import campaign_browser
import evidence
import inputs
import late_check
import pki
import recovery_mesh
import smtp_mailbox
from runtime import Runtime, NS, hosted, write_json
from browser_recovery import (
    IAM_DOWNSTREAM_COUNTER, SUBSCRIBER_EPOCHS,
    apply_waits_for_epoch_write, epoch_apply_paused, wait_for,
)
from session_replica import SessionReplica

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
from safety import Child, Rejected, child_environment, new_output, private_path, same

HERE = Path(__file__).resolve().parent
BROWSER_SIGNUP_CASE = "auth-browser-signup-setup"
BROWSER_RECOVERY_CASE = "auth-browser-recovery-cutoff"
BROWSER_BINDING_CASE = "auth-browser-password-binding"
SHARED_NAT_ADMISSION_CASE = "auth-shared-nat-admission"
INSTANT_REVOCATION_CASE = "auth-instant-revocation"
ACCOUNT_LIFECYCLE_CASE = "auth-account-lifecycle"
WORK_ORGANIZATIONS = "auth-work-organizations"
PROFILE_REQUEST_CASE = "auth-profile-email-request"
PROFILE_CONFIRM_CASE = "auth-profile-email-confirm"
PROFILE_CASES = (PROFILE_REQUEST_CASE, PROFILE_CONFIRM_CASE)
INVITATION_CREATE = "auth-invitation-create"
INVITATION_ACCEPT = "auth-invitation-accept"
INVITATION_CASES = (INVITATION_CREATE, INVITATION_ACCEPT)
DELIVERY_INPUTS = {
    PROFILE_CONFIRM_CASE: ("profile-confirmation.json", "K6_PROFILE_CONFIRMATION_FILE"),
    BROWSER_RECOVERY_CASE: ("browser-recovery.json", "K6_BROWSER_RECOVERY_FILE"),
    INVITATION_ACCEPT: ("invitation-delivery.json", "K6_INVITATION_DELIVERY_FILE"),
}
BROWSER_PASSWORD_CASES = {
    "auth-browser-totp": "totp",
    BROWSER_BINDING_CASE: "binding",
    "auth-browser-logout": "logout",
    BROWSER_RECOVERY_CASE: "recovery",
}
LINK_PROFILES = ("attested", "false", "omitted")
BROWSER_SIGNUP_ACCOUNTS = BROWSER_PASSWORD_CASES | {
    f"owner-{profile}": f"link_{profile}" for profile in LINK_PROFILES
}
SHARDS = (
    "transport-oauth",
    "browser-account",
    "browser-protection",
    "enterprise-custody",
    "enterprise-ldap",
    "enterprise-ad",
    "account-lifecycle",
)
SHARD_ASSIGNMENTS = {
    "transport-oauth": frozenset((
        "iam-health",
        "auth-envoy-san-good",
        "auth-envoy-san-bad",
        "auth-envoy-san-restored",
        "edge-request-limits",
        "auth-oauth-browser",
        evidence.WORK_CONNECT_CASE,
    )),
    "browser-account": frozenset((
        BROWSER_SIGNUP_CASE,
        evidence.LINK_EMAIL_CASE,
        *PROFILE_CASES,
        "iam-request-shape",
    )),
    "browser-protection": frozenset((
        "auth-browser-totp",
        BROWSER_BINDING_CASE,
        BROWSER_RECOVERY_CASE,
        SHARED_NAT_ADMISSION_CASE,
    )),
    "enterprise-custody": frozenset((
        "auth-browser-logout",
        WORK_ORGANIZATIONS,
        evidence.CUSTODY_CASE,
        INSTANT_REVOCATION_CASE,
    )),
    "enterprise-ldap": frozenset((
        evidence.LDAP_CASE,
    )),
    "enterprise-ad": frozenset((evidence.AD_CASE,)),
    "account-lifecycle": frozenset((ACCOUNT_LIFECYCLE_CASE,)),
}
COMPANION_MESH_CASES = frozenset((
    "auth-browser-logout",
    WORK_ORGANIZATIONS,
    evidence.CUSTODY_CASE,
    INSTANT_REVOCATION_CASE,
    ACCOUNT_LIFECYCLE_CASE,
    evidence.LDAP_CASE,
    evidence.AD_CASE,
))
_ALL_ASSIGNED_CASES = frozenset().union(*SHARD_ASSIGNMENTS.values())


def shard_cases(catalog, shard=None):
    if shard is None:
        return list(catalog)
    require(shard in SHARDS, "E2E_UNKNOWN_SHARD")
    assigned = SHARD_ASSIGNMENTS[shard]
    if shard == "transport-oauth":
        return [case for case in catalog if case in assigned or case not in _ALL_ASSIGNED_CASES]
    return [case for case in catalog if case in assigned]


def shard_needs_companions(catalog, shard=None):
    return any(case in COMPANION_MESH_CASES or case in INVITATION_CASES for case in shard_cases(catalog, shard))


def shard_needs_mail(catalog, shard=None):
    dependent = {BROWSER_SIGNUP_CASE, *BROWSER_PASSWORD_CASES, SHARED_NAT_ADMISSION_CASE,
                 evidence.LINK_EMAIL_CASE, *PROFILE_CASES, *INVITATION_CASES, *COMPANION_MESH_CASES}
    return bool(dependent.intersection(shard_cases(catalog, shard)))


def shard_needs_browser(catalog, shard=None):
    return any(case in campaign_browser.CASES for case in shard_cases(catalog, shard))
RESERVED_FALLBACK = """
[session_fallback]
max_connections = 4
concurrency = 4
spacing_ms = 25
response_ms = 500
response_margin_ms = 35
checkout_ms = 75
statement_ms = 250
cleanup_ms = 75
"""
ERROR_COUNTERS = ("upstream_cx_connect_fail", "upstream_cx_connect_timeout", "ssl.fail_verify_san", "ssl.fail_verify_error")
STAT_FILTER = (r"^cluster\.((iam|ext_authz|browser_check)\.(upstream_rq_total|upstream_rq_5xx|upstream_cx_connect_fail"
               r"|upstream_cx_connect_timeout|ssl\.(handshake|fail_verify_san|fail_verify_error))"
               r"|(hive|manifesto|telegraph)\.upstream_rq_total)$")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, message, headers, newurl):
        return None


def iam_endpoint_ready(service, slices, pod, clusters):
    """Envoy resolves a ClusterIP Service; EndpointSlices bind it to the Pod."""
    routed = any(cluster.get("name") == "iam" and any(
        host.get("address", {}).get("socket_address", {}).get("address") == service["spec"]["clusterIP"]
        for host in cluster.get("host_statuses", [])) for cluster in clusters)
    selected = any(
        any(owner.get("kind") == "Service" and owner.get("uid") == service["metadata"]["uid"]
            for owner in item["metadata"].get("ownerReferences", []))
        and any(port.get("port") == 8443 for port in item.get("ports", []))
        and any(endpoint.get("conditions", {}).get("ready") is True
                and endpoint.get("targetRef", {}).get("uid") == pod["metadata"]["uid"]
                and pod["status"]["podIP"] in endpoint.get("addresses", [])
                for endpoint in item.get("endpoints", []))
        for item in slices)
    return routed and selected


def stimulus_environment(output, root, state, is_browser):
    env = child_environment(output)
    env.update(K6_RUN_ID=state["run_id"], K6_ORIGIN="https://127.0.0.1:18443",
               K6_CAMPAIGN_FILE=str(root / "private/target.json"),
               K6_SUMMARY_PATH=str(output / "private/summary.json"),
               SSL_CERT_FILE=str(root / "private/pki/ca-bundle.crt"))
    if is_browser:
        env.update(K6_BROWSER_EXECUTABLE_PATH=state["tools"]["chromium"]["path"],
                   K6_EXPECTED_BROWSER_VERSION=state["tools"]["chromium"]["version"],
                   K6_BROWSER_ARGS="enable-logging,log-level=2,log-file=" + str(output / "private/chromium.log"))
    return env


@contextmanager
def private_input(path, value):
    """Keep the one-time input only for the lifetime of the selected child."""
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as stream:
            json.dump(value, stream)
        yield str(path)
    finally:
        path.unlink()


def discard_delivery_inputs(root):
    """Recover a run interrupted before the parent's finally block."""
    for case, (name, _) in DELIVERY_INPUTS.items():
        path = root / "private/cases" / case / "private" / name
        require(path.resolve() == path and not path.is_symlink(), "E2E_MAIL_INPUT_SCOPE")
        path.unlink(missing_ok=True)


def read_failed_summary(path, run_id, case):
    try:
        if path.is_symlink() or path.parent.is_symlink():
            return {"summary_status": "invalid"}
        if not path.exists():
            return {"summary_status": "missing"}
        if not path.is_file():
            return {"summary_status": "invalid"}
        with path.open("rb") as stream:
            value = evidence.strict_json(stream.read(evidence.SUMMARY_LIMIT + 1))
        value = evidence.inspect_failed_summary(value, run_id, case)
        return {"summary_status": "captured", "failed_summary": value}
    except (OSError, evidence.EvidenceError):
        return {"summary_status": "invalid"}


def read_failure_statuses(path, run_id, case):
    """Read strictly bounded {declared_check: http_status_int} from a failing child."""
    try:
        if path.is_symlink() or path.parent.is_symlink() or not path.is_file():
            return None
        with path.open("rb") as stream:
            raw = stream.read(4097)
        if len(raw) > 4096:
            return None
        value = evidence.strict_json(raw)
        if (not isinstance(value, dict) or value.keys() != {"case", "run_id", "statuses"}
                or value["case"] != case or value["run_id"] != run_id
                or not isinstance(value["statuses"], dict) or not value["statuses"]
                or case not in evidence.CASES):
            return None
        declared = evidence.CASES[case][1]
        statuses = {}
        for name, code in value["statuses"].items():
            if name not in declared or type(code) is not int or not (code == 0 or 100 <= code <= 599):
                return None
            statuses[name] = code
        return statuses
    except (OSError, evidence.EvidenceError):
        return None


def read_response_receipt(path, run_id, case, fields):
    """Read one bounded, run-bound response receipt from a child."""
    try:
        if path.is_symlink() or path.parent.is_symlink() or not path.is_file():
            return None
        with path.open("rb") as stream:
            raw = stream.read(513)
        if len(raw) > 512:
            return None
        value = evidence.strict_json(raw)
        if (type(value) is not dict or set(value) != {"case", "run_id", "status"} | fields
                or value["case"] != case or value["run_id"] != run_id
                or type(value["status"]) is not int
                or (value["status"] != 0 and not 100 <= value["status"] <= 599)):
            return None
        return {key: value[key] for key in {"status"} | fields}
    except (OSError, evidence.EvidenceError):
        return None


def read_san_response(path, run_id, case):
    """Project only a bounded status and known IAM error category."""
    value = read_response_receipt(path, run_id, case, {"error"})
    if value is None or value["error"] not in (
        "other", "connector_not_configured", "state_encoding_failed", "invalid_state",
        "oauth_transaction_unavailable", "url_generation_failed", "invalid_url",
    ):
        return None
    return value


def read_domain_readiness(path, run_id):
    flags = {"initial_clean", "clean", "marker"}
    value = read_response_receipt(path, run_id, evidence.AD_CASE, flags | {"first"})
    if value is None or any(type(value[key]) is not bool for key in flags):
        return None
    if type(value["first"]) is not int or not 100 <= value["first"] <= 599:
        return None
    return value


def read_factor_logout_response(path, run_id, case):
    value = read_response_receipt(path, run_id, case, {"duration_ms", "no_store", "sets_cookie"})
    if (value is None or type(value["duration_ms"]) is not int or not 0 <= value["duration_ms"] <= 30_000
            or type(value["no_store"]) is not bool or type(value["sets_cookie"]) is not bool):
        return None
    return value


def read_cutoff_observation(path, run_id, case):
    """Keep only elapsed time, HTTP status and the two independent refusal checks."""
    times = ("confirmation_ms", "probe_start_ms", "probe_end_ms")
    flags = {"valid_proof", "edge_refused"}
    value = read_response_receipt(path, run_id, case, set(times) | flags)
    if value is None or any(type(value[key]) is not bool for key in flags):
        return None
    if any(type(value[key]) is not int or not 0 <= value[key] <= 55_000 for key in times):
        return None
    if not value["confirmation_ms"] <= value["probe_start_ms"] <= value["probe_end_ms"]:
        return None
    return value


def read_entry_observation(path, run_id, case):
    value = read_response_receipt(path, run_id, case, {"navigation", "expected_url"})
    outcomes = ("response", "timeout", "certificate", "connection", "protocol", "other",
                "refused", "reset", "closed", "empty")
    if value is None or value["navigation"] not in outcomes or type(value["expected_url"]) is not bool:
        return None
    return value


def read_editor_observation(path, run_id, case):
    flags = {"empty", "no_store", "tokenless", "content_free"}
    value = read_response_receipt(path, run_id, case, flags)
    if value is None or any(type(value[key]) is not bool for key in flags):
        return None
    return value


def read_oauth_logout_observation(path, run_id, case):
    """Project only the last bounded OAuth logout status and cache directive."""
    fields = {"phase", "no_store"}
    value = read_response_receipt(path, run_id, case, fields)
    if (value is None or value["phase"] not in ("origin", "final")
            or type(value["no_store"]) is not bool):
        return None
    return value


FAILURE_ERRORS = ("none", "aborted", "reset", "closed", "http2", "chunked", "timeout", "other")
REFUSAL_ALERTS = ("none", "work_rejected", "work_unlinked", "unavailable", "expired", "throttled", "other")


def read_revoked_mfa_observation(path, run_id, case):
    """Project only bounded booleans, counters and the observed status."""
    fields = {"alert", "started", "failed", "error", "single", "reason", "signed_out"}
    value = read_response_receipt(path, run_id, case, fields)
    if value is None:
        return None
    if (type(value["alert"]) is not bool or type(value["single"]) is not bool
            or type(value["reason"]) is not bool or type(value["signed_out"]) is not bool
            or type(value["started"]) is not int or not 0 <= value["started"] <= 10
            or type(value["failed"]) is not int or not 0 <= value["failed"] <= 10
            or type(value["error"]) is not str or value["error"] not in FAILURE_ERRORS):
        return None
    return value


def read_federation_observation(path, run_id, case):
    """Keep only closed observations of the latest federated Test navigation."""
    flags = {"oidc", "navigation", "code", "returned", "account"}
    statuses = {"authorize", "provider", "post", "finish", "enabled", "landing", "test", "start", "challenge", "guard"}
    value = read_response_receipt(path, run_id, case, flags | statuses | {"callbacks", "page", "review"})
    if value is None or any(type(value[key]) is not bool for key in flags):
        return None
    if type(value["callbacks"]) is not int or not 0 <= value["callbacks"] <= 10:
        return None
    if type(value["page"]) is not int or not 0 <= value["page"] <= 6:
        return None
    if type(value["review"]) is not int or not 0 <= value["review"] <= 9:
        return None
    if any(type(value[key]) is not int or (value[key] != 0 and not 100 <= value[key] <= 599)
           for key in statuses):
        return None
    return value


def read_refusal_observation(path, run_id, case):
    """Project the bounded challenge/complete diagnostic, never request data."""
    fields = {
        "attempt", "key", "ch_started", "ch_failed", "ch_finished", "ch_status",
        "co_started", "co_failed", "co_finished", "co_error", "co_alert", "early_fail",
        "oracle_status", "returned", "signed_out", "single", "envelope", "reason",
    }
    value = read_response_receipt(path, run_id, case, fields)
    if (value is None or type(value["attempt"]) is not str
            or value["attempt"] not in ("cancel", "unlinked", "same-name", "wrong-password", "disabled")
            or type(value["co_error"]) is not str or value["co_error"] not in FAILURE_ERRORS
            or type(value["co_alert"]) is not str or value["co_alert"] not in REFUSAL_ALERTS):
        return None
    for name in ("key", "early_fail", "returned", "signed_out", "single", "envelope", "reason"):
        if type(value[name]) is not bool:
            return None
    for name in ("ch_started", "ch_failed", "ch_finished",
                 "co_started", "co_failed", "co_finished"):
        if type(value[name]) is not int or not 0 <= value[name] <= 10:
            return None
    for name in ("status", "oracle_status", "ch_status"):
        if type(value[name]) is not int or (value[name] != 0 and not 100 <= value[name] <= 599):
            return None
    return value


def abandoned_saml(sql, database):
    """Two interrupted IdP navigations can leave only live, unapproved Lyra attempts."""
    witnessed = sql(
        "SELECT CASE WHEN count(*)=2 AND count(*) FILTER (WHERE "
        "payload::jsonb->'Pending'->'request'->>'client_id'='lyra' "
        "AND jsonb_typeof(payload::jsonb->'Pending'->'saml')='string' "
        "AND NOT (payload::jsonb ? 'Approved') AND expires_at>clock_timestamp() "
        "AND expires_at<=clock_timestamp()+interval '300 seconds')=2 THEN 2 ELSE -1 END "
        "FROM work_connect_proofs WHERE payload IS NOT NULL", database)
    require(witnessed == "2", "E2E_WORK_SAML_PENDING")
    return 2


def settled_work_proofs(sql, database):
    """Respect the original server deadline. Require real deletion even on an idle bridge."""
    seconds = sql(
        "SELECT CASE WHEN count(*)=0 THEN 0 WHEN count(*)<=2 AND count(*) FILTER (WHERE "
        "payload::jsonb->'Pending'->'request'->>'client_id'='lyra' "
        "AND jsonb_typeof(payload::jsonb->'Pending'->'saml')='string' "
        "AND NOT (payload::jsonb ? 'Approved'))=count(*) "
        "THEN greatest(0,ceil(extract(epoch FROM max(expires_at)-clock_timestamp())))::int "
        "ELSE -1 END FROM work_connect_proofs WHERE payload IS NOT NULL", database)
    require(seconds.isdecimal() and 0 <= int(seconds) <= 300, "E2E_WORK_PROOF_LIFETIME")
    if int(seconds):
        time.sleep(int(seconds))
    wait_for(lambda: sql("SELECT count(*) FROM work_connect_proofs WHERE payload IS NOT NULL",
                         database) == "0", "E2E_WORK_ABANDONED_PROOF", 15)
    return 0


class Campaign:
    def __init__(self, runtime):
        self.r = runtime
        self.root = runtime.directory
        self.state = runtime.state
        self.public = self.root / "public"
        self.mailbox = None

    def publish(self, name, value):
        require(re.fullmatch(r"[a-z0-9-]+\.json", name), "E2E_PUBLIC_FILE_NAME")
        write_json(self.public / name, value)

    def publish_case(self, case, value):
        """Only receiver-validated values may enter the upload directory."""
        value = evidence.accept_summary(json.dumps(value).encode(), self.state["run_id"], case, 0)
        directory = self.public / "cases"
        require(not directory.is_symlink(), "E2E_PUBLIC_CASE_DIRECTORY")
        directory.mkdir(mode=0o700, exist_ok=True)
        target = directory / (case + ".json")
        require(not target.exists() and not target.is_symlink(), "E2E_PUBLIC_CASE_COLLISION")
        write_json(target, value)

    def create(self, value):
        require(value["kind"] in {"Namespace", "Secret", "ConfigMap", "Deployment", "Service",
                                  "PersistentVolumeClaim", "NetworkPolicy", "Job"}, "E2E_RESOURCE_KIND")
        value = json.loads(json.dumps(value))
        metadata = value.setdefault("metadata", {})
        require("generateName" not in metadata and re.fullmatch(r"[a-z0-9][a-z0-9-]{0,62}", metadata["name"]), "E2E_RESOURCE_NAME")
        if value["kind"] == "Namespace":
            require(metadata["name"] == NS, "E2E_NAMESPACE")
        else:
            require(metadata.get("namespace", NS) == NS, "E2E_NAMESPACE")
            metadata["namespace"] = NS
        metadata.setdefault("labels", {})["aiforall.dev/k6-run"] = self.state["run_id"]
        self.state["stage"] = "create:" + value["kind"] + ":" + metadata["name"]
        self.r.save()
        # A Secret must not leave a manifest (even if kubectl fails or the job is interrupted).
        identity = self.r.k(["create", "--filename", "-", "--output", "jsonpath={.metadata.uid}"],
                            stdin=json.dumps(value).encode("utf-8")).decode().strip()
        require(re.fullmatch(r"[a-f0-9-]{36}", identity), "E2E_RESOURCE_UID")
        receipt = {"kind": value["kind"], "name": metadata["name"], "uid": identity}
        self.state["resources"].append(receipt)
        self.r.save()
        return receipt

    def secret(self, name, data):
        return self.create({"apiVersion": "v1", "kind": "Secret", "metadata": {"name": name},
                            "type": "Opaque", "data": {key: base64.b64encode(value if isinstance(value, bytes)
                                                                            else value.encode()).decode()
                                                        for key, value in data.items()}})

    def render(self, chart, values):
        raw = self.r.cli("helm", ["template", "k6-ci", str(chart), "--namespace", NS, "-f", "-"],
                         stdin=json.dumps(values).encode("utf-8"))
        documents = list(yaml.safe_load_all(raw))
        result = []
        for item in documents:
            if item:
                result.extend(item["items"] if item.get("kind") == "List" else [item])
        require(bool(result), "E2E_EMPTY_RENDER")
        return result

    def backings(self, session_replica=None, admission=None, **selection):
        values = yaml.safe_load((HERE / "values.yaml").read_text(encoding="utf-8"))
        for name, enabled in selection.items():
            group, key = name.split("_")
            require(group in {"postgres", "openfga", "localstack", "redis", "network"} and key in {"create", "initialize"}, "E2E_BACKING_SELECTION")
            values.setdefault(group, {})[key] = enabled
        for item in self.render(ROOT / "ops/deploy/charts/kind-minimal", values):
            if session_replica is not None:
                session_replica.postgres_options(item)
                if self.state.get("shard") == "enterprise-custody":
                    from custody_backup import configure
                    configure(item)
            if admission is not None:
                admission.redis_options(item)
            self.create(item)

    def rollout(self, name):
        self.state["stage"] = "rollout:" + name
        self.r.save()
        try:
            self.r.k(["rollout", "status", "deployment/" + name, "--timeout=180s"], timeout=200)
        except Exception:
            self.diagnostics()
            raise

    def diagnostics(self):
        """Only typed status fields; never messages, env, URLs or service logs."""
        try:
            value = strict_json(self.r.k(["get", "pods", "--output", "json"]))
            rows = []
            for pod in value["items"]:
                statuses = []
                for item in pod.get("status", {}).get("initContainerStatuses", []) + pod.get("status", {}).get("containerStatuses", []):
                    state = item.get("state", {})
                    reason = next((v.get("reason", "") for k, v in state.items() if k in ("waiting", "terminated")), "")
                    statuses.append({"name": item["name"], "ready": item["ready"],
                                     "restarts": item["restartCount"], "reason": reason if re.fullmatch(r"[A-Za-z0-9_]{0,80}", reason) else "WITHHELD"})
                rows.append({"name": pod["metadata"]["name"], "phase": pod.get("status", {}).get("phase"), "containers": statuses})
            self.publish("startup.json", {"stage": self.state.get("stage"), "pods": rows})
        except Exception:
            self.publish("startup.json", {"status": "UNAVAILABLE", "stage": self.state.get("stage")})

    def pod(self, role):
        selector = "aiforall.dev/k6-run=" + self.state["run_id"] + ",aiforall.dev/k6-role=" + role
        value = strict_json(self.r.k(["get", "pods", "--selector", selector, "--output", "json"]))
        live = [pod for pod in value["items"] if not pod["metadata"].get("deletionTimestamp")]
        require(len(live) == 1 and live[0]["status"]["phase"] == "Running", "E2E_FIXTURE_POD")
        pod = live[0]
        owner = pod["metadata"]["ownerReferences"][0]
        rs = strict_json(self.r.k(["get", "replicaset", owner["name"], "--output", "json"]))
        receipt = self.receipt("Deployment", self.state["name"] + "-" + role)
        require(owner["uid"] == rs["metadata"]["uid"] and rs["metadata"]["ownerReferences"][0]["uid"] == receipt["uid"], "E2E_POD_OWNER")
        return pod

    def receipt(self, kind, name):
        values = [r for r in self.state["resources"] if r["kind"] == kind and r["name"] == name]
        require(len(values) == 1, "E2E_RESOURCE_RECEIPT")
        return values[0]

    def identity(self):
        pod = self.pod("envoy")
        statuses = sorted(pod["status"]["containerStatuses"], key=lambda item: item["name"])
        require([item["name"] for item in statuses] == ["envoy", "web"]
                and all(item["ready"] is True for item in statuses), "E2E_EDGE_NOT_READY")
        return (pod["metadata"]["uid"], *(entry for item in statuses
                                         for entry in (item["containerID"], item["restartCount"])))

    def postgres_pod(self):
        value = strict_json(self.r.k(["get", "pods", "-l", "app.kubernetes.io/name=postgres", "-o", "json"]))
        require(len(value["items"]) == 1 and value["items"][0]["status"]["phase"] == "Running", "E2E_POSTGRES_POD")
        return value["items"][0]["metadata"]["name"]

    def sql(self, query, database="postgres", *, record_stage=True):
        writer = self.state["values"]["database"]
        allowed = ("postgres", "openfga_dev", writer, writer + "_admission")
        if RECOVERY_ROLE in self.state.get("images", {}).get("roles", {}):
            allowed += (writer + "_manifesto", writer + "_work", writer + "_hive", writer + "_orion", writer + "_directory",
                        writer + "_sentinel", writer + "_telegraph")
        require(database in allowed, "E2E_SQL_DATABASE")
        if record_stage:
            self.state["stage"] = "sql:" + database
            self.r.save()
        # The shared readiness profile sets PGHOSTADDR=127.0.0.1. Like the
        # native helper, remove inherited TCP selectors for this socket-only
        # administrative invocation; never relax network TLS or pg_hba.
        script = query.rstrip()
        if not script.endswith(";"):
            script += ";"
        return self.r.k(["exec", "-i", self.postgres_pod(), "-c", "postgres", "--", "env", "-u", "PGHOSTADDR", "-u", "PGHOST",
                         "psql", "--host", "/var/run/postgresql",
                         "--username", "postgres", "--dbname", database, "--no-password", "--no-psqlrc",
                         "--quiet", "--tuples-only", "--no-align", "--set", "ON_ERROR_STOP=1",
                         "--file", "-"], stdin=(script + "\n").encode("utf-8")).decode().strip()

    def forward(self, role, local, remote, *, phase=None):
        pod = self.pod(role)
        if phase is not None:
            require((phase, role, local, remote) == ("oauth", "envoy", 18443, 10000)
                    and pod["metadata"]["uid"] == self.state["edge_identity"][0], "E2E_FORWARD_TARGET")
        args = [self.state["tools"]["kubectl"]["path"], "--kubeconfig", self.state["kubeconfig"],
                "--context", "kind-" + self.state["cluster"], "--namespace", NS, "port-forward",
                "--address", "127.0.0.1", "pod/" + pod["metadata"]["name"], f"{local}:{remote}"]
        suffix = "-oauth" if phase else ""
        log = self.root / "private" / f"forward-{local}{suffix}.log"
        with log.open("xb" if phase else "wb") as stream:
            process = subprocess.Popen(args, env=self.r.env(), stdout=stream, stderr=stream, start_new_session=True)
        self.r.track_process(process, f"port-forward-{local}{suffix}")
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            require(process.poll() is None, "E2E_FORWARD_EXITED")
            if phase:
                # An unrelated listener on the local port is not readiness.
                with log.open("rb") as stream:
                    bound = b"Forwarding from 127.0.0.1:18443 -> 10000" in stream.read(4096).splitlines()
                if not bound:
                    time.sleep(0.1)
                    continue
            try:
                with socket.create_connection(("127.0.0.1", local), timeout=0.3):
                    return process
            except OSError:
                time.sleep(0.1)
        raise Refused("E2E_FORWARD_TIMEOUT")

    def finish_ingress_forward(self):
        """Close the negative-test transport; leave all other children and the pod intact."""
        code = self.ingress.poll()
        if code is None:
            tracked = [item for item in self.state["processes"]
                       if item["purpose"] == "port-forward-18443" and item["pid"] == self.ingress.pid]
            require(len(tracked) == 1, "E2E_FORWARD_OWNERSHIP")
            current = same(tracked[0])
            require(current is not None and current["ppid"] == os.getpid(), "E2E_FORWARD_OWNERSHIP")
            if not current["zombie"]:
                self.ingress.terminate()
            try:
                code = self.ingress.wait(timeout=5)
            except subprocess.TimeoutExpired as error:
                raise Refused("E2E_FORWARD_STOP_TIMEOUT") from error
            if not current["zombie"] and code == -signal.SIGTERM:
                return "fresh_after_ingress"
        # A previous stream error can arrive while the parent is handing
        # over to OAuth. Admit only the known kubectl terminal diagnostic.
        log = self.root / "private/forward-18443.log"
        require(code == 1 and log.is_file() and not log.is_symlink(), "E2E_FORWARD_EXITED")
        with log.open("rb") as stream:
            stream.seek(max(0, os.fstat(stream.fileno()).st_size - 4096))
            lost = stream.read(4096).splitlines()[-1:] == [b"error: lost connection to pod"]
        require(lost, "E2E_FORWARD_EXITED")
        return "replaced_lost_tunnel"

    def prepare_oauth_forward(self):
        """Start a separate transport for the one permitted OAuth attempt."""
        state = self.state
        require("oauth_forward" not in state and "auth-oauth-browser" not in state["completed_cases"]
                and "edge-request-limits" in state["completed_cases"] and state["restoration"] == "PASS"
                and not (self.root / "private/cases/auth-oauth-browser.attempt").exists(),
                "E2E_OAUTH_FORWARD_ORDER")
        require(list(self.identity()) == state["edge_identity"], "E2E_ENVOY_REPLACED")
        transition = self.finish_ingress_forward()
        state["oauth_forward"] = "binding"
        self.r.save()
        self.ingress = self.forward("envoy", 18443, 10000, phase="oauth")
        status, _ = self.http("https://127.0.0.1:18443/login")
        require(status == 200 and self.ingress.poll() is None, "E2E_OAUTH_ENTRY_UNAVAILABLE")
        require(list(self.identity()) == state["edge_identity"], "E2E_ENVOY_REPLACED")
        state["oauth_forward"] = transition

    def http(self, url, *, method="GET", payload=None):
        allowed = ("http://127.0.0.1:19901/", "https://localhost:18445/", "https://127.0.0.1:18443/")
        require(any(url.startswith(prefix) for prefix in allowed), "E2E_HTTP_SCOPE")
        context = ssl.create_default_context(cafile=str(self.root / "private/pki/ca.crt"))
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                            urllib.request.HTTPSHandler(context=context), NoRedirect())
        request = urllib.request.Request(
            url, method=method, data=json.dumps(payload).encode() if payload is not None else None,
            headers={"Content-Type": "application/json"} if payload is not None else {})
        try:
            with opener.open(request, timeout=10) as response:
                raw = response.read(1024 * 1024 + 1)
                require(len(raw) <= 1024 * 1024, "E2E_HTTP_LIMIT")
                return response.status, raw
        except urllib.error.HTTPError as error:
            require(error.code in (303, 403, 503), "E2E_HTTP_FAILED")
            return error.code, b""

    def snapshot(self):
        identity = list(self.identity())
        require(identity == self.state["edge_identity"], "E2E_ENVOY_REPLACED")
        status, body = self.http("http://127.0.0.1:19901/server_info")
        server = strict_json(body)
        require(status == 200 and server["state"] == "LIVE" and "/1.40.2/" in server["version"], "E2E_ENVOY_VERSION")
        epoch = server["command_line_options"]["restart_epoch"]
        if "edge_epoch" in self.state:
            require(epoch == self.state["edge_epoch"], "E2E_ENVOY_EPOCH_CHANGED")
        else:
            self.state["edge_epoch"] = epoch
            self.r.save()
        status, body = self.http("http://127.0.0.1:19901/stats?format=json&filter=" + urllib.parse.quote(STAT_FILTER, safe=""))
        value = strict_json(body)
        result = {}
        for item in value["stats"]:
            require(set(item) == {"name", "value"} and re.fullmatch(STAT_FILTER, item["name"])
                    and item["name"] not in result and evidence.integer(item["value"]), "E2E_ADMIN_COUNTER")
            result[item["name"]] = item["value"]
        return result

    def wait_endpoint(self):
        pod = self.pod("iam")
        name = self.state["name"] + "-iam"
        service = strict_json(self.r.k(["get", "service", name, "--output", "json"]))
        require(service["metadata"]["uid"] == self.receipt("Service", name)["uid"]
                and service["spec"]["clusterIP"] not in ("None", ""), "E2E_IAM_SERVICE_IDENTITY")
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            _, body = self.http("http://127.0.0.1:19901/clusters?format=json")
            clusters = strict_json(body)["cluster_statuses"]
            slices = strict_json(self.r.k(["get", "endpointslices", "--selector", "kubernetes.io/service-name=" + name,
                                            "--output", "json"]))["items"]
            if iam_endpoint_ready(service, slices, pod, clusters):
                return
            time.sleep(0.2)
        raise Refused("E2E_IAM_DNS_ACK_MISSING")

    def certificate(self, phase):
        root = self.root / "private/pki"
        role = "hive-service" if phase == "bad" else "iam-service"
        desired = {"iam-service.crt": base64.b64encode((root / (role + ".crt")).read_bytes()).decode(),
                   "iam-service.key": base64.b64encode((root / (role + ".key")).read_bytes()).decode()}
        previous = "iam-service" if phase == "bad" else "hive-service"
        original = {key: base64.b64encode((root / (previous + suffix)).read_bytes()).decode()
                    for key, suffix in (("iam-service.crt", ".crt"), ("iam-service.key", ".key"))}
        receipt = self.receipt("Secret", self.state["name"] + "-iam-tls")
        patch = [{"op": "test", "path": "/metadata/uid", "value": receipt["uid"]}]
        patch += [{"op": "test", "path": "/data/" + key, "value": value} for key, value in original.items()]
        patch += [{"op": "replace", "path": "/data/" + key, "value": value} for key, value in desired.items()]
        path = self.root / "private/certificate-patch.json"
        write_json(path, patch)
        try:
            self.r.k(["patch", "secret", receipt["name"], "--type=json", "--patch-file", str(path), "-o", "name"])
        except Refused:
            if phase == "bad":
                raise
            write_json(path, [{"op": "test", "path": "/metadata/uid", "value": receipt["uid"]}] +
                       [{"op": "test", "path": "/data/" + key, "value": value} for key, value in desired.items()])
            self.r.k(["patch", "secret", receipt["name"], "--type=json", "--patch-file", str(path), "-o", "name"])
        deployment = self.receipt("Deployment", self.state["name"] + "-iam")
        write_json(path, [{"op": "test", "path": "/metadata/uid", "value": deployment["uid"]},
                          {"op": "replace", "path": "/spec/template/metadata/annotations/aiforall.dev~1certificate-phase", "value": phase}])
        self.r.k(["patch", "deployment", deployment["name"], "--type=json", "--patch-file", str(path), "-o", "name"])
        self.rollout(deployment["name"])
        self.wait_endpoint()
        self.state["certificate_phase"] = phase
        self.r.save()

    def _run_private_fixture(self, case, payload, folder_name):
        record = evidence.CATALOG[case]
        require(sha(evidence.CATALOG_PATH) == evidence.CATALOG_SHA256, "E2E_CATALOG_CHANGED")
        require(sha(self.state["tools"]["k6"]["path"]) == self.state["tools"]["k6"]["sha256"],
                "E2E_STIMULUS_TOOL_CHANGED")
        output = new_output(str(self.root / "private" / folder_name))
        env = stimulus_environment(output, self.root, self.state, False)
        env["K6_CASE_ID"] = case
        fixture = output / "private/browser-account.json"
        child = Child()
        with private_input(fixture, payload) as path:
            env["K6_BROWSER_FIXTURE_FILE"] = path
            code = child.execute(
                [self.state["tools"]["k6"]["path"], "run", "--quiet", "--no-usage-report", "--address",
                 "127.0.0.1:0", "--config", str(self.root / "private/options.json"),
                 str(ROOT / "ops/tests/k6/scenarios" / record["script"])],
                output=output, env=env, timeout=record["timeout_seconds"], browser=False,
            )
        summary_file = output / "private/summary.json"
        require(summary_file.is_file() and not summary_file.is_symlink(), "E2E_CASE_SUMMARY_PATH")
        evidence.accept_summary(summary_file.read_bytes(), self.state["run_id"], case, code)
        require(child.cleanup is True, "E2E_CHILD_EVIDENCE")

    def _create_browser_accounts(self, cases, *, publish_case):
        require(cases == list(BROWSER_SIGNUP_ACCOUNTS)
                and re.fullmatch(r"[a-f0-9]{32}", self.state["run_id"]), "E2E_BROWSER_FIXTURE_SELECTION")
        account_inputs = [{
            "case": case, "email": f"{self.state['run_id']}-{case}@example.invalid",
            "password": "A9!" + secrets.token_hex(20),
            "username": BROWSER_SIGNUP_ACCOUNTS[case] + "_" + secrets.token_hex(8),
        } for case in cases]
        payload = {"run_id": self.state["run_id"], "accounts": account_inputs}
        with self.mailbox.capture(smtp_mailbox.SIGNUP, [item["email"] for item in account_inputs]) as receive:
            if publish_case:
                self.scenario(BROWSER_SIGNUP_CASE, browser_account=payload)
            else:
                self._run_private_fixture(BROWSER_SIGNUP_CASE, payload, "fixture-browser-signup")
            accounts = self._observe_signup_accounts(account_inputs)
            proofs = receive({account["email"]: account["id"] for account in accounts.values()})
        for account in accounts.values():
            email = account["email"]
            status, _ = self.http(
                "https://127.0.0.1:18443/iam/api/auth/verify",
                method="POST",
                payload={"email": email, "token": proofs.pop(email)},
            )
            require(status == 200, "E2E_BROWSER_FIXTURE_VERIFY")
            verified = self.sql(f"SELECT is_verified FROM user_emails WHERE user_id='{account['id']}' "
                                f"AND email='{email}';", self.session_replica.writer)
            require(verified == "t", "E2E_BROWSER_FIXTURE_VERIFIED")
        return accounts

    def _observe_signup_accounts(self, account_inputs):
        accounts = {}
        for item in account_inputs:
            # Observe only the writer's actual signup effects. Never seed credentials.
            rows = strict_json(self.sql(
                "SELECT coalesce(json_agg(row_to_json(account)), '[]'::json) FROM ("
                'SELECT u.id, e.is_primary AS "primary", e.is_verified AS verified, '
                "(SELECT COUNT(*) FROM refresh_tokens WHERE user_id=u.id) AS refreshes, "
                "(SELECT COUNT(*) FROM iam_browser_states WHERE user_id=u.id AND kind='session') AS sessions, "
                "(SELECT COUNT(*) FROM user_email_verification WHERE email=e.email) AS verifications, "
                "(SELECT COUNT(*) FROM rustycog_outbox_events WHERE aggregate_id=u.id "
                "AND event_type='user_signed_up') AS signups "
                "FROM users u JOIN user_emails e ON e.user_id=u.id "
                f"WHERE e.email='{item['email']}' AND u.username='{item['username']}') account;",
                self.session_replica.writer))
            require(type(rows) is list and len(rows) == 1, "E2E_BROWSER_FIXTURE_CARDINALITY")
            row = rows[0]
            require(type(row) is dict and isinstance(row.get("id"), str)
                    and re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", row["id"])
                    and row == {"id": row["id"], "primary": True, "verified": False,
                                "refreshes": 0, "sessions": 0, "verifications": 1, "signups": 1},
                    "E2E_BROWSER_FIXTURE_STATE")
            accounts[item["case"]] = {"id": row["id"], "email": item["email"], "password": item["password"]}
        return accounts

    def prepare_browser_accounts(self, cases):
        return self._create_browser_accounts(cases, publish_case=True)

    def seed_browser_accounts_fixture(self, cases):
        return self._create_browser_accounts(cases, publish_case=False)

    def run_browser_recovery(self, account):
        require(re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", account["id"]),
                "E2E_BROWSER_RECOVERY_SUBJECT")
        writer, subscriber = self.session_replica.writer, self.session_replica.subscriber
        query = "SELECT auth_epoch FROM public.iam_session_liveness_epochs WHERE subject = " + f"'{account['id']}';"
        email = account["email"]
        require(email == f"{self.state['run_id']}-{BROWSER_RECOVERY_CASE}@example.invalid", "E2E_BROWSER_RECOVERY_SCOPE")
        with self.mailbox.capture(smtp_mailbox.RESET, [email]) as receive:
            status, _ = self.http("https://127.0.0.1:18443/iam/api/auth/password/reset-request",
                                  method="POST", payload={"email": email})
            require(status == 200 and self.sql(query, writer) == "0", "E2E_BROWSER_RECOVERY_REQUEST")
            wait_for(lambda: self.sql(query, subscriber) == "0", "E2E_BROWSER_RECOVERY_BASELINE", 12)
            recovery = {"run_id": self.state["run_id"], "token": receive({email: account["id"]})[email],
                        "new_password": "B9!" + secrets.token_hex(20)}
        browser_checks = "cluster.browser_check.upstream_rq_total"
        observe_sql = partial(self.sql, record_stage=False)
        with ThreadPoolExecutor(max_workers=3) as worker:
            held = worker.submit(self.sql, "BEGIN; SET LOCAL lock_timeout='3s'; "
                                 f"LOCK TABLE public.{SUBSCRIBER_EPOCHS} IN SHARE MODE; "
                                 "SELECT pg_sleep(45); ROLLBACK;", subscriber, record_stage=False)
            wait_for(lambda: epoch_apply_paused(self.sql, subscriber), "E2E_BROWSER_RECOVERY_APPLY_PAUSE", 5)
            before = self.snapshot()

            def suspend_authority():
                # The first ten Check requests end at the fresh post-bound attempt:
                # two challenge/read pairs, four unused proofs, and two cutoff reads.
                wait_for(lambda: evidence.delta(before, self.snapshot(), browser_checks) == 10,
                         "E2E_BROWSER_RECOVERY_POST_BOUND_UNOBSERVED", 18)
                downstream = evidence.delta(before, self.snapshot(), IAM_DOWNSTREAM_COUNTER)
                require(downstream == 8, "E2E_BROWSER_RECOVERY_CUTOFF_FORWARDED")
                require(apply_waits_for_epoch_write(observe_sql, subscriber),
                        "E2E_BROWSER_RECOVERY_APPLY_NOT_BLOCKED")
                lock_query = (
                    "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_locks "
                    f"WHERE relation = 'public.{SUBSCRIBER_EPOCHS}'::regclass "
                    "AND database = (SELECT oid FROM pg_database WHERE datname=current_database()) "
                    "AND mode = 'AccessExclusiveLock' AND granted);"
                )
                def writer_locked():
                    return self.sql(lock_query, writer, record_stage=False) == "t"

                lock = worker.submit(self.sql, "BEGIN; SET LOCAL lock_timeout='2s'; "
                                     f"LOCK TABLE public.{SUBSCRIBER_EPOCHS} IN ACCESS EXCLUSIVE MODE; "
                                     "SELECT pg_sleep(13); ROLLBACK;", writer, record_stage=False)
                wait_for(writer_locked, "E2E_BROWSER_RECOVERY_AUTHORITY_NOT_BLOCKED", 5)
                wait_for(lambda: evidence.delta(before, self.snapshot(), browser_checks) == 11,
                         "E2E_BROWSER_RECOVERY_AUTHORITY_PROBE_UNOBSERVED", 12)
                require(writer_locked() and epoch_apply_paused(observe_sql, subscriber)
                        and evidence.delta(before, self.snapshot(), IAM_DOWNSTREAM_COUNTER) == downstream,
                        "E2E_BROWSER_RECOVERY_AUTHORITY_FORWARDED")
                lock.result()

            outage = worker.submit(suspend_authority)
            self.scenario(BROWSER_RECOVERY_CASE, browser_account=account, browser_recovery=recovery)
            outage.result()
            downstream = evidence.delta(before, self.snapshot(), IAM_DOWNSTREAM_COUNTER)
            require(downstream == 11, "E2E_BROWSER_RECOVERY_FORWARDED")
            require(self.sql(query, writer) == "1" and self.sql(query, subscriber) == "0"
                    and epoch_apply_paused(self.sql, subscriber) and apply_waits_for_epoch_write(self.sql, subscriber),
                    "E2E_BROWSER_RECOVERY_REPLICA_NOT_STALE")
            held.result()
        wait_for(lambda: self.sql(query, subscriber) == "1", "E2E_BROWSER_RECOVERY_CATCHUP", 12)
        return {"stalled_apply": True, "writer_unavailable_refused": True, "caught_up": True,
                "iam_requests": downstream}

    def run_shared_nat_admission(self, accounts):
        run = self.state["run_id"]
        name = self.state["name"]
        owner, other = accounts["auth-browser-logout"], accounts["owner-attested"]
        require(re.fullmatch(r"[a-f0-9]{32}", run)
                and owner["email"] == f"{run}-auth-browser-logout@example.invalid"
                and other["email"] == f"{run}-owner-attested@example.invalid"
                and owner["id"] != other["id"]
                and all(smtp_mailbox.UUID.fullmatch(a["id"]) for a in (owner, other)),
                "E2E_SHARED_NAT_SCOPE")
        iam_secret = self.admission_redis.rotate_window_secret(self, "iam", "nat")
        ext_secret = self.admission_redis.rotate_window_secret(self, "ext-authz", "nat")
        admission_redis.patch_window_deployment(
            self, f"{name}-iam", "iam", f"{name}-admission-iam", iam_secret,
            "IAM_SECURITY__RATE_LIMIT__SOURCE_LIMIT", "3",
        )
        admission_redis.patch_window_deployment(
            self, f"{name}-browser-check", "ext-authz", f"{name}-admission-ext-authz", ext_secret,
            "EXT_AUTHZ_ADMISSION_READ_LIMIT", "1",
        )
        self.rollout(f"{name}-iam")
        self.wait_endpoint()
        self.rollout(f"{name}-browser-check")
        self.scenario(SHARED_NAT_ADMISSION_CASE,
                      browser_account={"run_id": run, "owner": owner, "other": other})

    def run_browser_logout(self, account):
        # k6 checks the application responses. Envoy independently attributes
        # each successful request to its service and each refusal to the edge.
        before = self.snapshot()
        self.scenario("auth-browser-logout", browser_account=account)
        after = self.snapshot()
        observed = {
            service: evidence.delta(before, after, f"cluster.{service}.upstream_rq_total")
            for service in pki.COMPANIONS
        }
        require(observed == evidence.BROWSER_LOGOUT_CORRELATION, "E2E_BROWSER_LOGOUT_UPSTREAM")
        return observed

    def scenario(self, case, *, browser_account=None, browser_recovery=None, delivery=None):
        require(case in evidence.CATALOG and sha(evidence.CATALOG_PATH) == evidence.CATALOG_SHA256,
                "E2E_CATALOG_CHANGED")
        cases = self.root / "private" / "cases"
        require(not cases.is_symlink(), "E2E_CASE_DIRECTORY")
        cases.mkdir(mode=0o700, exist_ok=True)
        attempt = cases / (case + ".attempt")
        require(not attempt.exists(), "E2E_CASE_REPLAY_REFUSED")
        self.state["stage"] = "scenario:" + case
        self.r.save()
        output = new_output(str(cases / case))
        record = evidence.CATALOG[case]
        is_browser = case in campaign_browser.CASES
        env = stimulus_environment(output, self.root, self.state, is_browser)
        if is_browser:
            browser_profile.trust(output / "home", self.root / "private/pki/ca.crt", "k6-" + self.state["run_id"], self.r.cli)
        if record["lifecycle"] == "san":
            env["K6_AUTH_SAN_PHASE"] = case.removeprefix("auth-envoy-san-")
        script = record["script"]
        env["K6_CASE_ID"] = case
        for name in ("k6", "chromium") if is_browser else ("k6",):
            require(sha(self.state["tools"][name]["path"]) == self.state["tools"][name]["sha256"], "E2E_STIMULUS_TOOL_CHANGED")
        child = Child()
        with attempt.open("x", encoding="ascii") as marker:
            marker.write("attempted")
        try:
            with ExitStack() as stack:
                if case in BROWSER_PASSWORD_CASES or case in (BROWSER_SIGNUP_CASE, SHARED_NAT_ADMISSION_CASE,
                                                             evidence.LINK_EMAIL_CASE, WORK_ORGANIZATIONS,
                                                             evidence.CUSTODY_CASE, INSTANT_REVOCATION_CASE,
                                                             ACCOUNT_LIFECYCLE_CASE,
                                                             *PROFILE_CASES, *INVITATION_CASES):
                    require(browser_account is not None, "E2E_BROWSER_FIXTURE_MISSING")
                    fixture = output / "private/browser-account.json"
                    env["K6_BROWSER_FIXTURE_FILE"] = stack.enter_context(private_input(fixture, browser_account))
                if case in DELIVERY_INPUTS:
                    name, variable = DELIVERY_INPUTS[case]
                    receipt = browser_recovery if case == BROWSER_RECOVERY_CASE else delivery
                    require(receipt is not None and not is_browser, "E2E_MAIL_INPUT_MISSING")
                    env[variable] = stack.enter_context(private_input(output / "private" / name, receipt))
                if is_browser:
                    if case != campaign_browser.OAUTH:
                        result = campaign_browser.execute(self.r, output, case=case)
                    else:
                        result = campaign_browser.execute(self.r, output)
                    code = result["exit"]
                    child.code, child.cleanup = code, result["cleanup"]
                    child.sandbox, child.renderer_observed = result["sandbox"], result["renderer_observed"]
                    child.sandbox_proof = result["witnesses"]
                else:
                    code = child.execute([self.state["tools"]["k6"]["path"], "run", "--quiet", "--no-usage-report",
                                          "--address", "127.0.0.1:0", "--config", str(self.root / "private/options.json"),
                                          str(ROOT / "ops/tests/k6/scenarios" / script)], output=output, env=env,
                                         timeout=record["timeout_seconds"], browser=False)
            path = output / "private/summary.json"
            require(path.is_file() and not path.is_symlink() and not path.parent.is_symlink(), "E2E_CASE_SUMMARY_PATH")
            with path.open("rb") as stream:
                value = evidence.accept_summary(stream.read(evidence.SUMMARY_LIMIT + 1), self.state["run_id"], case, code)
            require(child.cleanup is True and (not is_browser or child.sandbox is True), "E2E_CHILD_EVIDENCE")
            self.publish_case(case, value)
            self.state["completed_cases"].append(case)
        except Rejected as error:
            self.state["browser_diagnostic"] = getattr(error, "browser_diagnostic", None) if is_browser else None
            raise
        finally:
            if is_browser:
                # The launcher validates and saves evidence before propagating
                # a nonzero container exit. Retain actual child cleanup facts.
                browser_key = campaign_browser.CASES[case].state_key
                observed = self.state.get(browser_key, {}).get("result")
                if observed is not None:
                    child.code, child.cleanup = observed["exit"], observed["cleanup"]
                    child.sandbox, child.renderer_observed = observed["sandbox"], observed["renderer_observed"]
                    child.sandbox_proof = observed["witnesses"]
                self.state["chromium_diagnostic"] = browser_profile.private_log_diagnostic(output / "private/chromium.log")
            process = {"exit": child.code, "cleanup": child.cleanup,
                "sandbox": child.sandbox if is_browser else None, "renderer_observed": child.renderer_observed if is_browser else None}
            if case == "auth-oauth-browser" and self.state.get("oauth_forward") in ("fresh_after_ingress", "replaced_lost_tunnel"):
                process["ingress_forward"] = self.state["oauth_forward"]
                process["ingress_alive_after_case"] = self.ingress.poll() is None
            if case not in self.state["completed_cases"]:
                process.update(read_failed_summary(output / "private/summary.json", self.state["run_id"], case)
                               if child.cleanup is True else {"summary_status": "not_collected"})
                if child.cleanup is True:
                    failure_statuses = read_failure_statuses(
                        output / "private/summary.json.failures.json", self.state["run_id"], case)
                    if failure_statuses is not None:
                        process["check_failure_statuses"] = failure_statuses
                if case == evidence.CUSTODY_CASE and child.cleanup is True:
                    from custody_lab import browser_check_observation, failure_observation
                    process["custody_observation"] = failure_observation(self)
                    process["browser_check_observation"] = browser_check_observation(self)
                    invalid = read_response_receipt(
                        output / "private/summary.json.custody.json", self.state["run_id"], case, set())
                    if invalid is not None:
                        process["custody_invalid_status"] = invalid["status"]
                    editor = read_editor_observation(
                        output / "private/summary.json.editor.json", self.state["run_id"], case)
                    if editor is not None:
                        process["editor_observation"] = editor
                if case == INSTANT_REVOCATION_CASE and child.cleanup is True:
                    revocation = read_response_receipt(
                        output / "private/summary.json.revocation.json", self.state["run_id"], case, set())
                    if revocation is not None:
                        process["revocation_failed_status"] = revocation["status"]
                if case == evidence.AD_CASE and child.cleanup is True:
                    process["domain_readiness"] = read_domain_readiness(
                        output / "private/summary.json.domain.json", self.state["run_id"])
                    process["federation_observation"] = read_federation_observation(
                        output / "private/summary.json.federation.json", self.state["run_id"], case)
                if record["lifecycle"] == "san" and child.cleanup is True:
                    observed = read_san_response(output / "private/summary.json.san.json", self.state["run_id"], case)
                    if observed is not None:
                        process["san_response"] = observed
                if case == "auth-oauth-browser" and child.cleanup is True:
                    entry = read_entry_observation(
                        output / "private/summary.json.entry.json", self.state["run_id"], case)
                    if entry is not None:
                        process["entry_observation"] = entry
                    observation = read_oauth_logout_observation(
                        output / "private/summary.json.logout.json", self.state["run_id"], case)
                    if observation is not None:
                        process["logout_observation"] = observation
                if case == evidence.LDAP_CASE and child.cleanup is True:
                    observation = read_federation_observation(
                        output / "private/summary.json.federation.json", self.state["run_id"], case)
                    if observation is not None:
                        process["federation_observation"] = observation
                        try:
                            # The fixture has one Test per federated slug. Only
                            # its closed writer outcome may leave the database.
                            slug = "vega" if observation["oidc"] else "lyra"
                            outcome = self.sql(
                                "SELECT CASE WHEN count(*)=0 THEN 'missing' "
                                "WHEN count(*)<>1 THEN 'multiple' WHEN bool_and(r.passed) THEN 'passed' "
                                "ELSE 'failed' END FROM iam_work_connection_test_results r "
                                "JOIN iam_work_connection_history h USING(test_id) "
                                "JOIN iam_work_connections c ON c.connection_id=h.connection_id "
                                f"WHERE c.slug_hash=sha256('{slug}'::bytea)",
                                self.state["values"]["database"], record_stage=False)
                            if outcome in ("missing", "multiple", "passed", "failed"):
                                process["federated_test_result"] = outcome
                        except (OSError, Refused, subprocess.SubprocessError):
                            process["federated_test_result"] = "unavailable"
                    for hop in ("directory", "callback"):
                        receipt = read_response_receipt(output / f"private/summary.json.ldap-{hop}.json",
                                                        self.state["run_id"], case, set())
                        if receipt is not None:
                            process[f"test_{hop}_status"] = receipt["status"]
                    observation = read_revoked_mfa_observation(
                        output / "private/summary.json.revoked-mfa.json", self.state["run_id"], case)
                    if observation is not None:
                        process["revoked_mfa_observation"] = observation
                    observation = read_refusal_observation(
                        output / "private/summary.json.refusal.json", self.state["run_id"], case)
                    if observation is not None:
                        process["refusal_observation"] = observation
                    # Correlate a lost browser response with the actual bridge
                    # transition. Neither the proof nor its identifier leaves SQL.
                    try:
                        phase = self.sql(
                            "SELECT CASE WHEN count(*) = 0 THEN 'empty' "
                            "WHEN count(*) <> 1 THEN 'multiple' "
                            "WHEN bool_and(payload::jsonb ? 'Pending') THEN 'pending' "
                            "WHEN bool_and(payload::jsonb ? 'Approved') THEN 'approved' ELSE 'other' END "
                            "FROM work_connect_proofs WHERE payload IS NOT NULL",
                            self.state["values"]["database"] + "_orion", record_stage=False)
                        if phase in ("empty", "multiple", "pending", "approved", "other"):
                            process["bridge_proof_phase"] = phase
                    except (OSError, Refused, subprocess.SubprocessError):
                        process["bridge_proof_phase"] = "unavailable"
                if case == BROWSER_RECOVERY_CASE and child.cleanup is True:
                    observation = read_cutoff_observation(
                        output / "private/summary.json.cutoff.json", self.state["run_id"], case)
                    if observation is not None:
                        process["cutoff_observation"] = observation
                if case == "auth-browser-totp" and child.cleanup is True:
                    checks = process.get("failed_summary", {}).get("checks", {})
                    if checks.get("existing-session-survives-activation", {}).get("fails"):
                        account = read_response_receipt(
                            output / "private/summary.json.activation-account.json", self.state["run_id"], case, set())
                        if account is not None:
                            process["activation_account_status"] = account["status"]
                    observed = read_factor_logout_response(
                        output / "private/summary.json.factor-logout.json", self.state["run_id"], case)
                    if observed is not None:
                        process["factor_logout_response"] = observed
            self.state["process_evidence"][case] = process
            self.r.save()
            self.publish("processes.json", self.state["process_evidence"])

    def restore(self):
        if self.state["certificate_phase"] == "good" or self.state["restoration"] == "PASS":
            return
        self.state["restoration"] = "PENDING"
        self.r.save()
        self.certificate("restored")
        self.scenario("auth-envoy-san-restored")
        self.state["restoration"] = "PASS"
        self.r.save()

    def bootstrap(self):
        values = self.state["values"]
        self.session_replica = replica = SessionReplica(self.state["run_id"], values["database"])
        self.admission_redis = admission = admission_redis.AdmissionRedis(self.state["run_id"])
        root = self.root / "private/pki"
        root.mkdir(mode=0o700)
        companion_mesh = RECOVERY_ROLE in self.state["images"]["roles"]
        require(companion_mesh, "E2E_COMPANION_BUNDLE_REQUIRED")
        shard = self.state.get("shard")
        companions = shard_needs_companions(evidence.CATALOG, shard)
        mail_enabled = shard_needs_mail(evidence.CATALOG, shard)
        pki.generate(root, self.state["run_id"], lambda args: self.r.cli("openssl", args),
                     companion_mesh=companion_mesh)
        (root / "ca-bundle.crt").write_bytes(Path("/etc/ssl/certs/ca-certificates.crt").read_bytes() + b"\n" + (root / "ca.crt").read_bytes())
        configs, provider, target = inputs.configuration(values)
        write_json(self.root / "private/target.json", target)
        write_json(self.root / "private/options.json", {})
        self.r.create_cluster()
        self.create(yaml.safe_load((HERE / "namespace.yaml").read_text()))
        ca = (root / "ca.crt").read_bytes()
        self.secret("transport-ca", {"ca.crt": ca})
        self.secret("postgres-credentials", {"password": values["database_password"]})
        for role in ("postgres", "openfga", "localstack", "redis"):
            self.secret(role + "-server-tls", {"tls.crt": (root / (role + ".crt")).read_bytes(),
                                               "tls.key": (root / (role + ".key")).read_bytes()})
        admission.provision(self)
        uri = "postgres://postgres:" + values["database_password"] + "@postgres." + NS + ".svc.cluster.local:5432/openfga_dev?sslmode=verify-full&sslrootcert=/tls/ca.crt"
        self.secret("openfga-datastore", {"uri": uri})
        fga_token = secrets.token_hex(32)
        self.secret("openfga-authn", {"keys": fga_token, "token": fga_token})
        self.backings(session_replica=replica, postgres_create=True, openfga_create=False, localstack_create=False, redis_create=False)
        self.rollout("postgres")
        self.sql("CREATE DATABASE " + values["database"] + ";")
        self.sql("CREATE DATABASE openfga_dev;")
        replica.create_database(self.sql)
        self.state["database_oid"] = int(self.sql("SELECT oid FROM pg_database WHERE datname='" + values["database"] + "'"))
        self.r.save()
        self.backings(admission=admission, postgres_create=False, openfga_create=True, localstack_create=True, redis_create=True, network_create=False)
        self.rollout("openfga")
        self.rollout("localstack")
        self.rollout("redis")
        self.create({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "kind-local-fga-model"},
                     "data": {"model.fga": (ROOT / "ops/openfga/model.fga").read_text()}})
        self.backings(postgres_create=False, openfga_create=False, localstack_create=False, redis_create=False, network_create=False,
                      openfga_initialize=True, localstack_initialize=True)
        for name in ("kind-local-fga-initialize", "kind-local-sqs-initialize"):
            self.r.k(["wait", "--for=condition=complete", "job/" + name, "--timeout=180s"], timeout=200)
        fga = strict_json(self.r.k(["logs", "job/kind-local-fga-initialize"]))
        store, model = fga["store"]["id"], fga["model"]["authorization_model_id"]
        require(all(re.fullmatch(r"[0-9A-HJKMNP-TV-Z]{26}", value) for value in (store, model)), "E2E_FGA_RESULT")
        self.create({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "local-full-fga"}, "data": {"store-id": store, "model-id": model}})
        for role in ("iam", "oauth", "idp", "envoy", "ext-authz", "browser-check", "late-check"):
            leaf = {"iam": "iam-service", "envoy": "envoy-mesh"}.get(role, role)
            self.secret(self.state["name"] + "-" + role + "-tls", {
                "ca.crt": ca, "ca-bundle.crt": (root / "ca-bundle.crt").read_bytes(),
                leaf + ".crt": (root / (leaf + ".crt")).read_bytes(), leaf + ".key": (root / (leaf + ".key")).read_bytes()})
        iam_config = ('totp_key_file = "/app/config/totp.key"\n'
                      f'work_administration_hive_san = "{pki.mesh_hostname(self.state["run_id"], "hive")}"\n'
                      + configs["iam"] + RESERVED_FALLBACK)
        if companions:
            peer = pki.identities(self.state["run_id"], companion_mesh=True).get("hive-address")
            expected = self.state["name"] + "-hive-address." + NS + ".svc.cluster.local"
            require(peer == ["DNS:" + expected], "E2E_HIVE_ADDRESS_IDENTITY")
            iam_config = f'verified_address_hive_san = "{expected}"\n' + iam_config
            iam_config += (
                "\n[account_lifecycle.hive]\n"
                f'url = "https://{pki.mesh_hostname(self.state["run_id"], "hive")}:8443"\n'
                'ca_file = "/app/certs/ca.crt"\n'
                'client_cert_file = "/app/certs/iam-service.crt"\n'
                'client_key_file = "/app/certs/iam-service.key"\n'
                "\n[account_lifecycle.manifesto]\n"
                f'url = "https://{pki.mesh_hostname(self.state["run_id"], "manifesto")}:8443"\n'
                'ca_file = "/app/certs/ca.crt"\n'
                'client_cert_file = "/app/certs/iam-service.crt"\n'
                'client_key_file = "/app/certs/iam-service.key"\n'
            )
        if mail_enabled:
            mailbox = smtp_mailbox.provision(self)
        iam_secret = {"development.toml": iam_config, "k6.toml": iam_config,
                      "totp.key": secrets.token_bytes(32),
                      "provider-token.key": secrets.token_bytes(32),
                      "platform-signing.pem": (root / "platform-signing.pem").read_bytes(),
                      "platform-signing.pub": (root / "platform-signing.pub").read_bytes()}
        if companion_mesh:
            iam_secret["organization-signing.pem"] = (root / "organization-signing.pem").read_bytes()
            from directory_material import DirectoryMaterial
            self.directory_material = DirectoryMaterial(root, self.state["run_id"])
            self.directory_material.iam(iam_secret)
        from custody_lab import configure_verifier
        self.verifier = configure_verifier(self, iam_secret)
        self.secret(self.state["name"] + "-iam-config", iam_secret)
        database_url = "postgresql://postgres:" + values["database_password"] + "@postgres." + NS + ".svc.cluster.local:5432/" + values["database"] + "?sslmode=verify-full&sslrootcert=/app/certs/ca.crt"
        iam_env = {"DATABASE_URL": database_url, **replica.iam_secret()}
        if companion_mesh:
            iam_env["IAM_INTERNAL_TELEGRAPH_SAN"] = pki.mesh_hostname(self.state["run_id"], "telegraph")
        self.secret(self.state["name"] + "-iam-env", iam_env)
        browser_identity = (root / "browser-check.crt").read_bytes() + (root / "browser-check.key").read_bytes()
        gateway_fingerprint = sha256(ssl.PEM_cert_to_DER_cert(
            (root / "envoy-mesh.crt").read_text(encoding="ascii"))).hexdigest()
        self.secret(self.state["name"] + "-browser-check-env",
                    replica.browser_gateway_secret(browser_identity, gateway_fingerprint))
        self.secret(self.state["name"] + "-oauth-config", {"development.toml": configs["oauth"], "k6.toml": configs["oauth"]})
        self.enterprise_config = (iam_secret, {"development.toml": configs["oauth"], "k6.toml": configs["oauth"]})
        self.secret(self.state["name"] + "-idp-config", {"provider.json": json.dumps(provider)})
        fixtures = json.loads((HERE / "fixtures.lock.json").read_text())
        images = {role: item["tag"] for role, item in self.state["images"]["roles"].items()} | {role: fixtures[role] for role in ("envoy", "idp")}
        self.state["stage"] = "load:kind:application-images"
        self.r.cli(
            "kind",
            ["load", "docker-image", "--name", self.state["cluster"],
             *(images[role] for role in ("iam", "oauth", "ext-authz", RECOVERY_ROLE))],
            timeout=480,
        )
        envoy = yaml.safe_load((HERE / "config/envoy.yaml").read_text())
        late_check.add_listener(envoy)
        if companion_mesh:
            recovery_mesh.add_companions(envoy, self.state["run_id"])
            recovery_mesh.create_services(self)
        objects = self.render(HERE / "chart", {
            "name": self.state["name"], "runId": self.state["run_id"], "ciEnabled": True, "images": images,
            "mailEnabled": mail_enabled,
            "envoySource": json.dumps(envoy), "lateCheckSource": (HERE / "late_check.py").read_text(),
            "simulatorSource": (ROOT / "ops/tests/support/oauth-idp-simulator.py").read_text()})
        require(len(objects) == 17, "E2E_FIXTURE_INVENTORY")
        edge, = [item for item in objects if item["kind"] == "Deployment"
                 and item["metadata"]["name"] == self.state["name"] + "-envoy"]
        recovery_mesh.attach_web(edge, images[RECOVERY_ROLE])
        iam, = [item for item in objects if item["kind"] == "Deployment"
                and item["metadata"]["name"] == self.state["name"] + "-iam"]
        if companion_mesh:
            volumes = iam["spec"]["template"]["spec"]["volumes"]
            config, = [volume for volume in volumes if volume["name"] == "config"]
            config["secret"]["items"] = [{"key": key, "path": key} for key in iam_secret
                                         if key != "organization-signing.pem"]
            config["secret"]["items"].append({
                "key": "organization-signing.pem",
                "path": f"organizations/{uuid.UUID(self.state['run_id'])}/recovery.pem",
            })
        for item in objects:
            self.create(item)
        for role in ("idp", "oauth", "iam"):
            self.rollout(self.state["name"] + "-" + role)
        if mail_enabled:
            recovery_mesh.create_companions(self, mail_only=not companions)
            self.mailbox = mailbox
        if companions:
            recovery_mesh.create_projection(self)
        replica.subscribe(self.sql)
        for role in ("ext-authz", "browser-check", "late-check", "envoy"):
            self.rollout(self.state["name"] + "-" + role)
        self.state["edge_identity"] = list(self.identity())
        self.r.save()
        self.ingress = self.forward("envoy", 18443, 10000)
        self.forward("envoy", 19901, 9901)
        self.forward("idp", 18445, 8080)
        self.wait_endpoint()
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            if replica.observed_marker(self.sql):
                self.state["replica_bootstrap"] = True
                self.r.save()
                return
            time.sleep(0.25)
        raise Refused("E2E_REPLICA_CHECKPOINT_NOT_APPLIED")

    def admit_services(self):
        _, raw = self.http("http://127.0.0.1:19901/config_dump")
        dumps = [item for item in strict_json(raw)["configs"]
                 if item.get("@type") == "type.googleapis.com/envoy.admin.v3.ClustersConfigDump"]
        require(len(dumps) == 1, "E2E_LOADED_CLUSTERS")
        clusters = [item["cluster"] for item in dumps[0]["static_clusters"] if item["cluster"]["name"] == "iam"]
        require(len(clusters) == 1 and clusters[0]["load_assignment"]["endpoints"][0]["lb_endpoints"][0]
                ["endpoint"]["address"]["socket_address"]["address"] == self.state["name"] + "-iam." + NS + ".svc.cluster.local",
                "E2E_LOADED_IAM_DESTINATION")
        pod = self.pod("iam")["metadata"]["name"]
        jwks = []
        for direct in (True, False):
            args = ["exec", pod, "-c", "iam", "--", "curl", "--silent", "--show-error", "--fail", "--max-time", "10",
                    "--noproxy", "*", "--cacert", "/app/certs/ca.crt", "--cert", "/app/certs/iam-service.crt",
                    "--key", "/app/certs/iam-service.key"]
            if direct:
                args += ["--resolve", "iam." + NS + ".svc.cluster.local:8443:127.0.0.1"]
            args += ["https://iam." + NS + ".svc.cluster.local:8443/iam/.well-known/jwks.json"]
            jwks.append(strict_json(self.r.k(args)))
        keys = [key for key in jwks[0]["keys"] if key.get("kty") == "RSA"]
        require(len(keys) == 1 and keys[0].get("kid") == self.state["run_id"] and
                len([key for key in jwks[1]["keys"] if all(key.get(name) == keys[0].get(name)
                                                         for name in ("kid", "n", "e"))]) == 1,
                "E2E_JWKS_INCOMPATIBLE")
        require(self.state.get("replica_bootstrap") is True, "E2E_REPLICA_BOOTSTRAP_REQUIRED")
        self.publish("admission.json", {"loaded_iam_destination": True, "jwks_compatible": True,
                                        "replica_checkpoint_applied": True})

    def _missing_case_prerequisite(self, case, selected_set, browser_accounts, profile, invitation):
        """Return the unmet prerequisite case id if a dependent case cannot meaningfully run."""
        completed = set(self.state["completed_cases"])
        needs_accounts = {
            BROWSER_RECOVERY_CASE, SHARED_NAT_ADMISSION_CASE, *BROWSER_PASSWORD_CASES,
            evidence.LINK_EMAIL_CASE, *PROFILE_CASES, INVITATION_CREATE, WORK_ORGANIZATIONS,
            evidence.CUSTODY_CASE, INSTANT_REVOCATION_CASE, ACCOUNT_LIFECYCLE_CASE,
            evidence.AD_CASE, evidence.LDAP_CASE,
        }
        if case in needs_accounts and browser_accounts is None and BROWSER_SIGNUP_CASE in selected_set:
            return BROWSER_SIGNUP_CASE
        if case in PROFILE_CASES and evidence.LINK_EMAIL_CASE not in completed:
            return evidence.LINK_EMAIL_CASE
        if case == PROFILE_CONFIRM_CASE and (PROFILE_REQUEST_CASE not in completed or profile is None):
            return PROFILE_REQUEST_CASE
        if case == INVITATION_ACCEPT and (INVITATION_CREATE not in completed or invitation is None):
            return INVITATION_CREATE
        if case == WORK_ORGANIZATIONS and "auth-browser-logout" not in completed:
            return "auth-browser-logout"
        if case == evidence.CUSTODY_CASE and WORK_ORGANIZATIONS not in completed:
            return WORK_ORGANIZATIONS
        return None

    def run_cases(self, shard=None):
        self.admit_services()
        shard = self.state.get("shard") if shard is None else shard
        selected_list = shard_cases(evidence.CATALOG, shard)
        selected_set = set(selected_list)
        san_good = san_bad = san_restored = None
        correlation = {"san_delta": 1} if "auth-envoy-san-good" in selected_set else {}
        cases = list(evidence.CATALOG)
        browser_cases = [*BROWSER_PASSWORD_CASES, evidence.LINK_EMAIL_CASE]
        require(all(case in cases and cases.index(BROWSER_SIGNUP_CASE) < cases.index(case)
                    for case in browser_cases),
                 "E2E_BROWSER_SIGNUP_CASE_ORDER")
        for pair in (PROFILE_CASES, INVITATION_CASES):
            if selected_set.intersection(pair):
                require(set(pair) <= selected_set and selected_list.index(pair[1]) == selected_list.index(pair[0]) + 1,
                        "E2E_MAIL_CASE_ORDER")
        browser_accounts = None
        profile = invitation = None
        failed_cases = []
        first_error = None
        if BROWSER_SIGNUP_CASE not in selected_set and shard_needs_mail(evidence.CATALOG, shard):
            browser_accounts = self.seed_browser_accounts_fixture(list(BROWSER_SIGNUP_ACCOUNTS))
        for case, record in evidence.CATALOG.items():
            if case not in selected_set:
                continue
            missing_prereq = self._missing_case_prerequisite(
                case, selected_set, browser_accounts, profile, invitation)
            if missing_prereq is not None:
                self.state["process_evidence"][case] = {"skipped_due_to_prerequisite": missing_prereq}
                self.r.save()
                self.publish("processes.json", self.state["process_evidence"])
                failed_cases.append((case, f"SKIPPED_PREREQUISITE:{missing_prereq}"))
                continue
            try:
                if case == BROWSER_SIGNUP_CASE:
                    browser_accounts = self.prepare_browser_accounts(list(BROWSER_SIGNUP_ACCOUNTS))
                elif case == BROWSER_RECOVERY_CASE:
                    require(browser_accounts is not None, "E2E_BROWSER_FIXTURE_MISSING")
                    correlation["browser_recovery"] = self.run_browser_recovery(browser_accounts[case])
                elif case == SHARED_NAT_ADMISSION_CASE:
                    require(browser_accounts is not None, "E2E_BROWSER_FIXTURE_MISSING")
                    self.run_shared_nat_admission(browser_accounts)
                elif case in BROWSER_PASSWORD_CASES:
                    require(browser_accounts is not None, "E2E_BROWSER_FIXTURE_MISSING")
                    if case == "auth-browser-logout":
                        correlation["browser_logout"] = self.run_browser_logout(browser_accounts[case])
                    elif case == BROWSER_BINDING_CASE:
                        from custody_lab import run_binding
                        correlation["password_binding"] = run_binding(self, browser_accounts[case], case)
                    else:
                        self.scenario(case, browser_account=browser_accounts[case])
                elif case == evidence.LINK_EMAIL_CASE:
                    require(browser_accounts is not None, "E2E_BROWSER_FIXTURE_MISSING")
                    owners = {kind: browser_accounts[f"owner-{kind}"] for kind in LINK_PROFILES}
                    correlation["link_email"] = self.run_link_email(owners)
                elif case in PROFILE_CASES:
                    require(browser_accounts is not None and evidence.LINK_EMAIL_CASE in self.state["completed_cases"]
                            and (case == PROFILE_REQUEST_CASE or PROFILE_REQUEST_CASE in self.state["completed_cases"]),
                            "E2E_PROFILE_CASE_ORDER")
                    owner = browser_accounts["owner-omitted"]
                    if case == PROFILE_REQUEST_CASE:
                        profile = self.request_profile_confirmation(owner)
                    else:
                        require(profile is not None, "E2E_PROFILE_CONFIRMATION_MISSING")
                        self.scenario(case, browser_account=owner, delivery=profile)
                        profile = None
                        self.verify_address_record(owner, confirmed=True)
                elif case == INVITATION_CREATE:
                    require(browser_accounts is not None, "E2E_BROWSER_FIXTURE_MISSING")
                    invitation = self.run_invitation_create(browser_accounts)
                elif case == INVITATION_ACCEPT:
                    require(invitation is not None, "E2E_INVITATION_CASE_ORDER")
                    self.run_invitation_accept(*invitation)
                    invitation = None
                elif case == WORK_ORGANIZATIONS:
                    require(browser_accounts is not None and "auth-browser-logout" in self.state["completed_cases"],
                            "E2E_BROWSER_FIXTURE_MISSING")
                    self.run_work_organizations(browser_accounts)
                elif case == evidence.CUSTODY_CASE:
                    require(browser_accounts is not None and WORK_ORGANIZATIONS in self.state["completed_cases"],
                            "E2E_CUSTODY_ORDER")
                    correlation["custody"] = self.run_custody(browser_accounts["auth-browser-logout"])
                elif case == INSTANT_REVOCATION_CASE:
                    require(browser_accounts is not None, "E2E_BROWSER_FIXTURE_MISSING")
                    self.scenario(
                        case,
                        browser_account={
                            "run_id": self.state["run_id"],
                            "owner": browser_accounts["auth-browser-logout"],
                            "other": browser_accounts["owner-attested"],
                        },
                    )
                elif case == ACCOUNT_LIFECYCLE_CASE:
                    require(browser_accounts is not None, "E2E_BROWSER_FIXTURE_MISSING")
                    if WORK_ORGANIZATIONS not in self.state["completed_cases"]:
                        self.seed_work_organizations_fixture(browser_accounts)
                    if evidence.CUSTODY_CASE not in self.state["completed_cases"]:
                        self.seed_shared_custody_fixture(browser_accounts["auth-browser-logout"])
                    self.scenario(
                        case,
                        browser_account={
                            "run_id": self.state["run_id"],
                            "owner": browser_accounts["auth-browser-logout"],
                            "other": browser_accounts["owner-attested"],
                            "organization": self.work_tenants[0],
                        },
                    )
                elif record["lifecycle"] == "standard":
                    self.scenario(case)
                elif case == "auth-envoy-san-good":
                    san_good, san_bad, san_restored = self.run_san()
                elif record["lifecycle"] == "oauth":
                    correlation.update(self.run_oauth())
                elif case == evidence.WORK_CONNECT_CASE:
                    correlation["work_connect"] = self.run_work_connect()
                elif case == evidence.AD_CASE:
                    require(browser_accounts is not None, "E2E_AD_ACCOUNTS")
                    correlation["ad_contract"] = self.run_work_ad(browser_accounts)
                elif case == evidence.LDAP_CASE:
                    require(browser_accounts is not None, "E2E_WORK_LDAP_ORDER")
                    if WORK_ORGANIZATIONS not in self.state["completed_cases"]:
                        self.seed_work_organizations_fixture(browser_accounts)
                    if evidence.CUSTODY_CASE not in self.state["completed_cases"]:
                        self.seed_shared_custody_fixture(browser_accounts["auth-browser-logout"])
                    if evidence.WORK_CONNECT_CASE not in self.state["completed_cases"]:
                        self.seed_work_directory_fixture()
                    correlation["ldap"] = self.run_work_ldap(browser_accounts["auth-browser-logout"])
            except (Rejected, Refused, evidence.EvidenceError) as error:
                if isinstance(error, Refused) and str(error) == "E2E_INTERRUPTED":
                    raise
                diag = error.code if isinstance(error, Rejected) else str(error)
                if first_error is None:
                    first_error = error
                failed_cases.append((case, diag))
        if failed_cases:
            self.state["failed_cases"] = [{"case": c, "diagnostic": d} for c, d in failed_cases]
            self.r.save()
            raise first_error if first_error is not None else Refused(failed_cases[0][1])
        require(self.state["completed_cases"] == selected_list, "E2E_INCOMPLETE_CASES")
        if "auth-envoy-san-good" in selected_set:
            require(all(value is not None for value in (san_good, san_bad, san_restored)), "E2E_SAN_MISSING")
        correlation["restoration"] = self.state["restoration"]
        self.publish("correlation.json", correlation)

    def work_organization(self, account, slug):
        run = self.state["run_id"]
        require(re.fullmatch(r"[a-f0-9]{32}", run) and slug in (
                f"k6-browser-{run}-live", f"k6-work-{run}", f"k6-archive-{run}"),
                "E2E_WORK_ORGANIZATION_SCOPE")
        subject = str(uuid.UUID(account["id"]))
        # Observe the actual API result; never insert memberships, roles or FGA tuples.
        result = self.sql(
            "SELECT id::text FROM organizations WHERE directory_managed IS FALSE "
            f"AND slug='{slug}' AND owner_user_id='{subject}' "
            "AND owner_issuer='https://127.0.0.1:18443/iam'", self.state["values"]["database"] + "_hive")
        require(re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", result),
                "E2E_WORK_ORGANIZATION_OWNER")
        self.require_projection(result)
        return result

    def require_projection(self, organization, event_type="organization_created"):
        database = self.state["values"]["database"]
        require(event_type in ("organization_created", "member_joined", "project_created", "member_added"), "E2E_WORK_EVENT_TYPE")
        require(str(uuid.UUID(organization)) == organization, "E2E_PROJECTION_AGGREGATE")
        writer = database + ("_manifesto" if event_type in ("project_created", "member_added") else "_hive")
        # A browser phase may observe the event while the campaign owns its
        # publication stage. Do not write to the parent's state from that thread.
        observe = partial(self.sql, record_stage=False)
        event = observe("SELECT event_id::text FROM rustycog_outbox_events "
                        f"WHERE aggregate_id='{organization}' AND event_type='{event_type}'", writer)
        require(re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", event),
                "E2E_WORK_OWNER_EVENT")
        wait_for(lambda: observe(f"SELECT status FROM rustycog_outbox_events WHERE event_id='{event}'",
                                  writer) == "published", "E2E_WORK_OUTBOX_NOT_PUBLISHED", 30)

        def applied():
            state = observe("SELECT CASE WHEN last_error='OPENFGA_WRITE_FAILED' AND status='failed' "
                             "THEN 'write_failed' ELSE status END FROM sentinel_sync_event_ledger "
                             f"WHERE event_id='{event}'", database + "_sentinel")
            require(state != "write_failed", "E2E_WORK_PROJECTION_WRITE")
            require(state != "failed", "E2E_WORK_PROJECTION_REJECTED")
            return state == "completed"

        wait_for(applied, "E2E_WORK_PROJECTION_NOT_OBSERVED", 45)

    def seed_work_organizations_fixture(self, accounts):
        run = self.state["run_id"]
        owner, other = accounts["auth-browser-logout"], accounts["owner-attested"]
        self._run_private_fixture("auth-browser-logout", owner, "fixture-work-logout")
        first = self.work_organization(owner, f"k6-browser-{run}-live")
        self._run_private_fixture(
            WORK_ORGANIZATIONS,
            {"run_id": run, "owner": owner, "other": other, "organization": first},
            "fixture-work-orgs",
        )
        second = self.work_organization(other, f"k6-work-{run}")
        archive = self.work_organization(other, f"k6-archive-{run}")
        require(len({first, second, archive}) == 3, "E2E_WORK_ORGANIZATION_ISOLATION")
        self.work_tenants = (first, second, archive)
        self.archive_admin = other

    def seed_shared_custody_fixture(self, owner):
        from custody_lab import prepare_shared_custody

        run = self.state["run_id"]
        organization = self.work_tenants[0]
        prepare_shared_custody(self)
        require(sha(self.state["tools"]["k6"]["path"]) == self.state["tools"]["k6"]["sha256"],
                "E2E_STIMULUS_TOOL_CHANGED")
        output = new_output(str(self.root / "private/fixture-shared-custody"))
        env = stimulus_environment(output, self.root, self.state, False)
        fixture = output / "private/browser-account.json"
        write_json(fixture, {"run_id": run, "owner": owner, "organization": organization})
        env["K6_BROWSER_FIXTURE_FILE"] = str(fixture)
        child = Child()
        code = child.execute(
            [self.state["tools"]["k6"]["path"], "run", "--quiet", "--no-usage-report", "--address",
             "127.0.0.1:0", "--config", str(self.root / "private/options.json"),
             str(HERE / "verify-shared-custody.js")],
            output=output, env=env, timeout=45, browser=False,
        )
        require(code == 0 and child.cleanup is True, "E2E_SHARED_CUSTODY_FIXTURE")
        ready = self.sql(
            f"SELECT count(*) FROM hive_custody WHERE organization_id='{organization}' "
            "AND policy->>'mode'='shared' AND policy->>'phase'='ready'",
            self.state["values"]["database"] + "_hive",
        )
        require(ready == "1", "E2E_SHARED_CUSTODY_READY")

    def seed_work_directory_fixture(self):
        from work_connect_peers import create_peers

        password = secrets.token_urlsafe(32)
        peers = create_peers(self, bridge_origin="https://127.0.0.1:18446",
                             saml_origin="https://localhost:18447", password=password)
        self.work_directory = (peers, password)

    def run_work_organizations(self, accounts):
        run = self.state["run_id"]
        owner, other = accounts["auth-browser-logout"], accounts["owner-attested"]
        first = self.work_organization(owner, f"k6-browser-{run}-live")
        self.scenario(WORK_ORGANIZATIONS, browser_account={
            "run_id": run, "owner": owner, "other": other, "organization": first,
        })
        second = self.work_organization(other, f"k6-work-{run}")
        archive = self.work_organization(other, f"k6-archive-{run}")
        require(len({first, second, archive}) == 3, "E2E_WORK_ORGANIZATION_ISOLATION")
        self.work_tenants = (first, second, archive)
        self.archive_admin = other

    def run_custody(self, owner):
        from custody_lab import run
        return run(self, owner, evidence.CUSTODY_CASE, evidence.CUSTODY_CORRELATION)

    def run_work_connect(self):
        """Qualify the bridge and its peers independently of IAM account issuance."""
        from work_connect_bridge import create_bridge
        from work_connect_peers import create_peers

        run = self.state["run_id"]
        database = self.state["values"]["database"]
        require(re.fullmatch(r"[a-f0-9]{32}", run) and database == "k6_" + run, "E2E_WORK_DB_SCOPE")
        # A cookie is scoped by host, not port. Give the SAML peer its own host.
        origin = "https://127.0.0.1:18446"
        target = self.root / "private/work-connect-target.json"
        fixture = self.root / "private/work-connect-fixture.json"
        require(not any(path.exists() or path.is_symlink() for path in (target, fixture)), "E2E_WORK_REPLAY")
        password = secrets.token_urlsafe(32)
        clients = {slug: secrets.token_urlsafe(32) for slug in ("northwind", "northwindsso")}
        peers = create_peers(self, bridge_origin=origin, saml_origin="https://localhost:18447", password=password)
        create_bridge(self, bridge_origin=origin, peers=peers, clients=clients)
        query = """SELECT json_build_object(
            'outstanding', count(*) FILTER (WHERE payload IS NOT NULL),
            'reservations', count(*) FILTER (WHERE payload IS NULL)) FROM work_connect_proofs"""
        initial = strict_json(self.sql(query, database + "_work"))
        require(initial == dict(outstanding=0, reservations=0)
                and all(evidence.integer(v) for v in initial.values()), "E2E_WORK_DIRTY_WRITER")
        write_json(target, dict(version=1, profile="work-connect-disposable", run_id=run, origin=origin))
        write_json(fixture, dict(run_id=run, password=password, **clients))
        self.scenario(evidence.WORK_CONNECT_CASE)
        observed = strict_json(self.sql(query, database + "_work"))
        require(observed == evidence.WORK_CONNECT_CORRELATION
                and all(evidence.integer(v) for v in observed.values()), "E2E_WORK_DATABASE_EFFECTS")
        self.work_directory = (peers, password)
        return observed

    def run_work_ad(self, accounts):
        from ad_lab import run
        return run(self, accounts, evidence.AD_CASE, evidence.AD_CORRELATION)

    def run_work_ldap(self, owner):
        from directory_lab import DirectoryLab
        from work_connect_bridge import create_enterprise
        from work_connect_peers import directory_phases

        organization, other, archive = self.work_tenants
        peers, password = self.work_directory
        run = self.state["run_id"]
        database = self.state["values"]["database"]
        subject = str(uuid.UUID(owner["id"]))
        require(owner["email"] == f"{run}-auth-browser-logout@example.invalid"
                and database == "k6_" + run, "E2E_WORK_OWNER")
        slot = create_enterprise(self, peers, organization, archive, *self.enterprise_config)
        lab = DirectoryLab(self, self.work_tenants, slot)
        path = self.root / "private/work-ldap-fixture.json"
        require(not path.exists() and not path.is_symlink(), "E2E_WORK_LDAP_REPLAY")
        grants = ("SELECT count(*) FROM organization_member_role_permissions g JOIN organization_members m "
                  f"ON g.member_id=m.id WHERE m.user_id='{subject}' AND m.issuer='https://127.0.0.1:18443/iam'")
        users = int(self.sql("SELECT count(*) FROM users", database))
        previous = int(self.sql(grants, database + "_hive"))
        require(previous > 0, "E2E_WORK_MISSING_GRANT")
        started = self.sql("SELECT floor(extract(epoch FROM clock_timestamp()) * 1000000)::bigint", database)
        require(started.isdecimal(), "E2E_WORK_CLOCK")
        interrupted = None

        def verify_test_only():
            nonlocal interrupted
            # Before any Link, Signup or operator API login, only the one
            # legitimate administrator session may have been created.
            observe = partial(self.sql, record_stage=False)
            effects = strict_json(observe(f"""SELECT json_build_object(
                'users', (SELECT count(*) FROM users),
                'work_links', (SELECT count(*) FROM provider_tokens WHERE provider IN ('orion','nova','lyra','vega','altair')),
                'sessions', count(*),
                'administrator', count(*) FILTER (WHERE user_id='{subject}' AND terminated))
                FROM iam_browser_states WHERE kind='session'
                AND extract(epoch FROM created_at) * 1000000 >= {started}""", database))
            require(effects == dict(users=users, work_links=0, sessions=1, administrator=1)
                    and int(observe(grants, database + "_hive")) == previous, "E2E_WORK_TEST_SIDE_EFFECT")
            interrupted = abandoned_saml(observe, database + "_orion")

        def verify_membership():
            observe = partial(self.sql, record_stage=False)
            nova = observe("SELECT p.user_id::text FROM provider_tokens p JOIN user_emails e ON e.user_id=p.user_id "
                           f"WHERE p.provider='nova' AND p.work_connection_id='{slot['second']['connection']}' "
                           f"AND e.is_primary AND NOT e.is_verified AND e.email='{run}-nova@example.invalid'", database)
            require(str(uuid.UUID(nova)) == nova and nova != subject, "E2E_WORK_NOVA_SUBJECT")
            grant = observe("SELECT p.resource_id || ':' || p.permission_id FROM organization_members m "
                            "JOIN organization_member_role_permissions g ON g.member_id=m.id "
                            "JOIN role_permissions p ON p.id=g.role_permission_id AND p.organization_id=m.organization_id "
                            f"WHERE m.organization_id='{organization}' AND m.user_id='{nova}' AND m.status='active' "
                            "AND m.issuer='https://127.0.0.1:18443/iam'", database + "_hive")
            require(grant == "organization:read", "E2E_WORK_NOVA_PERMISSION")
            self.require_projection(organization, "member_joined")

        def advance(phase):
            if phase == "managed":
                self.require_projection(other, "member_joined")
                lab.advance()
                outage.enter_context(lab.withhold_next())
            else:
                require(phase == "resume", "E2E_DIRECTORY_PHASE")
                outage.close()

        with ExitStack() as outage, directory_phases(self, verify_test_only, verify_membership, advance) as phases:
            write_json(path, dict(run_id=run, owner=owner, organization=organization, other=other,
                                  archive_org=archive, archive_admin=self.archive_admin, managed=lab.inputs(),
                                  directory_password=password, directory_phases=phases, **slot))
            self.scenario(evidence.LDAP_CASE)
        observed = strict_json(self.sql(f"""SELECT json_build_object(
            'links', (SELECT count(*) FROM provider_tokens WHERE provider='orion'
                      AND work_connection_id='{slot["connection"]}' AND user_id='{subject}'),
            'nova_links', (SELECT count(*) FROM provider_tokens p JOIN user_emails e ON e.user_id=p.user_id
                           WHERE p.provider='nova' AND p.work_connection_id='{slot["second"]["connection"]}'
                           AND p.user_id<>'{subject}' AND e.email='{run}-nova@example.invalid'
                           AND e.is_primary AND NOT e.is_verified),
            'saml_links', (SELECT count(*) FROM provider_tokens WHERE provider='lyra'
                           AND work_connection_id='{slot["saml"]["connection"]}' AND user_id='{subject}'),
            'oidc_links', (SELECT count(*) FROM provider_tokens WHERE provider='vega'
                           AND work_connection_id='{slot["oidc"]["connection"]}' AND user_id='{subject}'),
            'archive_links', (SELECT count(*) FROM provider_tokens a JOIN provider_tokens n USING(user_id)
                              WHERE a.provider='altair' AND n.provider='nova' AND a.provider_user_id<>n.provider_user_id
                              AND a.work_connection_id='{slot["archive"]["connection"]}'
                              AND n.work_connection_id='{slot["second"]["connection"]}'),
            'total_links', (SELECT count(*) FROM provider_tokens WHERE provider IN ('orion','nova','lyra','vega','altair')),
            'credentials', (SELECT count(*) FROM provider_tokens WHERE provider IN ('orion','nova','lyra','vega','altair')
                             AND (access_token IS NOT NULL OR refresh_token IS NOT NULL)),
            'federated_tests', (SELECT count(DISTINCT h.connection_id) FROM iam_work_connection_test_results r
                                JOIN iam_work_connection_history h USING(test_id)
                                WHERE h.connection_id IN ('{slot["saml"]["connection"]}',
                                                          '{slot["oidc"]["connection"]}') AND r.passed),
            'nova_tests', (SELECT count(*) FROM iam_work_connection_test_results r
                           JOIN iam_work_connection_history h USING(test_id)
                           WHERE h.connection_id='{slot["second"]["connection"]}' AND r.passed),
            'tests', (SELECT count(*) FROM iam_work_connection_test_results r
                      JOIN iam_work_connection_history h USING(test_id)
                       WHERE h.connection_id='{slot["connection"]}' AND r.passed),
            'failed_tests', (SELECT count(*) FROM iam_work_connection_test_results r
                             JOIN iam_work_connection_history h USING(test_id)
                             WHERE h.connection_id='{slot["connection"]}' AND NOT r.passed),
            'factors', (SELECT count(*) FROM totp_credentials WHERE user_id='{subject}' AND last_used_step IS NOT NULL),
            'open_sessions', (SELECT count(*) FROM iam_browser_states WHERE kind='session' AND NOT terminated
                              AND user_id IN (SELECT user_id FROM provider_tokens WHERE provider IN ('orion','nova','lyra','vega','altair'))),
            'users_delta', (SELECT count(*) FROM users) - {users})""", database))
        observed["grants_delta"] = int(self.sql(grants, database + "_hive")) - previous
        observed.update(lab.effects())
        observed["interrupted_saml"] = interrupted
        observed["outstanding"] = settled_work_proofs(self.sql, database + "_orion")
        require(observed == evidence.LDAP_CORRELATION and all(evidence.integer(v) for v in observed.values()),
                "E2E_WORK_LDAP_EFFECTS")
        return observed

    def profile_owner(self, account):
        run = self.state["run_id"]
        subject = account["id"]
        require(re.fullmatch(r"[a-f0-9]{32}", run) and self.session_replica.writer == "k6_" + run
                and re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", subject)
                and account["email"] == f"{run}-owner-omitted@example.invalid", "E2E_PROFILE_OWNER")
        return subject, f"{run}-link-omitted@example.invalid"

    def verify_address_record(self, account, *, confirmed):
        subject, email = self.profile_owner(account)
        # Distinguish the saved-row proof from the platform's signup flag.
        result = self.sql(
            "SELECT count(*) FROM public.user_emails e JOIN public.profile_email_verifications p "
            "ON p.address_id=e.id AND p.user_id=e.user_id AND p.email=e.email COLLATE \"C\" "
            f"WHERE e.user_id='{subject}' AND e.email='{email}' AND NOT e.is_primary AND NOT e.is_verified "
            f"AND (p.confirmed_at IS NOT NULL) IS {'TRUE' if confirmed else 'FALSE'} "
            "AND (SELECT count(*) FROM public.rustycog_outbox_events o "
            f"WHERE o.aggregate_id=e.user_id AND o.event_type='profile_email_verification_requested')=1;",
            self.session_replica.writer)
        require(result == "1", "E2E_PROFILE_SAVED_ROW")

    def request_profile_confirmation(self, account):
        subject, email = self.profile_owner(account)
        with self.mailbox.capture(smtp_mailbox.PROFILE, [email]) as receive:
            self.scenario(PROFILE_REQUEST_CASE, browser_account=account)
            self.verify_address_record(account, confirmed=False)
            return {"run_id": self.state["run_id"], "token": receive({email: subject})[email]}

    def run_invitation_create(self, accounts):
        run = self.state["run_id"]
        owner, other = accounts["auth-browser-logout"], accounts["owner-attested"]
        require(re.fullmatch(r"[a-f0-9]{32}", run) and self.session_replica.writer == "k6_" + run
                and owner["email"] == f"{run}-auth-browser-logout@example.invalid"
                and other["email"] == f"{run}-owner-attested@example.invalid"
                and owner["id"] != other["id"] and all(smtp_mailbox.UUID.fullmatch(a["id"]) for a in (owner, other)),
                "E2E_INVITATION_SCOPE")
        # Reuse the bound-browser organization creation fixture on this
        # disposable shard, without granting anything to the second account.
        if "auth-browser-logout" not in self.state["completed_cases"]:
            self._run_private_fixture("auth-browser-logout", owner, "fixture-invitation-owner")
        organization = self.work_organization(owner, f"k6-browser-{run}-live")
        fresh = self.sql(
            "SELECT NOT EXISTS (SELECT 1 FROM organization_members "
            f"WHERE organization_id='{organization}' AND user_id='{other['id']}' "
            "AND issuer='https://127.0.0.1:18443/iam') AND NOT EXISTS "
            f"(SELECT 1 FROM organization_invitations WHERE organization_id='{organization}');",
            self.session_replica.writer + "_hive")
        require(fresh == "t", "E2E_INVITATION_NOT_FRESH")
        fixture = {"run_id": run, "owner": owner, "other": other, "organization": organization}
        email = other["email"]
        with self.mailbox.capture(smtp_mailbox.INVITATION, [email]) as receive:
            self.scenario(INVITATION_CREATE, browser_account=fixture)
            token = receive({email: organization}, inviter=owner["id"])[email]
        return fixture, {"run_id": run, "organization": organization, "recipient": email, "token": token}

    def run_invitation_accept(self, fixture, delivery):
        require(self.state["completed_cases"][-1:] == [INVITATION_CREATE]
                and delivery.keys() == {"run_id", "organization", "recipient", "token"}
                and delivery["run_id"] == self.state["run_id"] == fixture["run_id"]
                and delivery["organization"] == fixture["organization"]
                and delivery["recipient"] == fixture["other"]["email"]
                and re.fullmatch(r"[a-f0-9]{64}", delivery["token"]), "E2E_INVITATION_RECEIPT")
        self.scenario(INVITATION_ACCEPT, browser_account=fixture, delivery=delivery)
        # k6 must observe the immediate grant before any parent-side waiting.
        self.require_projection(fixture["organization"], "member_joined")

    def run_san(self):
        self.scenario("auth-envoy-san-good")
        good = self.snapshot()
        try:
            self.state["certificate_phase"] = "uncertain"
            self.r.save()
            self.certificate("bad")
            self.scenario("auth-envoy-san-bad")
            bad = self.snapshot()
        finally:
            self.restore()
        restored = self.snapshot()
        evidence.accept_san(good, bad, restored, [tuple(self.state["edge_identity"])] * 3)
        return good, bad, restored

    def run_oauth(self):
        run = self.state["run_id"]
        require(re.fullmatch(r"[a-f0-9]{32}", run), "E2E_OAUTH_DB_SCOPE")
        self.prepare_oauth_forward()
        subject = int.from_bytes(sha256(run.encode()).digest()[:8], "big") & ((1 << 63) - 1)
        before = self.snapshot()
        _, raw = self.http("https://localhost:18445/observations")
        provider_before = strict_json(raw)
        sql = f"""
            WITH candidate AS (
                SELECT u.id FROM users u JOIN user_emails e ON e.user_id=u.id
                WHERE u.username='{run}' AND e.email='{run}@example.invalid'
                      AND e.is_primary AND e.is_verified
            ), matching AS (
                SELECT c.id FROM candidate c
                WHERE (SELECT count(*) FROM provider_tokens p WHERE p.user_id=c.id) = 1
                  AND EXISTS (SELECT 1 FROM provider_tokens p WHERE p.user_id=c.id
                      AND p.provider='github' AND p.provider_user_id='{subject}')
                  AND NOT EXISTS (SELECT 1 FROM refresh_tokens r WHERE r.user_id=c.id)
            )
            SELECT json_build_object('users',(SELECT count(*) FROM users),
                'outbox',(SELECT count(*) FROM rustycog_outbox_events),
                'matching_accounts',(SELECT count(*) FROM matching),
                'terminated_sessions',(SELECT count(*) FROM iam_browser_states s JOIN matching m
                    ON m.id=s.user_id WHERE s.kind='session' AND s.terminated))
        """
        db_before = strict_json(self.sql(sql, self.state["values"]["database"]))
        self.scenario("auth-oauth-browser")
        _, raw = self.http("https://localhost:18445/observations")
        provider_after = strict_json(raw)
        db_after = strict_json(self.sql(sql, self.state["values"]["database"]))
        after = self.snapshot()
        return evidence.accept_oauth(before, after, provider_before, provider_after, db_before, db_after, run)

    def link_email_state(self, owners):
        run = self.state["run_id"]
        database = self.state["values"]["database"]
        require(re.fullmatch(r"[a-f0-9]{32}", run) and database == "k6_" + run, "E2E_LINK_EMAIL_DB_SCOPE")
        require(tuple(owners) == LINK_PROFILES and all(
            re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", account["id"])
            and account["email"] == f"{run}-owner-{profile}@example.invalid"
            for profile, account in owners.items()), "E2E_LINK_EMAIL_OWNERS")
        require(len({account["id"] for account in owners.values()}) == len(LINK_PROFILES),
                "E2E_LINK_EMAIL_OWNER_CARDINALITY")
        pairs = ", ".join(f"('{profile}', '{account['id']}')" for profile, account in owners.items())
        # Return only counts from the writer; no identity or credential value is exported.
        query = f"""
            WITH examples(kind, owner) AS (VALUES {pairs}), observed AS (
                SELECT kind, u.id,
                    u.password_hash IS NOT NULL AS has_password,
                    (SELECT count(*) FROM user_emails e WHERE e.user_id = u.id) AS emails,
                    (SELECT count(*) FROM user_emails e WHERE e.user_id = u.id
                        AND e.email = '{run}-owner-' || kind || '@example.invalid'
                        AND e.is_primary AND e.is_verified) AS primary_preserved,
                    (SELECT count(*) FROM user_emails e WHERE e.user_id = u.id
                        AND e.email = '{run}-link-' || kind || '@example.invalid' AND NOT e.is_primary
                        AND e.is_verified = (kind = 'attested')) AS secondary,
                    (SELECT count(*) FROM provider_tokens p WHERE p.user_id = u.id) AS methods,
                    (SELECT count(*) FROM provider_tokens p WHERE p.user_id = u.id
                        AND p.provider = 'github' AND p.provider_user_id = '{run}-link-' || kind) AS new_method,
                    (SELECT count(*) FROM refresh_tokens r WHERE r.user_id = u.id) AS refreshes,
                    (SELECT count(*) FROM iam_browser_states s WHERE s.user_id = u.id
                        AND s.kind = 'session' AND NOT s.terminated) AS active_sessions,
                    (SELECT count(*) FROM iam_browser_states s WHERE s.user_id = u.id
                        AND s.kind = 'session' AND s.terminated) AS closed_sessions
                FROM examples LEFT JOIN users u ON CAST(u.id AS TEXT) = owner
            )
            SELECT json_build_object(
                'users', (SELECT count(*) FROM users),
                'outbox', (SELECT count(*) FROM rustycog_outbox_events),
                'owners', count(id),
                'primary_preserved', count(*) FILTER (WHERE primary_preserved = 1),
                'attested_secondary', count(*) FILTER (WHERE kind = 'attested' AND secondary = 1),
                'unproved_secondary', count(*) FILTER (WHERE kind <> 'attested' AND secondary = 1),
                'password_owners', count(*) FILTER (WHERE has_password),
                'new_method', count(*) FILTER (WHERE new_method = 1),
                'saved_emails', coalesce(sum(emails), 0),
                'refreshes', coalesce(sum(refreshes), 0),
                'active_sessions', coalesce(sum(active_sessions), 0),
                'closed_sessions', coalesce(sum(closed_sessions), 0),
                'extra_rows', count(*) FILTER (WHERE id IS NOT NULL AND (emails <> 1 + secondary OR methods <> new_method))
            ) FROM observed
        """
        return strict_json(self.sql(query, database))

    def run_link_email(self, owners):
        before = self.snapshot()
        _, raw = self.http("https://localhost:18445/observations")
        provider_before = strict_json(raw)
        db_before = self.link_email_state(owners)
        self.scenario(evidence.LINK_EMAIL_CASE, browser_account={"run_id": self.state["run_id"], "accounts": owners})
        _, raw = self.http("https://localhost:18445/observations")
        provider_after = strict_json(raw)
        db_after = self.link_email_state(owners)
        after = self.snapshot()
        return evidence.accept_link_email(before, after, provider_before, provider_after,
                                          db_before, db_after, self.state["run_id"])


def prepare(directory, cli_directory, browser_directory, image_directory, *, shard=None):
    hosted()
    if shard is not None:
        require(shard in SHARDS, "E2E_UNKNOWN_SHARD")
    harness = os.environ["GITHUB_SHA"]
    if premerge_job(os.environ):
        harness = os.environ.get("K6_PR_TARGET_SHA", "")
        require(re.fullmatch(r"[a-f0-9]{40}", harness)
                and command(["git", "rev-parse", "HEAD"], cwd=ROOT) == harness, "E2E_PR_HARNESS_SHA")
    os.umask(0o077)
    root = new_output(str(Path(directory).resolve()))
    (root / "public").mkdir(mode=0o700)
    run = uuid.uuid4().hex
    cli_directory = Path(cli_directory).resolve()
    hashes = strict_json((cli_directory / "hashes.json").read_bytes())
    tools = {name: {"path": str(cli_directory / name), "sha256": hashes[name]} for name in ("kind", "helm", "kubectl")}
    for name in ("openssl", "certutil", "docker", "ldd"):
        path = shutil.which(name)
        require(path is not None, "E2E_HOST_TOOL_MISSING")
        tools[name] = {"path": path, "sha256": sha(path)}
    tools.update(browser_profile.tools(browser_directory))
    images_root = Path(image_directory).resolve()
    images = strict_json((images_root / "verified/provenance.json").read_bytes())
    if premerge_job(os.environ):
        require(images["target_sha"] == harness, "E2E_PR_IMAGE_SHA")
    local_daemon = images.get("archive_mode") == "local_daemon"
    if local_daemon:
        require(images.get("archive_sha256") is None, "E2E_IMAGE_ARCHIVE_CHANGED")
    else:
        require(sha(images_root / "verified/images.tar.gz") == images["archive_sha256"], "E2E_IMAGE_ARCHIVE_CHANGED")
    state = {"version": 1, "run_id": run, "name": "k6-" + run, "job_run_id": os.environ["GITHUB_RUN_ID"],
        "job_attempt": os.environ["GITHUB_RUN_ATTEMPT"], "cluster": "k6-e2e-" + os.environ["GITHUB_RUN_ID"] + "-" + os.environ["GITHUB_RUN_ATTEMPT"],
         "kubeconfig": str(root / "private/kubeconfig"), "tools": tools, "values": inputs.fresh(run), "images": images,
         "harness_sha": harness,
        "host": socket.gethostname(), "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
        "resources": [], "processes": [], "completed_cases": [], "process_evidence": {}, "certificate_phase": "good",
        "restoration": "NOT_REQUIRED", "verdict": "NOT_RUN", "cleanup": {"status": "NOT_RUN"}, "volumes": []}
    if shard is not None:
        state["shard"] = shard
    runtime = Runtime(root, state)
    runtime.save()
    Campaign(runtime).publish("selection.json", evidence.selection_receipt(run, harness, images["target_sha"]))
    state["before_containers"] = sorted(runtime.container_ids())
    state["before_volumes"] = runtime.docker(["volume", "ls", "--format", "{{.Name}}"]).decode().splitlines()
    state["known_images"] = sorted(runtime.image_ids())
    runtime.save()
    state["browser_preflight"] = browser_profile.preflight(tools, runtime.cli)
    runtime.save()
    if shard_needs_browser(evidence.CATALOG, shard):
        campaign_browser.prepare(runtime, browser_directory)
    if not local_daemon:
        try:
            runtime.docker(["image", "load", "--input", str(images_root / "verified/images.tar.gz")], timeout=180)
        finally:
            runtime.observe_images()
    for role, item in images["roles"].items():
        actual = strict_json(runtime.docker(["image", "inspect", item["tag"]]))[0]
        require(actual["Id"] == item["image_id"] and actual["Architecture"] == "amd64" and actual["Os"] == "linux", "E2E_LOADED_IMAGE_ID")
        labels = actual["Config"]["Labels"]
        require(labels["org.opencontainers.image.revision"] == images["target_sha"]
                and labels["aiforall.dev.sdk-revision"] == images["sdk_sha"], "E2E_LOADED_IMAGE_PROVENANCE")
    return Campaign(runtime)


def load(directory):
    hosted()
    root = Path(directory).resolve()
    private_path(root, directory=True)
    state = strict_json((root / "private/state.json").read_bytes())
    require(state["version"] == 1 and state["job_run_id"] == os.environ["GITHUB_RUN_ID"]
            and state["job_attempt"] == os.environ["GITHUB_RUN_ATTEMPT"], "E2E_STATE_OWNER")
    return Campaign(Runtime(root, state))


def packaging_inputs(images):
    """Identify the admitted inputs independently of each runner's Docker output."""
    roles = images["roles"]
    artifacts = {role: roles[role]["artifact"] for role in ROLES}
    artifacts["web"] = roles[RECOVERY_ROLE]["web"]["artifact"]
    recipes = {role: {key: roles[role][key] for key in ("dockerfile_sha256", "manifest")}
               for role in ROLES}
    common = dict(runtime=images["runtime"], entrypoint=images["entrypoint_sha256"],
                  profile=images["cargo_profile"], instrumentation=images["instrumentation"],
                  recipes=recipes, web=roles[RECOVERY_ROLE]["web"]["files"])
    fingerprint = sha256(json.dumps(common, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    return dict(run_id=images["producer_run_id"], attempt=images["producer_attempt"],
                artifacts={role: {k: item[k] for k in ("id", "digest")} for role, item in artifacts.items()},
                inputs_sha256=fingerprint)


def finish(campaign):
    state = campaign.state
    browser_cleanup = True
    try:
        campaign_browser.clean(campaign.r)
    except Exception:
        browser_cleanup = False
        state["verdict"] = "FAIL"
        campaign.r.save()
    try:
        campaign.restore()
    except Exception:
        state["restoration"] = "FAIL"
        state["verdict"] = "FAIL"
        campaign.r.save()
    try:
        discard_delivery_inputs(campaign.root)
        if campaign.mailbox is not None:
            campaign.mailbox.clear()
    except Exception:
        state["mail_cleanup_failed"] = True
        state["verdict"] = "FAIL"
        campaign.r.save()
    try:
        cleanup = campaign.r.close()
    except Exception:
        cleanup = {"status": "FAIL", "owned_running": None, "errors": ["CLEANUP_UNPROVEN"]}
        state["cleanup"] = cleanup
    if not browser_cleanup:
        cleanup.update(status="FAIL", owned_running=None)
        cleanup.setdefault("errors", []).append("BROWSER_CONTAINER_CLEANUP_UNPROVEN")
        state["cleanup"] = cleanup
    if state.get("mail_cleanup_failed"):
        cleanup.update(status="FAIL", owned_running=None)
        cleanup.setdefault("errors", []).append("MAIL_CLEANUP_UNPROVEN")
    cases = campaign.root / "private" / "cases"
    attempts = {path.name.removesuffix(".attempt") for path in cases.glob("*.attempt")} if not cases.is_symlink() else set()
    if cases.is_symlink():
        cleanup.update(status="FAIL", owned_running=None)
        cleanup.setdefault("errors", []).append("CHILD_CASE_DIRECTORY_UNPROVEN")
    if any(state.get("process_evidence", {}).get(case, {}).get("cleanup") is not True for case in attempts):
        cleanup.update(status="FAIL", owned_running=None)
        cleanup.setdefault("errors", []).append("CHILD_CLEANUP_UNPROVEN")
        state["cleanup"] = cleanup
    if cleanup["status"] != "PASS":
        state["verdict"] = "FAIL"
    state["cleanup"] = cleanup
    campaign.publish("cleanup.json", cleanup)
    browser_state = state.get("browser_container", {})
    bridge_state = state.get("work_connect_browser", {})
    ldap_state = state.get("ldap_browser", {})
    ad_state = state.get("ad_browser", {})
    campaign.publish("browser.json", {"launcher": "docker-host-network-disposable-runner", "image_id": browser_state.get("image_id"),
        "profile": browser_state.get("profile_facts"), "policy": browser_state.get("policy"),
        "work_connect": {key: bridge_state.get(key) for key in ("cleanup", "container_exit", "result")},
        "ldap": {key: ldap_state.get(key) for key in ("cleanup", "container_exit", "result")},
        "ad_contract": {key: ad_state.get(key) for key in ("cleanup", "container_exit", "result")},
        "cleanup": browser_state.get("cleanup"), "container_exit": browser_state.get("container_exit"), "result": browser_state.get("result")})
    with (campaign.public / "browser-docker-resources.jsonl").open("w", encoding="utf-8") as target:
        for item in campaign_browser.browser_receipts(campaign.r):
            target.write(json.dumps(item, sort_keys=True) + "\n")
    records = campaign.r.receipts()
    with (campaign.public / "docker-resources.jsonl").open("w", encoding="utf-8") as target:
        for item in records:
            target.write(json.dumps(item, sort_keys=True) + "\n")
    report_payload = {"version": 1, "run_id": state["run_id"], "verdict": state["verdict"],
        "diagnostic": state.get("diagnostic"), "browser_diagnostic": state.get("browser_diagnostic"),
        "chromium_diagnostic": state.get("chromium_diagnostic"), "browser_preflight": state.get("browser_preflight"),
        "restoration": state["restoration"], "completed_cases": state["completed_cases"], "cleanup": cleanup["status"],
        "stage": state.get("stage"), "resources": state.get("resources", [])}
    if state.get("shard") is not None:
        report_payload["shard"] = state["shard"]
    if state.get("failed_cases"):
        report_payload["failed_cases"] = state["failed_cases"]
    campaign.publish("report.json", report_payload)
    provenance = {"harness_sha": state.get("harness_sha") or os.environ["GITHUB_SHA"], "target_sha": state["images"]["target_sha"],
        "sdk_sha": state["images"]["sdk_sha"], "packaging_sha": state["images"]["harness_sha"],
        "images": {role: value["image_id"] for role, value in state["images"]["roles"].items()},
        "tools": {name: {key: value for key, value in pin.items() if key != "path"} for name, pin in state["tools"].items()}}
    if state.get("shard") is not None:
        provenance["inputs"] = packaging_inputs(state["images"])
    campaign.publish("provenance.json", provenance)
    campaign.r.save()


def print_shard_failures(campaign):
    """Emit sanitized itemized failures one by one directly to shard stdout."""
    if not campaign:
        return
    import reporting
    run_id = campaign.state.get("run_id")
    completed = set(campaign.state.get("completed_cases") or [])
    processes = campaign.state.get("process_evidence") or {}
    for case, process in processes.items():
        if case in completed:
            continue
        info = reporting.failure_details(case, process, run_id)
        if info is None:
            continue
        detail, observed, _ = info
        print("E2E failure: " + detail)
        statuses = reporting.validated_failure_statuses(
            case, process.get("check_failure_statuses") if isinstance(process, dict) else None
        )
        for check, counts in sorted(observed.items()):
            if counts.get("fails"):
                suffix = f" (HTTP {statuses[check]})" if check in statuses else ""
                print(f"E2E failed check: {case}.{check}: {reporting.check_counts(counts)}{suffix}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("run", "clean"))
    parser.add_argument("--directory", type=Path, required=True)
    parser.add_argument("--cli-directory", type=Path)
    parser.add_argument("--browser-directory", type=Path)
    parser.add_argument("--image-directory", type=Path)
    parser.add_argument("--shard", choices=SHARDS)
    args = parser.parse_args()
    if args.action == "run" and args.shard is None:
        parser.error("run requires --shard; AD and LDAP each need their own disposable cluster")
    os.umask(0o077)
    campaign = None
    try:
        if args.action == "clean":
            if not (args.directory / "private/state.json").exists():
                print("No E2E runtime was admitted; no cleanup authority acquired")
                return 0
            campaign = load(args.directory)
            finish(campaign)
            return 0 if campaign.state["cleanup"]["status"] == "PASS" else 1
        require(all(value is not None for value in (args.cli_directory, args.browser_directory, args.image_directory)), "E2E_INPUTS_REQUIRED")
        campaign = prepare(args.directory, args.cli_directory, args.browser_directory, args.image_directory, shard=args.shard)

        def interrupted(_signal, _frame):
            raise Refused("E2E_INTERRUPTED")

        signal.signal(signal.SIGTERM, interrupted)
        campaign.bootstrap()
        campaign.run_cases(shard=args.shard)
        campaign.state["verdict"] = "PASS"
    except BaseException as error:
        if campaign is None and (args.directory / "private/state.json").exists():
            campaign = load(args.directory)
        if campaign:
            campaign.state["verdict"] = "FAIL"
            campaign.state["diagnostic"] = error.code if isinstance(error, Rejected) else str(error) if isinstance(error, (Refused, evidence.EvidenceError)) else "E2E_UNCLASSIFIED_" + type(error).__name__
            campaign.r.save()
    finally:
        if campaign and args.action == "run":
            try:
                finish(campaign)
            except Exception:
                campaign.state["verdict"] = "FAIL"
                campaign.r.save()
    if campaign and campaign.state["verdict"] == "PASS" and campaign.state["cleanup"]["status"] == "PASS":
        executed = shard_cases(evidence.CATALOG, args.shard)
        checks = sum(len(evidence.CATALOG[case]["checks"]) for case in executed)
        print(f"Ubuntu k6 E2E PASS; {len(executed)} cases, {checks} checks and parent deltas; cleanup PASS")
        return 0
    print_shard_failures(campaign)
    print("Three-scenario Ubuntu E2E failed or incomplete; no compiler fallback")
    return 1


if __name__ == "__main__":
    sys.exit(main())
