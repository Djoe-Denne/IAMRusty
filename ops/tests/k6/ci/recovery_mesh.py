"""Run-owned standalone companions behind the browser campaign gateway."""

from copy import deepcopy
import secrets

import yaml

from binaries import RECOVERY_ROLE, ROOT, require
from pki import COMPANIONS, mesh_hostname
from runtime import NS

KIND_ENVOY = ROOT / "ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml"
TLS_MOUNT = {"name": "tls", "mountPath": "/app/certs", "readOnly": True}
CONFIG_MOUNT = {"name": "config", "mountPath": "/app/config", "readOnly": True}
POSTGRES_ENV = [
    {"name": "PGSSLMODE", "value": "verify-full"},
    {"name": "PGSSLROOTCERT", "value": "/app/certs/ca.crt"},
    {"name": "SSL_CERT_FILE", "value": "/app/certs/ca-bundle.crt"},
]


def routes(config, listener_name):
    listener, = [item for item in config["static_resources"]["listeners"] if item["name"] == listener_name]
    filter_chain, = listener["filter_chains"]
    connection_manager, = [item for item in filter_chain["filters"]
                           if item["name"] == "envoy.filters.network.http_connection_manager"]
    vhost, = connection_manager["typed_config"]["route_config"]["virtual_hosts"]
    return vhost["routes"]


def add_companions(config, run_id):
    overlay, = [item for item in yaml.safe_load_all(KIND_ENVOY.read_text(encoding="utf-8"))
                if item["kind"] == "ConfigMap" and item["metadata"]["name"] == "envoy-mesh-config"]
    kind = yaml.safe_load(overlay["data"]["envoy.yaml"])
    companion_routes = [route for route in routes(kind, "listener_mesh")
                         if route.get("route", {}).get("cluster") in COMPANIONS]
    require(len(companion_routes) == 5, "E2E_COMPANION_MESH_ROUTE_INVENTORY")
    browser_only, = [route["typed_per_filter_config"] for route in routes(config, "ci_browser")
                     if route["match"].get("headers") == [
                         {"name": ":method", "string_match": {"exact": "DELETE"}}]]
    for route in companion_routes:
        if route["match"].get("prefix"):
            route["typed_per_filter_config"] = deepcopy(browser_only)
    routes(config, "ci_browser").extend(companion_routes)

    clusters = config["static_resources"]["clusters"]
    iam, = [cluster for cluster in clusters if cluster["name"] == "iam"]
    for service in COMPANIONS:
        host = mesh_hostname(run_id, service)
        cluster = deepcopy(iam)
        cluster["name"] = service
        assignment = cluster["load_assignment"]
        assignment["cluster_name"] = service
        endpoint, = assignment["endpoints"]
        backend, = endpoint["lb_endpoints"]
        backend["endpoint"]["address"]["socket_address"]["address"] = host
        tls = cluster["transport_socket"]["typed_config"]
        tls["sni"] = host
        peer, = tls["common_tls_context"]["validation_context"]["match_typed_subject_alt_names"]
        peer["matcher"]["exact"] = host
        clusters.append(cluster)


def create_services(campaign):
    for service in COMPANIONS:
        role = "mesh-" + service
        campaign.create({
            "apiVersion": "v1", "kind": "Service",
            "metadata": {"name": campaign.state["name"] + "-" + role},
            "spec": {
                "selector": {"aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": role},
                "ports": [{"name": "https", "port": 8443, "targetPort": "https"}],
            },
        })


def secret_env(name, variable, key):
    return {"name": variable, "valueFrom": {"secretKeyRef": {"name": name, "key": key}}}


def secret_volume(name, secret, files):
    return {"name": name, "secret": {"secretName": secret, "defaultMode": 0o440,
            "items": [{"key": key, "path": key} for key in files]}}


def container(name, image, command, environment, mounts):
    return {"name": name, "image": image, "imagePullPolicy": "Never", "command": command,
            "env": environment, "volumeMounts": mounts,
            "securityContext": {"allowPrivilegeEscalation": False, "capabilities": {"drop": ["ALL"]}},
            "resources": {"requests": {"cpu": "50m", "memory": "64Mi"},
                          "limits": {"cpu": "2", "memory": "512Mi"}}}


