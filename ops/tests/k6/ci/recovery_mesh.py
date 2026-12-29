"""Run-owned standalone companions behind the browser campaign gateway."""

from copy import deepcopy
from pathlib import Path
import re
import secrets

import yaml

from binaries import RECOVERY_ROLE, ROOT, require, strict_json
import admission_redis
from pki import COMPANIONS, mesh_hostname
from runtime import NS
import smtp_mailbox

KIND_ENVOY = ROOT / "ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml"
TLS_MOUNT = {"name": "tls", "mountPath": "/app/certs", "readOnly": True}
CONFIG_MOUNT = {"name": "config", "mountPath": "/app/config", "readOnly": True}
POSTGRES_ENV = [
    {"name": "PGSSLMODE", "value": "verify-full"},
    {"name": "PGSSLROOTCERT", "value": "/app/certs/ca.crt"},
    {"name": "SSL_CERT_FILE", "value": "/app/certs/ca-bundle.crt"},
]
RLS_TABLES = {
    "hive": (
        "organizations",
        "organization_members",
        "organization_invitations",
        "role_permissions",
        "external_links",
        "hive_custody",
        "hive_protected_records",
        "hive_project_preparations",
    ),
    "manifesto": (
        "projects",
        "project_members",
        "project_components",
        "manifesto_custody_deliveries",
    ),
    "telegraph": (
        "notifications",
    ),
}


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
    browser_routes = routes(config, "ci_browser")
    # Private Hive-to-IAM and authorization journal routes must never be reached via Envoy.
    reset, = [r for r in browser_routes if r["match"].get("prefix") == "/iam/internal/reset-delivery/"]
    require(reset.get("direct_response") == {"status": 404}, "E2E_PRIVATE_DELIVERY_ROUTE")
    for private_prefix in (
        "/iam/internal/verified-address/",
        "/hive/internal/authorization/",
        "/manifesto/internal/authorization/",
    ):
        private_route = deepcopy(reset)
        private_route["match"]["prefix"] = private_prefix
        browser_routes.insert(browser_routes.index(reset), private_route)
    browser_only, = [route["typed_per_filter_config"] for route in browser_routes
                     if route["match"].get("headers") == [
                         {"name": ":method", "string_match": {"exact": "DELETE"}}]]
    for route in companion_routes:
        if route["match"].get("prefix"):
            route["typed_per_filter_config"] = deepcopy(browser_only)
    browser_routes.extend(companion_routes)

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
        {"name": "RUN_ENV", "value": "local"},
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


def sqs_config(values, default_queue="sentinel-sync-events"):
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
default_queues = ["{default_queue}"]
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
    config = sqs_config(values) + f"""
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
[authorization.hive]
origin = "https://{mesh_hostname(state['run_id'], 'hive')}:8443"
ca_file = "/app/certs/ca.crt"
identity_file = "/app/config/sentinel-projection.pem"
[authorization.manifesto]
origin = "https://{mesh_hostname(state['run_id'], 'manifesto')}:8443"
ca_file = "/app/certs/ca.crt"
identity_file = "/app/config/sentinel-projection.pem"
"""
    files = ("ca.crt", "ca-bundle.crt")
    campaign.secret(
        name,
        {
            "sentinel-sync.toml": config,
            "sentinel-projection.pem": campaign.directory_material.identity("sentinel-projection"),
            **{file: (pki / file).read_bytes() for file in files},
        },
    )
    env = [*POSTGRES_ENV, {"name": "RUN_ENV", "value": "k6"}, {"name": "RUST_LOG", "value": "error"}]
    for field, key in (("STORE_ID", "store-id"), ("AUTHORIZATION_MODEL_ID", "model-id")):
        env.append({"name": f"SENTINEL_SYNC_OPENFGA__{field}", "valueFrom": {
            "configMapKeyRef": {"name": "local-full-fga", "key": key}}})
    env.append(secret_env("openfga-authn", "SENTINEL_SYNC_OPENFGA__API_TOKEN", "token"))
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
                                              secret_volume("config", name, ["sentinel-sync.toml", "sentinel-projection.pem"])]}}},
    })
    campaign.rollout(name)


