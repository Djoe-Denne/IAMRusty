"""Disposable TLS Transit authority and writer observations for organization custody."""
from contextlib import contextmanager, ExitStack
import json
import re
import subprocess
import sys
import uuid

from binaries import ROOT, Refused, require, strict_json
from browser_recovery import wait_for
from recovery_mesh import secret_volume
from runtime import NS
from work_connect_peers import operator_phases

sys.path.insert(0, str(ROOT / "ops/tests"))
from custody.openbao import Authority, FixtureError
from custody import password_authority
from custody_backup import verify as verify_physical_backup

IMAGE = "openbao/openbao:2.6.2@sha256:11fd73a2102cda9c55d5d881a8c3210303146a7ec1e8ac76f526e175c6d24641"
PORT = 18451
VERIFIER_PORT = 18453
PHASES = ("project", "rotate", "pause-settlement", "resume-settlement",
          "refuse", "allow", "refuse-job", "allow-job",
          "dedicated-v2", "dedicated-v3", "dedicated-loss", "editor-grant", "refuse-summary",
          "shared-project", "allow-summary")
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


_BROWSER_CHECK_DENY = re.compile(
    r"browser check denied.*?\bstage=(target|authorization_header|origin|dpop_header|missing_dpop|"
    r"live_session|payload_hash|proof_verify|replay_consumed|still_live) body_len=([0-9]{1,6})\b"
)


def browser_check_observation(campaign):
    """Expose only the last closed browser-check denial stage and body length."""
    try:
        pod = campaign.pod("browser-check")["metadata"]["name"]
        raw = campaign.r.k(["logs", pod, "-c", "ext-authz", "--tail=80"]).decode("utf-8", "replace")
        cleaned = re.sub(r"\x1b\[[0-9;]*m", "", raw)
        matches = _BROWSER_CHECK_DENY.findall(cleaned)
        if matches:
            stage, body_len = matches[-1]
            return f"{stage}:{body_len}"
        return "none"
    except (KeyError, OSError, Refused, TypeError, ValueError, subprocess.SubprocessError):
        return "unavailable"


def _trace_sources(campaign):
    """Pin each run-owned service instance across the entire custody exercise."""
    run = campaign.state["run_id"]
    require(campaign.state.get("shard") == "enterprise-custody" and re.fullmatch(r"[a-f0-9]{32}", run)
            and campaign.state["name"] == "k6-" + run, "E2E_CUSTODY_TRACE_SCOPE")
    sources = {}
    for service in ("hive", "manifesto"):
        pod = campaign.pod("mesh-" + service)
        status, = pod["status"]["containerStatuses"]
        require(status["name"] == service and status["ready"] is True and status["restartCount"] == 0,
                "E2E_CUSTODY_TRACE_RECEIVER")
        sources[service] = (pod["metadata"]["name"], pod["metadata"]["uid"], status["containerID"])
    return sources


def _verify_traces(campaign, before):
    """Keep raw logs in memory. Publish only the number of witnessed services."""
    require(_trace_sources(campaign) == before, "E2E_CUSTODY_TRACE_CHANGED")
    forbidden = (b"YWJjYWJj", b"vault:v", b"bao:v",
                 campaign.directory_material.access.encode("ascii"), campaign.directory_material.content.encode("ascii"))
    # Match the question by itself, including after query normalization.
    private_text = (b"private-sentinel", b"blue absent", b"flowers", b"birds")
    for service, command in (("hive", b"protect_project"), ("manifesto", b"private_project_content")):
        raw = campaign.r.k(["logs", before[service][0], "-c", service, "--tail=-1"])
        folded = raw.lower()
        require(not any(marker in raw for marker in forbidden)
                and not any(marker in folded for marker in private_text), "E2E_CUSTODY_TRACE_PRIVATE")
        require(any(command in line and b"One-shot command completed" in line for line in raw.splitlines()),
                "E2E_CUSTODY_TRACE_MISSING")
    require(_trace_sources(campaign) == before, "E2E_CUSTODY_TRACE_CHANGED")
    return len(before)