def attach_web(edge, image):
    """Use only the smoke-tested Web artifact, on the gateway's loopback."""
    spec = edge["spec"]["template"]["spec"]
    require([item["name"] for item in spec["containers"]] == ["envoy"], "E2E_WEB_TARGET")
    web = container("web", image, ["/app/bin/aiforall-web"], [
        {"name": "AIFORALL_WEB_DIST", "value": "/app/bin/dist"},
        {"name": "AIFORALL_WEB_BIND", "value": "127.0.0.1:8085"},
    ], [])
    web["securityContext"]["readOnlyRootFilesystem"] = True
    web["readinessProbe"] = {
        "exec": {"command": ["curl", "--silent", "--fail", "--output", "/dev/null",
                             "--max-time", "2", "http://127.0.0.1:8085/login"]},
        "periodSeconds": 3, "timeoutSeconds": 3,
    }
    spec["containers"].append(web)


def projection_queue(values):
    return f"""[queue]
type = "sqs"
enabled = true
region = "us-east-1"
account_id = "000000000000"
host = "localstack.{NS}.svc.cluster.local"
port = 4566
endpoint_url = "https://localstack.{NS}.svc.cluster.local:4566"
access_key_id = "{values['sqs_access_key']}"
secret_access_key = "{values['sqs_secret_key']}"
default_queues = ["sentinel-sync-events"]
max_retries = 3
timeout_seconds = 30
"""


def create_projection(campaign):
    """Consume the isolated Hive and Manifesto projection queue without grant seeding."""
    state = campaign.state
    values = state["values"]
    database = values["database"] + "_sentinel"
    campaign.sql(f'CREATE DATABASE "{database}";')
    name = state["name"] + "-projection"
    pki = campaign.root / "private/pki"
    config = projection_queue(values) + f"""
[principal]
platform_issuer = "https://127.0.0.1:18443/iam"
allow_historical_platform_issuer = false
[openfga]
scheme = "https"
host = "openfga.{NS}.svc.cluster.local"
port = 8080
[idempotency]
backend = "postgres"
database_url = "postgresql://postgres:{values['database_password']}@postgres.{NS}.svc.cluster.local:5432/{database}?sslmode=verify-full&sslrootcert=/app/certs/ca.crt"
"""
    files = ("ca.crt", "ca-bundle.crt")
    campaign.secret(name, {"sentinel-sync.toml": config, **{file: (pki / file).read_bytes() for file in files}})
    env = [*POSTGRES_ENV, {"name": "RUST_LOG", "value": "error"}]
    for field, key in (("STORE_ID", "store-id"), ("AUTHORIZATION_MODEL_ID", "model-id")):
        env.append({"name": f"SENTINEL_SYNC_OPENFGA__{field}", "valueFrom": {
            "configMapKeyRef": {"name": "local-full-fga", "key": key}}})
    image = state["images"]["roles"][RECOVERY_ROLE]["tag"]
    worker = container("sentinel-sync", image, ["/app/bin/sentinel-sync"], env, [TLS_MOUNT, CONFIG_MOUNT])
    worker["securityContext"]["readOnlyRootFilesystem"] = True
    labels = {"aiforall.dev/k6-run": state["run_id"], "aiforall.dev/k6-role": "projection"}
    campaign.create({
        "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": name, "namespace": NS},
        "spec": {"replicas": 1, "strategy": {"type": "Recreate"}, "selector": {"matchLabels": labels},
                 "template": {"metadata": {"labels": labels | {"aiforall.dev/kind-minimal": "true"}},
                              "spec": {"automountServiceAccountToken": False, "securityContext": {
                                  "runAsNonRoot": True, "runAsUser": 1000, "runAsGroup": 1000, "fsGroup": 1000,
                                  "seccompProfile": {"type": "RuntimeDefault"}},
                                  "containers": [worker],
                                  "volumes": [secret_volume("tls", name, files),
                                              secret_volume("config", name, ["sentinel-sync.toml"])]}}},
    })
    campaign.rollout(name)