def mailbox_container():
    """Nothing outside the Telegraph pod can address the receiver or its API."""
    image = strict_json(Path(__file__).with_name("fixtures.lock.json").read_bytes())["mailhog"]
    require(re.fullmatch(r"mailhog/mailhog@sha256:[0-9a-f]{64}", image), "E2E_MAIL_IMAGE")
    settings = {"MH_STORAGE": "memory", "MH_SMTP_BIND_ADDR": "127.0.0.1:1025",
                "MH_API_BIND_ADDR": "127.0.0.1:8025", "MH_UI_BIND_ADDR": "127.0.0.1:8025"}
    # MailHog logs the SMTP conversation by default, including DATA.
    sidecar = container("mailhog", image, ["/bin/sh", "-ec", "exec /usr/local/bin/MailHog >/dev/null 2>&1"],
                        [{"name": name, "value": value} for name, value in settings.items()], [])
    sidecar["imagePullPolicy"] = "IfNotPresent"
    sidecar["securityContext"]["readOnlyRootFilesystem"] = True
    sidecar["resources"] = {"requests": {"cpu": "25m", "memory": "32Mi"},
                            "limits": {"cpu": "250m", "memory": "128Mi"}}
    sidecar["readinessProbe"] = {
        "exec": {"command": ["/bin/busybox", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8025/"]},
        "periodSeconds": 3, "timeoutSeconds": 2,
    }
    return sidecar


def telegraph_files(campaign, base, iam):
    queue = sqs_config(campaign.state["values"], "telegraph-events")
    events = ", ".join(f'"{event}"' for event in smtp_mailbox.EVENTS)
    config = base + queue + f"""
[queue.queues]
notification_created = ["sentinel-sync-events"]
[queues.telegraph-events]
events = [{events}]
[reset_delivery]
base_url = "{iam}/iam"
ca_file = "/app/certs/ca.crt"
client_identity_file = "/app/config/reset.pem"
[communication.email]
enabled = true
provider = "smtp"
from_address = "k6-{campaign.state['run_id']}@example.invalid"
from_name = "Telegraph"
[communication.email.smtp]
host = "127.0.0.1"
port = 1025
use_tls = false
[communication.template]
enabled = true
template_dir = "/app/resources/templates"
descriptor_dir = "/app/resources/communication_descriptor"
"""
    for event in smtp_mailbox.EVENTS:
        config += f'[queues.telegraph-events.{event}]\nmodes = ["email"]\ntemplate = "{event}"\n'
    return {"k6.toml": config, "reset.pem": campaign.directory_material.identity("mesh-telegraph")}


def attach_mailbox(main, volumes, name):
    main["env"].extend([
        {"name": "TELEGRAPH_DELIVERY_PRIVATE_KEY_FILE", "value": "/app/delivery/key"},
        {"name": "TELEGRAPH_INVITATION_LANDING_URL", "value": smtp_mailbox.ORIGIN + "/invitations"},
        {"name": "TELEGRAPH__TEMPLATE__RESET_PASSWORD_URL", "value": smtp_mailbox.ORIGIN + "/reset-password"},
    ])
    for mount, secret, key in (("delivery", "-delivery-private", "key"),):
        volumes.append(secret_volume(mount, name + secret, [key]))
        main["volumeMounts"].append({"name": mount, "mountPath": "/app/" + mount, "readOnly": True})
    items = []
    for directory, suffixes in (("communication_descriptor", (".toml",)), ("templates", ("_email.html", "_email.txt"))):
        items.extend({"key": event + suffix, "path": directory + "/" + event + suffix}
                     for event in smtp_mailbox.EVENTS for suffix in suffixes)
        main["volumeMounts"].append({"name": "resources", "mountPath": "/app/resources/" + directory,
                                     "subPath": directory, "readOnly": True})
    volumes.append({"name": "resources", "configMap": {"name": name + "-mail-resources", "items": items}})
    return mailbox_container()


def mesh_files(campaign, listener, config):
    values = campaign.state["values"]
    run_id = campaign.state["run_id"]
    name = campaign.state["name"]
    sentinel_san = f"{name}-sentinel-projection.{NS}.svc.cluster.local"
    manifesto_san = f"{name}-manifesto-authz.{NS}.svc.cluster.local"
    if campaign.state.get("shard") == "enterprise-custody":
        # Require a positive witness of command execution in each service.
        # Keep SQL, HTTP clients and all other dependencies at error level.
        config = config.replace('filter = "error"', 'filter = "error,rustycog_framework::command::registry=info"')
    hive_config = "work_administration_enabled = true\n" + listener.format(port=0) + config + sqs_config(values)
    hive_config += '[queue.queues]\n' + ''.join(
        f'{kind} = ["sentinel-sync-events"]\n' for kind in (
            "organization_created", "organization_updated", "organization_deleted",
            "organization_archived", "organization_unarchived",
            "organization_succession_transfer_accepted",
            "organization_succession_transfer_declined",
            "organization_succession_transfer_cancelled",
            "member_joined", "member_removed", "member_roles_updated"))
    hive_config += 'invitation_created = ["telegraph-events"]\n'
    hive_config += 'organization_succession_transfer_invited = ["telegraph-events"]\n'
    hive_config += f"""[account_lifecycle]
manifesto_base_url = "https://{mesh_hostname(run_id, 'manifesto')}:8443"
manifesto_ca_file = "/app/certs/ca.crt"
manifesto_client_cert_file = "/app/certs/mesh-hive.crt"
manifesto_client_key_file = "/app/certs/mesh-hive.key"
iam_peer_san = "iam.{NS}.svc.cluster.local"
"""
    hive_config += f"""[authorization]
sentinel_san = "{sentinel_san}"
manifesto_san = "{manifesto_san}"
[authorization.wake]
redis_url = "{admission_redis.REDIS_URL}"
username = "authz-hive"
password_file = "{admission_redis.AUTHZ_MOUNT_PATH}/password"
ca_file = "{admission_redis.CA_PATH}"
channel = "authz:v1:wake:hive"
"""
    manifesto_config = listener.format(port=0) + config + sqs_config(values)
    manifesto_config += '[queue.queues]\n' + ''.join(
        f'{kind} = ["sentinel-sync-events"]\n' for kind in (
            "project_created", "project_published", "project_visibility_changed",
            "project_updated", "project_archived", "project_unarchived",
            "project_succession_transfer_accepted",
            "project_succession_transfer_declined",
            "project_succession_transfer_cancelled",
            "project_deleted", "member_removed"))
    manifesto_config += 'project_succession_transfer_invited = ["telegraph-events"]\n'
    if campaign.state.get("shard") in ("enterprise-custody", "account-lifecycle"):
        manifesto_config += 'member_added = ["sentinel-sync-events"]\n'
    manifesto_config += f"""[account_lifecycle]
allowed_peer_sans = ["iam.{NS}.svc.cluster.local", "{mesh_hostname(run_id, 'hive')}"]
"""
    manifesto_config += f"""[authorization]
sentinel_san = "{sentinel_san}"
[authorization.hive_reader]
origin = "https://{mesh_hostname(run_id, 'hive')}:8443"
ca_file = "/app/certs/ca.crt"
identity_file = "/app/config/manifesto-authz.pem"
[authorization.wake]
redis_url = "{admission_redis.REDIS_URL}"
username = "authz-manifesto"
password_file = "{admission_redis.AUTHZ_MOUNT_PATH}/password"
ca_file = "{admission_redis.CA_PATH}"
channel = "authz:v1:wake:manifesto"
hive_channel = "authz:v1:wake:hive"
"""
    hive = campaign.directory_material.hive(hive_config)
    hive["hive-address.pem"] = campaign.directory_material.identity("hive-address")
    campaign.custody_source = hive
    manifesto = campaign.directory_material.manifesto(manifesto_config)
    manifesto["manifesto-authz.pem"] = campaign.directory_material.identity("manifesto-authz")
    return {"hive": hive, "manifesto": manifesto}


def _provision_rls_runtime_role(campaign, service, service_db):
    """Provision a least-privilege LOGIN NOBYPASSRLS role before migrations grant DML."""
    app_role = service + "_app"
    app_password = secrets.token_hex(24)
    campaign.sql(
        "DO $$ BEGIN "
        f"IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{app_role}') THEN "
        f"CREATE ROLE {app_role} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS PASSWORD '{app_password}'; "
        "ELSE "
        f"ALTER ROLE {app_role} WITH LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS PASSWORD '{app_password}'; "
        "END IF; END $$; "
        f'GRANT CONNECT ON DATABASE "{service_db}" TO {app_role};'
    )
    return app_role, app_password


def _verify_live_rls_enforcement(campaign, services):
    """Prove every companion database enforces FORCE RLS with a NOBYPASSRLS runtime role."""
    database = campaign.state["values"]["database"]
    for service in services:
        service_db = database + "_" + service
        role = service + "_app"
        expected_tables = RLS_TABLES[service]
        tables_sql = ", ".join(f"'{table}'" for table in expected_tables)
        query = (
            "SELECT ("
            f"SELECT count(*) FROM pg_roles WHERE rolname = '{role}' "
            "AND rolcanlogin AND NOT rolsuper AND NOT rolbypassrls"
            ") = 1 AND ("
            "SELECT count(*) FROM pg_class c "
            "JOIN pg_namespace n ON n.oid = c.relnamespace "
            f"WHERE n.nspname = 'public' AND c.relname IN ({tables_sql}) "
            "AND c.relrowsecurity AND c.relforcerowsecurity"
            f") = {len(expected_tables)};"
        )
        verdict = campaign.sql(query, service_db, record_stage=False)
        require(verdict == "t", f"E2E_LIVE_RLS_ENFORCEMENT_{service.upper()}")


def create_companions(campaign, *, mail_only=False):
    """Signup-only shards need the admitted Telegraph binary and its own database."""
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
username = ""
password = ""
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
    services = ("telegraph",) if mail_only else COMPANIONS
    data = {} if mail_only else {"snapshot-key": secrets.token_hex(32)}
    app_roles = {}
    for service in services:
        service_db = database + "_" + service
        campaign.sql(f'CREATE DATABASE "{service_db}";')
        app_role, app_password = _provision_rls_runtime_role(campaign, service, service_db)
        app_roles[service] = app_role
        data[service + "-app-password"] = app_password
        data[service + "-database-url"] = (
            f"postgresql://postgres:{values['database_password']}@postgres.{NS}.svc.cluster.local:5432/{service_db}"
            "?sslmode=verify-full&sslrootcert=/app/certs/ca.crt")
    campaign.secret(name, data)
    application_files = {} if mail_only else mesh_files(campaign, listener, config)
    application_files["telegraph"] = telegraph_files(campaign, listener.format(port=0) + config, iam)
    for service, config_files in application_files.items():
        campaign.secret(name + "-" + service, config_files)
    root = campaign.root / "private/pki"
    deployments = []
    for service in services:
        role = "mesh-" + service
        prefix = service.upper()
        tls_name = campaign.state["name"] + "-" + role + "-tls"
        files = ("ca.crt", "ca-bundle.crt", role + ".crt", role + ".key")
        campaign.secret(tls_name, {file: (root / file).read_bytes() for file in files})
        env = [*POSTGRES_ENV, {"name": "RUN_ENV", "value": "k6"},
               {"name": prefix + "_DATABASE__DB", "value": database + "_" + service},
               {"name": prefix + "_DATABASE__CREDS__USERNAME", "value": app_roles[service]},
               secret_env(name, prefix + "_DATABASE__CREDS__PASSWORD", service + "-app-password")]
        for field, key in (("STORE_ID", "store-id"), ("AUTHORIZATION_MODEL_ID", "model-id")):
            env.append({"name": f"{prefix}_OPENFGA__{field}", "valueFrom": {
                "configMapKeyRef": {"name": "local-full-fga", "key": key}}})
        env.append(secret_env("openfga-authn", f"{prefix}_OPENFGA__API_TOKEN", "token"))
        for option, value in (
            ("TLS_ENABLED", "true"), ("TLS_PORT", "8443"), ("TLS_REQUIRE_CLIENT_CERT", "true"),
            ("TLS_CERT_PATH", f"/app/certs/{role}.crt"), ("TLS_KEY_PATH", f"/app/certs/{role}.key"),
            ("TLS_CLIENT_CA_PATH", "/app/certs/ca.crt"),
        ):
            env.append({"name": f"{prefix}_SERVER__{option}", "value": value})
        env.append({"name": f"{prefix}_AUTH__MESH__TRUSTED_GATEWAY_SAN", "value": "envoy-mesh"})
        if service == "hive":
            # Fenced cache invalidation + Redis wake keeps CACHE_TTL_SECONDS=15 safe
            # for both immediate grants (Nova) and sub-100 ms revocations.
            env.append({"name": "HIVE_OPENFGA__CACHE_TTL_SECONDS", "value": "15"})
            env.extend([
                secret_env(campaign.state["name"] + "-delivery-public", "HIVE_DELIVERY_PUBLIC_KEY", "key"),
                {"name": "HIVE_VERIFIED_ADDRESS__ORIGIN", "value": iam},
                {"name": "HIVE_VERIFIED_ADDRESS__IAM_CA_FILE", "value": "/app/certs/ca.crt"},
                {"name": "HIVE_VERIFIED_ADDRESS__IDENTITY_FILE", "value": "/app/config/hive-address.pem"},
            ])
        elif service == "manifesto":
            # Keep CACHE_TTL_SECONDS=15 active to prove live fenced invalidation
            # across both second-editor grant and instant public->private revocation.
            if campaign.state.get("shard") == "enterprise-custody":
                env.append({"name": "MANIFESTO_OPENFGA__CACHE_TTL_SECONDS", "value": "15"})
            for field, value in (("ISSUER", "aiforall-platform"), ("AUDIENCE", "manifesto-bindings"),
                                 ("SERVICE_PRINCIPAL_ISSUER", "aiforall-platform")):
                env.append({"name": "MANIFESTO_APPARATUS__GRANT_SNAPSHOT_AUTH__" + field, "value": value})
            env.append(secret_env(name, "MANIFESTO_APPARATUS__GRANT_SNAPSHOT_AUTH__HS256_SECRET", "snapshot-key"))
        mounts = [TLS_MOUNT, CONFIG_MOUNT]
        if service in ("hive", "manifesto"):
            env.extend(admission_redis.env_vars(service))
            mounts.append(admission_redis.volume_mount())
            mounts.append(admission_redis.authz_volume_mount())
        main = container(service, image, [f"/app/bin/{service}-service"], env, mounts)
        # Mandatory mTLS forbids plaintext dual-bind on port 8080.
        # Kubelet has no workload identity; actual access is exercised through Envoy.
        main["readinessProbe"] = {"tcpSocket": {"port": "https"}, "periodSeconds": 2, "timeoutSeconds": 2}
        main["ports"] = [{"name": "https", "containerPort": 8443}]
        migration = container(service + "-migration", image, ["/app/bin/" + service + "migration", "up"],
                              [*POSTGRES_ENV, secret_env(name, "DATABASE_URL", service + "-database-url")],
                              [TLS_MOUNT])
        if service == "hive":
            migration["env"].append(secret_env(campaign.state["name"] + "-delivery-public", "HIVE_DELIVERY_PUBLIC_KEY", "key"))
        labels = {"aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": role}
        deployment = campaign.state["name"] + "-" + role
        volumes = [secret_volume("tls", tls_name, files),
                   secret_volume("config", name + "-" + service, sorted(application_files[service]))]
        if service in ("hive", "manifesto"):
            volumes.append(admission_redis.volume(f"{campaign.state['name']}-admission-{service}"))
            volumes.append(admission_redis.authz_volume(f"{campaign.state['name']}-authz-{service}"))
        containers = [main]
        if service == "telegraph":
            containers.append(attach_mailbox(main, volumes, campaign.state["name"]))
        campaign.create({
            "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": deployment},
            # Hive restarts with a different custody configuration after
            # creation. Do not serve old and new profiles concurrently.
            "spec": {"replicas": 1, **({"strategy": {"type": "Recreate"}} if service in ("hive", "telegraph") else {}),
                     "selector": {"matchLabels": labels}, "template": {
                "metadata": {"labels": labels | {"aiforall.dev/kind-minimal": "true"}},
                "spec": {"automountServiceAccountToken": False, "securityContext": {
                    "runAsNonRoot": True, "runAsUser": 1000, "runAsGroup": 1000, "fsGroup": 1000,
                    "seccompProfile": {"type": "RuntimeDefault"}},
                    "initContainers": [migration], "containers": containers, "volumes": volumes},
            }},
        })
        deployments.append(deployment)
    for deployment in deployments:
        campaign.rollout(deployment)
    _verify_live_rls_enforcement(campaign, services)