def _effects(campaign, project, organization):
    database = campaign.state["values"]["database"]
    org = _uuid(organization)
    mixed = _uuid(campaign.work_tenants[1])
    shared = _uuid(campaign.work_tenants[0])
    resource = _uuid(project)
    result = strict_json(campaign.sql(f"""SELECT json_build_object(
        'policies',(SELECT count(*) FROM hive_custody WHERE policy->>'phase'='ready'),
        'versions',count(*),
        'confirmed',(SELECT count(*) FROM hive_project_publications WHERE organization_id='{org}'
                     AND project_id='{resource}' AND committed),
        'unsettled',(SELECT count(*) FROM hive_project_publications WHERE committed IS NULL),
        'prepared',(SELECT count(*) FROM hive_project_preparations),
        'material_kinds',(SELECT count(DISTINCT purpose) FROM hive_protected_records
                          WHERE organization_id='{org}' AND object_id='{resource}' AND purpose<>'project'),
        'material_rows',(SELECT count(*) FROM hive_protected_records
                         WHERE organization_id='{org}' AND object_id='{resource}' AND purpose<>'project'),
        'material_keys',(SELECT count(DISTINCT wrapped) FROM hive_protected_records
                         WHERE organization_id='{org}' AND object_id='{resource}' AND purpose<>'project'
                         AND revision=2 AND key_version=2 AND position('private-sentinel'::bytea IN ciphertext)=0
                         AND position('YWJjYWJj'::bytea IN ciphertext)=0 AND position('flowers'::bytea IN ciphertext)=0),
        'material_copies',(SELECT count(*) FROM hive_protected_copies WHERE organization_id='{org}'
                           AND object_id='{resource}' AND purpose<>'project' AND key_version=2),
        'platform_material_scopes',(SELECT count(*) FROM (
            SELECT r.organization_id FROM hive_protected_records r JOIN hive_custody c USING (organization_id)
            WHERE r.purpose<>'project' AND r.organization_id IN ('{shared}', '{mixed}')
            GROUP BY r.organization_id HAVING count(*)=9 AND count(DISTINCT r.object_id)=1
            AND count(DISTINCT r.purpose)=8 AND count(DISTINCT r.wrapped)=9 AND count(DISTINCT r.nonce)=9
            AND bool_and(r.revision=0 AND r.reference::text=c.policy->'active'->>'reference'
                AND r.key_version=(c.policy->'active'->>'version')::int
                AND position('private-sentinel'::bytea IN r.ciphertext)=0
                AND position('YWJjYWJj'::bytea IN r.ciphertext)=0
                AND position('flowers'::bytea IN r.ciphertext)=0)
        ) verified),
        'shared_material_copies',(SELECT count(*) FROM hive_protected_copies WHERE organization_id='{shared}'
                                  AND purpose NOT IN ('project','backup_manifest') AND key_version=1),
        'discarded',(SELECT count(*) FROM hive_project_publications WHERE organization_id='{org}' AND NOT committed),
        'lost_copies',(SELECT count(*) FROM hive_protected_copies WHERE organization_id='{mixed}' AND key_version=1),
        'moved_copies',(SELECT count(*) FROM hive_protected_copies WHERE organization_id='{mixed}' AND key_version=3),
        'lost_records',(SELECT count(*) FROM hive_protected_records WHERE organization_id='{mixed}' AND key_version=1),
        'moved_records',(SELECT count(*) FROM hive_protected_records WHERE organization_id='{mixed}'
                         AND purpose='project' AND key_version=3),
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
        AND name='Protected project' AND description IS NULL AND content_id IS NOT NULL AND content_revision=2
        AND NOT EXISTS (SELECT 1 FROM manifesto_custody_deliveries)
        AND NOT EXISTS (SELECT 1 FROM rustycog_outbox_events WHERE aggregate_id='{resource}'
                        AND payload_json::text LIKE '%private-sentinel%')""", database + "_manifesto"))
    return result


