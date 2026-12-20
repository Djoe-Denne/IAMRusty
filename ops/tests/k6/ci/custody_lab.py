"""Disposable TLS Transit authority and writer observations for organization custody."""
import json
import re
import subprocess
import sys
import uuid

from binaries import ROOT, Refused, require, strict_json
from recovery_mesh import secret_volume
from runtime import NS
from work_connect_peers import operator_phases

sys.path.insert(0, str(ROOT / "ops/tests"))
from custody.openbao import Authority, FixtureError
from custody import password_authority

IMAGE = "openbao/openbao:2.6.2@sha256:11fd73a2102cda9c55d5d881a8c3210303146a7ec1e8ac76f526e175c6d24641"
PORT = 18451
VERIFIER_PORT = 18453
PHASES = ("project", "rotate", "refuse", "allow", "refuse-job", "allow-job")
MODES = ("shared", "dedicated", "enterprise")


def _uuid(value):
    require(type(value) is str and re.fullmatch(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}", value)
            and uuid.UUID(value).int != 0, "E2E_CUSTODY_ID")
    return value


def _check_secret(campaign, name):
    receipt = campaign.receipt("Secret", name)
    uid = campaign.r.k(["get", "secret", name, "-o", "jsonpath={.metadata.uid}"]).decode("ascii").strip()
    require(receipt["name"] == name and receipt["uid"] == uid, "E2E_CUSTODY_SECRET_CHANGED")


def _deploy(campaign, *, verifier=False):
    # Separate TLS identities, network policies, in-memory stores and operators.
    role, receiver, port = (("verifier", "iam", VERIFIER_PORT) if verifier
                            else ("transit", "mesh-hive", PORT))
    name = campaign.state["name"] + "-" + role
    host = f"{name}.{NS}.svc.cluster.local"
    labels = {"aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": role}
    root = campaign.root / "private/pki"
    origin = f"https://{host}:8443"
    config = {"api_addr": origin, "disable_mlock": True, "disable_clustering": True, "ui": False,
              "storage": {"inmem": {}}, "listener": {"tcp": {
                  "address": "0.0.0.0:8443", "tls_cert_file": "/tls/transit.crt",
                  "tls_key_file": "/tls/transit.key", "tls_min_version": "tls13"}}}
    files = {f"transit.{ext}": (root / f"{role}.{ext}").read_bytes() for ext in ("crt", "key")}
    files["server.json"] = json.dumps(config)
    campaign.secret(name, files)
    campaign.create({"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": {"name": name},
                     "spec": {"podSelector": {"matchLabels": labels}, "policyTypes": ["Ingress", "Egress"],
                              "egress": [], "ingress": [{
                                  "from": [{"podSelector": {"matchLabels": {**labels, "aiforall.dev/k6-role": receiver}}}],
                                  "ports": [{"port": 8443, "protocol": "TCP"}]}]}})
    campaign.create({"apiVersion": "v1", "kind": "Service", "metadata": {"name": name},
                     "spec": {"selector": labels, "ports": [{"name": "https", "port": 8443}]}})
    container = {
        "name": "transit", "image": IMAGE, "imagePullPolicy": "IfNotPresent",
        "command": ["bao", "server", "-config=/tls/server.json"],
        "ports": [{"containerPort": 8443, "name": "https"}],
        "readinessProbe": {"tcpSocket": {"port": "https"}, "periodSeconds": 2, "timeoutSeconds": 2},
        "securityContext": {"readOnlyRootFilesystem": True, "allowPrivilegeEscalation": False,
                            "capabilities": {"drop": ["ALL"]}},
        "resources": {"requests": {"cpu": "50m", "memory": "64Mi"}, "limits": {"cpu": "2", "memory": "512Mi"}},
        "volumeMounts": [{"name": "tls", "mountPath": "/tls", "readOnly": True}],
    }
    campaign.create({"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": name},
                     "spec": {"replicas": 1, "strategy": {"type": "Recreate"}, "selector": {"matchLabels": labels},
                              "template": {"metadata": {"labels": labels}, "spec": {
                                  "automountServiceAccountToken": False, "enableServiceLinks": False,
                                  "securityContext": {"runAsNonRoot": True, "runAsUser": 1000, "runAsGroup": 1000,
                                                      "fsGroup": 1000, "seccompProfile": {"type": "RuntimeDefault"}},
                                  "volumes": [secret_volume("tls", name, sorted(files))], "containers": [container]}}}})
    campaign.rollout(name)
    campaign.forward(role, port, 8443)
    authority = Authority(port, root / "ca.crt")
    authority.initialize()
    return authority, origin