def create_companions(campaign):
    """Reuse the admitted bundle; migrate only the three required databases."""
    values = campaign.state["values"]
    database = values["database"]
    image = campaign.state["images"]["roles"][RECOVERY_ROLE]["tag"]
    name = campaign.state["name"] + "-companions"
    iam = f"https://iam.{NS}.svc.cluster.local:8443"
    listener = '[server]\nhost = "0.0.0.0"\nport = {port}\n'
    config = f"""[auth.jwt]
platform_issuer = "https://127.0.0.1:18443/iam"
allow_historical_platform_issuer = false
audience = "aiforall"
jwks_url = "{iam}/iam/.well-known/jwks.json"
allowed_algorithms = ["RS256"]
[database]
host = "postgres.{NS}.svc.cluster.local"
port = 5432
db = "{database}"
[database.creds]
username = "postgres"
password = "{values['database_password']}"
[logging]
level = "error"
filter = "error"
[openfga]
scheme = "https"
host = "openfga.{NS}.svc.cluster.local"
port = 8080
[iam_service]
base_url = "{iam}"
api_key = ""
timeout_seconds = 10
[external_provider_service]
base_url = "{iam}"
api_key = ""
timeout_seconds = 10
max_retries = 0
"""
    data = {"k6.toml": listener.format(port=8080) + config + '[queue]\ntype = "disabled"\nenabled = false\n',
            "snapshot-key": secrets.token_hex(32),
            "iam-token": campaign.session_replica.internal_service_token}
    for service in COMPANIONS:
        service_db = database + "_" + service
        campaign.sql(f'CREATE DATABASE "{service_db}";')
        data[service + "-database-url"] = (
            f"postgresql://postgres:{values['database_password']}@postgres.{NS}.svc.cluster.local:5432/{service_db}"
            "?sslmode=verify-full&sslrootcert=/app/certs/ca.crt")
    campaign.secret(name, data)
    if campaign.state.get("shard") == "enterprise-custody":
        # Require a positive witness of command execution in each service.
        # Keep SQL, HTTP clients and all other dependencies at error level.
        config = config.replace('filter = "error"', 'filter = "error,rustycog_framework::command::registry=info"')
    hive_config = "work_administration_enabled = true\n" + listener.format(port=0) + config + projection_queue(values)
    hive_config += '[queue.queues]\n' + ''.join(
        f'{kind} = ["sentinel-sync-events"]\n' for kind in (
            "organization_created", "organization_updated", "organization_deleted",
            "member_joined", "member_removed", "member_roles_updated"))
    manifesto_config = listener.format(port=8080) + config + projection_queue(values)
    manifesto_config += '[queue.queues]\nproject_created = ["sentinel-sync-events"]\n'
    if campaign.state.get("shard") == "enterprise-custody":
        manifesto_config += 'member_added = ["sentinel-sync-events"]\n'
    application_files = {
        "hive": campaign.directory_material.hive(hive_config),
        "manifesto": campaign.directory_material.manifesto(manifesto_config),
    }
    campaign.custody_source = application_files["hive"]
    for service, config_files in application_files.items():
        campaign.secret(name + "-" + service, config_files)
    root = campaign.root / "private/pki"
    deployments = []
    for service in COMPANIONS:
        role = "mesh-" + service
        prefix = service.upper()
        tls_name = campaign.state["name"] + "-" + role + "-tls"
        files = ("ca.crt", "ca-bundle.crt", role + ".crt", role + ".key")
        campaign.secret(tls_name, {file: (root / file).read_bytes() for file in files})
        env = [*POSTGRES_ENV, {"name": "RUN_ENV", "value": "k6"},
               {"name": prefix + "_DATABASE__DB", "value": database + "_" + service}]
        for field, key in (("STORE_ID", "store-id"), ("AUTHORIZATION_MODEL_ID", "model-id")):
            env.append({"name": f"{prefix}_OPENFGA__{field}", "valueFrom": {
                "configMapKeyRef": {"name": "local-full-fga", "key": key}}})
        for option, value in (
            ("TLS_ENABLED", "true"), ("TLS_PORT", "8443"), ("TLS_REQUIRE_CLIENT_CERT", "true"),
            ("TLS_CERT_PATH", f"/app/certs/{role}.crt"), ("TLS_KEY_PATH", f"/app/certs/{role}.key"),
            ("TLS_CLIENT_CA_PATH", "/app/certs/ca.crt"),
        ):
            env.append({"name": f"{prefix}_SERVER__{option}", "value": value})
        env.append({"name": f"{prefix}_AUTH__MESH__TRUSTED_GATEWAY_SAN", "value": "envoy-mesh"})
        if service == "hive":
            # Nova reads the same organization before and after the membership
            # event. A cached denial is not a decision on the projected grant.
            env.append({"name": "HIVE_OPENFGA__CACHE_TTL_SECONDS", "value": "0"})
            env.append(secret_env(name, "HIVE_IAM_SERVICE__API_KEY", "iam-token"))
        elif service == "manifesto":
            # The second editor first observes a denial, then a confirmed grant.
            if campaign.state.get("shard") == "enterprise-custody":
                env.append({"name": "MANIFESTO_OPENFGA__CACHE_TTL_SECONDS", "value": "0"})
            for field, value in (("ISSUER", "aiforall-platform"), ("AUDIENCE", "manifesto-bindings"),
                                 ("SERVICE_PRINCIPAL_ISSUER", "aiforall-platform")):
                env.append({"name": "MANIFESTO_APPARATUS__GRANT_SNAPSHOT_AUTH__" + field, "value": value})
            env.append(secret_env(name, "MANIFESTO_APPARATUS__GRANT_SNAPSHOT_AUTH__HS256_SECRET", "snapshot-key"))
        elif service == "telegraph":
            env.extend([
                {"name": "TELEGRAPH_COMMUNICATION__EMAIL__PROVIDER", "value": "dummy"},
                {"name": "TELEGRAPH_COMMUNICATION__TEMPLATE__TEMPLATE_DIR", "value": "/tmp/k6-telegraph-templates"},
            ])
        main = container(service, image, [f"/app/bin/{service}-service"], env, [TLS_MOUNT, CONFIG_MOUNT])
        # Hive's private project decision route requires a TLS-only listener.
        # Kubelet has no workload identity; actual access is exercised through Envoy.
        probe = ({"tcpSocket": {"port": "https"}} if service == "hive" else
                 {"httpGet": {"path": f"/{service}/health", "port": 8080}})
        main["readinessProbe"] = {**probe, "periodSeconds": 2, "timeoutSeconds": 2}
        main["ports"] = [{"name": "https", "containerPort": 8443}]
        migration = container(service + "-migration", image, ["/app/bin/" + service + "migration", "up"],
                              [*POSTGRES_ENV, secret_env(name, "DATABASE_URL", service + "-database-url")],
                              [TLS_MOUNT])
        labels = {"aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": role}
        deployment = campaign.state["name"] + "-" + role
        config_name = name + "-" + service if service in application_files else name
        config_keys = sorted(application_files.get(service, {"k6.toml": None}))
        campaign.create({
            "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": deployment},
            # Hive restarts with a different custody configuration after
            # creation. Do not serve old and new profiles concurrently.
            "spec": {"replicas": 1, **({"strategy": {"type": "Recreate"}} if service == "hive" else {}),
                     "selector": {"matchLabels": labels}, "template": {
                "metadata": {"labels": labels | {"aiforall.dev/kind-minimal": "true"}},
                "spec": {"automountServiceAccountToken": False, "securityContext": {
                    "runAsNonRoot": True, "runAsUser": 1000, "runAsGroup": 1000, "fsGroup": 1000,
                    "seccompProfile": {"type": "RuntimeDefault"}},
                    "initContainers": [migration], "containers": [main],
                    "volumes": [secret_volume("tls", tls_name, files),
                                 secret_volume("config", config_name, config_keys)]},
            }},
        })
        deployments.append(deployment)
    for deployment in deployments:
        campaign.rollout(deployment)