@contextmanager
def _block_settlement(campaign, organization, project):
    """Reject only the second Hive confirmation in this disposable database."""
    org, resource = _uuid(organization), _uuid(project)
    run = campaign.state["run_id"]
    database = campaign.state["values"]["database"]
    require(re.fullmatch(r"[a-f0-9]{32}", run) and database == "k6_" + run
            and campaign.state["name"] == "k6-" + run and org == campaign.work_tenants[2],
            "E2E_CUSTODY_SCOPE")
    writer = database + "_hive"
    guard = "k6_settlement_" + run
    ready = campaign.sql(f"""SELECT count(*) FROM hive_project_publications
        WHERE organization_id='{org}' AND project_id='{resource}' AND revision=0 AND committed""",
        writer, record_stage=False)
    require(ready == "1", "E2E_CUSTODY_BASELINE")
    # A failed check rolls back Hive's move and leaves Manifesto's real
    # decision in place. The fixture never inserts or edits a business row.
    campaign.sql(f"""SET lock_timeout='3s';
        ALTER TABLE hive_project_publications ADD CONSTRAINT {guard}
        CHECK (organization_id<>'{org}' OR project_id<>'{resource}'
               OR revision<>1 OR committed IS DISTINCT FROM TRUE)""", writer, record_stage=False)
    try:
        yield
    finally:
        campaign.sql(f"SET lock_timeout='3s'; ALTER TABLE hive_project_publications DROP CONSTRAINT {guard}",
                     writer, record_stage=False)


def _resume_settlement(campaign, fault, organization, project):
    """Observe the two writers before releasing the fault; only Manifesto retries."""
    org, resource = _uuid(organization), _uuid(project)
    database = campaign.state["values"]["database"]
    record = _uuid(campaign.sql(f"""SELECT d.record_id::text FROM manifesto_custody_deliveries d
        JOIN projects p ON p.id=d.project_id AND p.content_id=d.record_id AND p.owner_id=d.organization_id
        WHERE d.organization_id='{org}' AND d.project_id='{resource}' AND d.committed
          AND d.revision=1 AND p.content_revision=d.revision AND p.revision=d.revision""",
        database + "_manifesto", record_stage=False))
    count = campaign.sql(f"""SELECT count(*) FROM hive_project_preparations p
        JOIN hive_project_publications d USING (organization_id,record_id)
        WHERE p.organization_id='{org}' AND p.object_id='{resource}' AND p.record_id='{record}'
          AND p.revision=1 AND p.key_version=2 AND d.committed IS NULL
          AND NOT EXISTS (SELECT 1 FROM hive_protected_records WHERE record_id='{record}')""",
        database + "_hive", record_stage=False)
    require(count == "1", "E2E_CUSTODY_PREPARATION")
    fault.close()
    wait_for(lambda: campaign.sql(
        f"SELECT count(*) FROM manifesto_custody_deliveries WHERE record_id='{record}'",
        database + "_manifesto", record_stage=False) == "0", "E2E_CUSTODY_RECONCILIATION", 75)
    confirmed = campaign.sql(f"""SELECT count(*) FROM hive_protected_records r
        JOIN hive_project_publications d USING (organization_id,record_id)
        WHERE r.organization_id='{org}' AND r.object_id='{resource}' AND r.record_id='{record}'
          AND r.revision=1 AND r.key_version=2 AND d.committed""", database + "_hive", record_stage=False)
    require(confirmed == "1", "E2E_CUSTODY_CONFIRMATION")


def _dedicated_loss(campaign, authority, organization):
    """Only retire version one of the disposable dedicated key after the reviewed switch."""
    org = _uuid(organization)
    writer = campaign.state["values"]["database"] + "_hive"
    switched = campaign.sql(f"""SELECT count(*) FROM hive_custody
        WHERE organization_id='{org}' AND policy->>'mode'='dedicated'
        AND policy->>'phase'='ready' AND policy->'active'->>'version'='3'
        AND (SELECT count(DISTINCT key_version) FROM hive_protected_records
             WHERE organization_id='{org}' AND key_version IN (1,2))=2""", writer, record_stage=False)
    require(switched == "1", "E2E_CUSTODY_SWITCH_NOT_CONFIRMED")
    key = "transit/keys/test-dedicated"
    metadata = authority.request("GET", key)["data"]
    require(metadata["latest_version"] == 3 and metadata["name"] == "test-dedicated"
            and metadata["min_available_version"] <= 1, "E2E_CUSTODY_VERSION_ORDER")
    authority.request("POST", key + "/config", {"min_encryption_version": 2, "min_decryption_version": 2})
    authority.request("POST", key + "/trim", {"min_available_version": 2})
    require(authority.request("GET", key)["data"]["min_available_version"] == 2, "E2E_CUSTODY_LOSS_UNPROVEN")