def configure_verifier(campaign, files):
    run = campaign.state["run_id"]
    require(re.fullmatch(r"[a-f0-9]{32}", run) and campaign.state["name"] == "k6-" + run
            and campaign.state["values"]["database"] == "k6_" + run
            and "password.token" not in files and all(
                "[password_verifier]" not in files[key] for key in ("development.toml", "k6.toml")),
            "E2E_VERIFIER_SCOPE")
    try:
        authority, origin = _deploy(campaign, verifier=True)
        require(origin == f'https://k6-{run}-verifier.{NS}.svc.cluster.local:8443', "E2E_VERIFIER_ORIGIN")
        credential = password_authority.provision(authority)
    except FixtureError:
        raise Refused("E2E_VERIFIER_PROVIDER") from None
    reference = str(uuid.uuid4())
    policy = f"""
[password_verifier]
profile = "standard"
tls_group = "X25519MLKEM768"
origin = "{origin}"
ca_file = "/app/certs/ca.crt"
token_file = "/app/config/password.token"
key_id = "{reference}"
version = 1
workers = 2
"""
    files["password.token"] = credential
    for key in ("development.toml", "k6.toml"):
        files[key] += policy
    # The operator stays in the parent process, outside serialized campaign state.
    return authority, reference


def _binding_state(campaign, subject, reference):
    subject, reference = _uuid(subject), _uuid(reference)
    database = campaign.state["values"]["database"]
    run = campaign.state["run_id"]
    require(re.fullmatch(r"[a-f0-9]{32}", run) and database == "k6_" + run, "E2E_VERIFIER_DATABASE")
    # Return counts only. No raw verifiers or credentials in reports or stdout.
    query = f"""
        SELECT json_build_object(
            'protected', count(*) FILTER (WHERE
                password_hash LIKE '$oodhive-v1$standard$argon2id-v19-m524288-t3-p4${reference}$1$%'
                AND length(password_hash) <= 255
                AND split_part(password_hash,'$',7) ~ '^[A-Za-z0-9_-]{{22}}$'
                AND split_part(password_hash,'$',8) ~ '^(vault|bao):v1:[A-Za-z0-9+/]{{86}}==$'
                AND array_length(string_to_array(password_hash,'$'),1) = 8),
            'failures', sum(password_failure_count),
            'active', (SELECT count(*) FROM iam_browser_states
                       WHERE user_id='{subject}' AND kind='session' AND NOT terminated))
        FROM users WHERE id='{subject}' AND NOT password_sign_in_disabled
    """
    result = strict_json(campaign.sql(query, database, record_stage=False))
    require(type(result) is dict and all(type(value) is int for value in result.values()),
            "E2E_VERIFIER_WRITER_TYPES")
    return result


def run_binding(campaign, account, case):
    authority, reference = campaign.verifier
    require(case == "auth-browser-password-binding"
            and account["email"] == f'{campaign.state["run_id"]}-{case}@example.invalid',
            "E2E_VERIFIER_ACCOUNT")
    subject = _uuid(account["id"])
    baseline = {"protected": 1, "failures": 0, "active": 0}
    require(_binding_state(campaign, subject, reference) == baseline, "E2E_VERIFIER_SIGNUP")

    def apply(phase):
        require(phase in ("refuse", "allow"), "E2E_VERIFIER_PHASE")
        require(_binding_state(campaign, subject, reference) == {**baseline, "active": 1},
                "E2E_VERIFIER_OUTAGE_STATE")
        password_authority.authorize(authority, phase == "allow")

    try:
        with operator_phases(("refuse", "allow"), apply, "E2E_VERIFIER_INCOMPLETE") as phases:
            campaign.scenario(case, browser_account={**account, "phases": phases})
    except FixtureError:
        raise Refused("E2E_VERIFIER_OPERATOR") from None
    final = _binding_state(campaign, subject, reference)
    require(final == baseline, "E2E_VERIFIER_FINAL_STATE")
    return final


def _activate(campaign, authority, origin, tenants):
    """Only Hive receives the restricted action tokens. Pin the rollout by UID."""
    deployment = campaign.receipt("Deployment", campaign.state["name"] + "-mesh-hive")
    old = campaign.state["name"] + "-companions-hive"
    _check_secret(campaign, old)
    updated = old + "-kms"
    files = dict(campaign.custody_source)
    references = {}
    for mode, org in zip(MODES, tenants, strict=True):
        key = "test-" + mode
        token = authority.provision(key)
        metadata = authority.metadata(key, token)
        require(metadata["name"] == key and metadata["type"] == "aes256-gcm96"
                and metadata["latest_version"] == 1 and metadata["derived"] is True
                and metadata["convergent_encryption"] is False and metadata["deletion_allowed"] is False
                and metadata["exportable"] is False and metadata["allow_plaintext_backup"] is False,
                "E2E_CUSTODY_KEY_POLICY")
        filename = "wrap-" + mode
        files[filename] = token
        references[mode] = str(uuid.uuid4())
        files["k6.toml"] += f"""
[[custody]]
reference = "{references[mode]}"
tls_group = "X25519MLKEM768"
mode = "{mode}"
origin = "{origin}"
key = "{key}"
ca_file = "/app/certs/ca.crt"
token_file = "/app/config/{filename}"
"""
        if mode != "shared":
            files["k6.toml"] += f'organization = "{_uuid(org)}"\n'
    require(len({files["wrap-" + mode] for mode in MODES}) == 3, "E2E_CUSTODY_CREDENTIAL_REUSE")
    campaign.secret(updated, files)
    _check_secret(campaign, updated)
    volumes = strict_json(campaign.r.k(["get", "deployment", deployment["name"], "-o",
                                       "jsonpath={.spec.template.spec.volumes}"]))
    index, = [index for index, volume in enumerate(volumes) if volume["name"] == "config"]
    prefix = f"/spec/template/spec/volumes/{index}"
    patch = [{"op": "test", "path": "/metadata/uid", "value": deployment["uid"]},
             {"op": "test", "path": prefix + "/name", "value": "config"},
             {"op": "test", "path": prefix + "/secret/secretName", "value": old},
             {"op": "replace", "path": prefix, "value": secret_volume("config", updated, sorted(files))}]
    campaign.r.k(["patch", "deployment", deployment["name"], "--type=json", "-p", json.dumps(patch), "-o", "name"])
    campaign.rollout(deployment["name"])
    _check_secret(campaign, updated)
    require(any(volume["name"] == "config" and volume["secret"]["secretName"] == updated
                for volume in campaign.pod("mesh-hive")["spec"]["volumes"]), "E2E_CUSTODY_RECEIVER")
    return references


def _transport(campaign, origin):
    """Verify the new Hive receiver can reach its own unsealed provider over trusted TLS."""
    require(origin == f'https://{campaign.state["name"]}-transit.{NS}.svc.cluster.local:8443',
            "E2E_CUSTODY_ORIGIN")
    pod = campaign.pod("mesh-hive")["metadata"]
    status = campaign.r.k([
        "exec", pod["name"], "-c", "hive", "--", "curl", "--disable", "--silent",
        "--noproxy", "*", "--cacert", "/app/certs/ca.crt", "--max-time", "5",
        "--output", "/dev/null", "--write-out", "%{http_code}", origin + "/v1/sys/health",
    ], timeout=10)
    require(status == b"200", "E2E_CUSTODY_HEALTH")
    require(campaign.pod("mesh-hive")["metadata"]["uid"] == pod["uid"], "E2E_CUSTODY_RECEIVER")


def failure_observation(campaign):
    """Expose only the closed mode, operation and outcome of the last committed action."""
    try:
        value = campaign.sql(
            "SELECT i.choice,a.operation,a.outcome FROM hive_custody_audit a "
            "JOIN hive_creation_intents i USING (organization_id) ORDER BY a.sequence DESC LIMIT 1",
            campaign.state["values"]["database"] + "_hive", record_stage=False)
        if re.fullmatch(r"(shared|dedicated|enterprise)\|"
                        r"(created|verify|withdraw|restore|rotate|advance|backup|check_backup|rewrap_backup|read|write)\|"
                        r"(setup_required|passed|denied|conflict|binding_required|provider_refused|provider_unavailable|"
                        r"version_destroyed|verification_failed|writer_unavailable|scope_limit)", value):
            return value
    except (OSError, Refused, subprocess.SubprocessError):
        pass
    return "unavailable"