def prepare_shared_custody(campaign):
    """Deploy disposable OpenBao Transit and activate custody on Hive for shards without auth-organization-custody."""
    run_id = campaign.state["run_id"]
    tenants = tuple(_uuid(org) for org in campaign.work_tenants)
    require(re.fullmatch(r"[a-f0-9]{32}", run_id) and campaign.state["name"] == "k6-" + run_id
            and campaign.state["values"]["database"] == "k6_" + run_id
            and len(tenants) == len(set(tenants)) == 3, "E2E_CUSTODY_SCOPE")
    try:
        authority, origin = _deploy(campaign)
        references = _activate(campaign, authority, origin, tenants)
        _transport(campaign, origin)
        return references
    except FixtureError:
        raise Refused("E2E_CUSTODY_PROVIDER") from None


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
        traces = _trace_sources(campaign)
        project = None

        def apply(phase):
            nonlocal project
            if phase == "project":
                project = _uuid(campaign.sql("SELECT id::text FROM projects WHERE owner_type='organization' "
                    f"AND owner_id='{tenants[2]}'", "k6_" + run_id + "_manifesto", record_stage=False))
                campaign.require_projection(project, "project_created")
            elif phase == "rotate":
                authority.rotate("test-enterprise")
            elif phase == "pause-settlement":
                fault.enter_context(_block_settlement(campaign, tenants[2], project))
            elif phase == "resume-settlement":
                _resume_settlement(campaign, fault, tenants[2], project)
            elif phase in ("dedicated-v2", "dedicated-v3"):
                if phase == "dedicated-v3":
                    survivor = _uuid(campaign.sql(
                        "SELECT object_id::text FROM hive_protected_records WHERE purpose='project' "
                        f"AND organization_id='{tenants[1]}' AND key_version=2",
                        "k6_" + run_id + "_hive", record_stage=False))
                    campaign.require_projection(survivor, "project_created")
                authority.rotate("test-dedicated")
            elif phase == "dedicated-loss":
                _dedicated_loss(campaign, authority, tenants[1])
            elif phase == "editor-grant":
                campaign.require_projection(project, "member_added")
            elif phase == "shared-project":
                shared = _uuid(campaign.sql("SELECT id::text FROM projects WHERE owner_type='organization' "
                    f"AND owner_id='{tenants[0]}'", "k6_" + run_id + "_manifesto", record_stage=False))
                campaign.require_projection(shared, "project_created")
            else:
                require(phase in ("allow", "refuse", "allow-job", "refuse-job", "refuse-summary", "allow-summary"),
                        "E2E_CUSTODY_ACTION")
                authority.authorize("test-enterprise", phase in ("allow", "allow-job", "allow-summary"))

        with ExitStack() as fault, operator_phases(PHASES, apply, "E2E_CUSTODY_INCOMPLETE") as phases:
            campaign.scenario(case, browser_account={
                "run_id": run_id, "owner": owner, "other": campaign.archive_admin,
                "organizations": tenants, "references": references, "phases": phases})
        observed = _effects(campaign, project, tenants[2])
        observed["redacted_services"] = _verify_traces(campaign, traces)
        observed["physical_restore"] = verify_physical_backup(campaign, tenants[2])
        require(observed == expected and all(type(value) is int for value in observed.values()),
                "E2E_CUSTODY_WRITER_EFFECTS")
        return observed
    except FixtureError:
        raise Refused("E2E_CUSTODY_PROVIDER") from None