def _effects(campaign, project, organization):
    database = campaign.state["values"]["database"]
    org = _uuid(organization)
    resource = _uuid(project)
    result = strict_json(campaign.sql(f"""SELECT json_build_object(
        'policies',(SELECT count(*) FROM hive_custody WHERE policy->>'phase'='ready'),
        'versions',count(*),
        'fresh_keys',count(DISTINCT wrapped),
        'nonces',count(DISTINCT nonce),
        'rewrapped',count(*) FILTER (WHERE key_version=2 AND position('private-sentinel'::bytea IN ciphertext)=0),
        'snapshots',(SELECT count(*) FROM hive_protected_snapshots
                     WHERE organization_id='{org}' AND verified_at IS NOT NULL),
        'retained',(SELECT count(*) FROM hive_protected_copies WHERE organization_id='{org}' AND key_version=1),
        'restores',(SELECT count(*) FROM hive_custody_audit WHERE organization_id='{org}'
                    AND operation='restore' AND outcome='passed'),
        'refused_checks',(SELECT count(*) FROM hive_custody_audit WHERE organization_id='{org}'
                    AND operation='check_backup' AND outcome='provider_refused'),
        'refusals',(SELECT count(*) FROM hive_custody_audit WHERE organization_id='{org}'
                    AND operation='read' AND outcome='provider_refused')
        ) FROM hive_protected_records WHERE organization_id='{org}' AND object_id='{resource}' AND purpose='project'
        """, database + "_hive"))
    result["reference_only"] = int(campaign.sql(f"""SELECT count(*) FROM projects
        WHERE id='{resource}' AND owner_type='organization' AND owner_id='{org}'
        AND name='Protected project' AND description IS NULL AND content_id IS NOT NULL AND content_revision=1
        AND NOT EXISTS (SELECT 1 FROM rustycog_outbox_events WHERE aggregate_id='{resource}'
                        AND payload_json::text LIKE '%private-sentinel%')""", database + "_manifesto"))
    return result


def run(campaign, owner, case, expected):
    run_id = campaign.state["run_id"]
    tenants = tuple(_uuid(org) for org in campaign.work_tenants)
    require(re.fullmatch(r"[a-f0-9]{32}", run_id) and campaign.state["name"] == "k6-" + run_id
            and campaign.state["values"]["database"] == "k6_" + run_id
            and len(tenants) == len(set(tenants)) == 3, "E2E_CUSTODY_SCOPE")
    try:
        authority, origin = _deploy(campaign)
        references = _activate(campaign, authority, origin, tenants)
        _transport(campaign, origin)
        project = None

        def apply(phase):
            nonlocal project
            if phase == "project":
                project = _uuid(campaign.sql("SELECT id::text FROM projects WHERE owner_type='organization' "
                    f"AND owner_id='{tenants[2]}'", "k6_" + run_id + "_manifesto", record_stage=False))
                campaign.require_projection(project, "project_created")
            elif phase == "rotate":
                authority.rotate("test-enterprise")
            else:
                require(phase in ("allow", "refuse", "allow-job", "refuse-job"), "E2E_CUSTODY_ACTION")
                authority.authorize("test-enterprise", phase in ("allow", "allow-job"))

        with operator_phases(PHASES, apply, "E2E_CUSTODY_INCOMPLETE") as phases:
            campaign.scenario(case, browser_account={
                "run_id": run_id, "owner": owner, "other": campaign.archive_admin,
                "organizations": tenants, "references": references, "phases": phases})
        observed = _effects(campaign, project, tenants[2])
        require(observed == expected and all(type(value) is int for value in observed.values()),
                "E2E_CUSTODY_WRITER_EFFECTS")
        return observed
    except FixtureError:
        raise Refused("E2E_CUSTODY_PROVIDER") from None
