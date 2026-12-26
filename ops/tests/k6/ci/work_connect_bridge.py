"""Provision the standalone WorkConnect target for the isolated browser pilot."""

from contextlib import closing
from http.client import HTTPSConnection
import hashlib
import json
from pathlib import Path
import re
import secrets
import ssl
import uuid

from binaries import RECOVERY_ROLE, require, strict_json
from recovery_mesh import container, secret_volume
from runtime import NS


ROLE = "work-connect"
BINARY = "/app/bin/work-connect-service"
MOUNT = "/run/work-connect"
PROXY = "/run/pilot"
PROXY_PORT = 9443
LANDING = "<!doctype html><meta charset=utf-8><title>WorkConnect pilot return</title>"
SLUGS = ("northwind", "northwindsso")
ENTERPRISE_SLUGS = ("orion", "nova", "lyra", "altair")
PROTOCOLS = {"orion": "ldap", "nova": "ldap", "lyra": "saml", "vega": "oidc", "altair": "ldap"}
LDAP_ROLE = "work-orion"
LDAP_HOST = f"{LDAP_ROLE}.{NS}.svc.cluster.local"
LDAP_PORT = 18448
LDAP_ORIGIN = f"https://{LDAP_HOST}:{LDAP_PORT}"
DEX_HOST = f"work-dex.{NS}.svc.cluster.local"
DEX_PORT = 18449
DEX_ORIGIN = f"https://{DEX_HOST}:{DEX_PORT}"
PLATFORM = "https://127.0.0.1:18443"
PEER_FIELDS = {"ldap_endpoint", "ldap_ca", "saml_metadata", "saml_certificate", "saml_entity_id"}


def _validate(origin, peers, clients):
    match = re.fullmatch(r"https://127\.0\.0\.1:([1-9][0-9]{0,4})", origin)
    require(match and int(match[1]) <= 65535 and int(match[1]) != 443, "E2E_WORK_ORIGIN")
    require(set(clients) == set(SLUGS) and all(
        isinstance(value, str) and re.fullmatch(r"[a-zA-Z0-9_-]{32,128}", value)
        for value in clients.values()) and len(set(clients.values())) == 2, "E2E_WORK_CLIENTS")
    require(set(peers) == PEER_FIELDS and all(
        isinstance(value, str) and value.strip() for value in peers.values()), "E2E_WORK_PEERS")
    # Only the namespace-local fixture service can be the bind destination.
    require(re.fullmatch(r"ldaps://[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?"
                         rf"(?:\.{re.escape(NS)}\.svc\.cluster\.local)?:6360/?",
                         peers["ldap_endpoint"]), "E2E_WORK_DIRECTORY")
    return int(match[1])


def _config(origin, peers, run_id):
    # Both authorities represent the same synthetic organization, not an IAM registration.
    organization = uuid.uuid5(uuid.NAMESPACE_URL, "work-connect-disposable:" + run_id)
    config = f"""origin = "{origin}"
database_url_file = "{MOUNT}/writer-url"

[server]
host = "127.0.0.1"
port = 0
tls_enabled = true
tls_port = 8443
tls_cert_path = "{MOUNT}/tls.crt"
tls_key_path = "{MOUNT}/tls.key"
"""
    providers = {
        "northwind": f"""type = "ldap"
endpoint = {json.dumps(peers["ldap_endpoint"])}
people_dn = "dc=example,dc=org"
ca_file = "{MOUNT}/directory-ca.pem"
""",
        "northwindsso": f"""type = "saml"
entity_id = {json.dumps(peers["saml_entity_id"])}
metadata_file = "{MOUNT}/idp.xml"
certificate_file = "{MOUNT}/metadata-signer.crt"
""",
    }
    for slug in SLUGS:
        config += f"""
[[connections]]
organization = "{organization}"
slug = "{slug}"
client_id = "{slug}"
redirect_uri = "{origin}/fixture/{slug}/callback"
client_secret_file = "{MOUNT}/{slug}-client"
signing_key_file = "{MOUNT}/{slug}.pem"

[connections.provider]
{providers[slug]}"""
    return config


def _material(pki, cli, *, enterprise=False):
    require(pki.resolve() == pki and all(
        path.is_file() and not path.is_symlink() for path in (pki / "ca.crt", pki / "ca.key")),
        "E2E_WORK_PKI")
    root = pki / (LDAP_ROLE if enterprise else ROLE)
    slugs = ENTERPRISE_SLUGS if enterprise else SLUGS
    require(not root.exists() and not root.is_symlink(), "E2E_WORK_PKI_COLLISION")
    root.mkdir(mode=0o700)
    extension = root / "tls.ext"
    san = "IP:127.0.0.1" + (f",DNS:{LDAP_HOST}" if enterprise else "")
    extension.write_text("basicConstraints=critical,CA:FALSE\n"
                         "keyUsage=critical,digitalSignature,keyEncipherment\n"
                         f"extendedKeyUsage=serverAuth\nsubjectAltName={san}\n", encoding="ascii")
    for leaf in ("tls", "pilot"):
        cli("openssl", ["req", "-new", "-newkey", "rsa:2048", "-noenc", "-sha256",
                        "-subj", "/CN=work-connect-" + leaf, "-keyout", str(root / (leaf + ".key")),
                        "-out", str(root / (leaf + ".csr"))])
        cli("openssl", ["x509", "-req", "-sha256", "-days", "1", "-in", str(root / (leaf + ".csr")),
                        "-CA", str(pki / "ca.crt"), "-CAkey", str(pki / "ca.key"),
                        "-set_serial", "0x" + secrets.token_hex(16), "-extfile", str(extension),
                        "-out", str(root / (leaf + ".crt"))])
    for slug in slugs:
        cli("openssl", ["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:3072",
                        "-out", str(root / (slug + ".pem"))])
    files = {"ca.crt": (pki / "ca.crt").read_bytes()}
    for name in ("tls.crt", "tls.key", "pilot.crt", "pilot.key", *(slug + ".pem" for slug in slugs)):
        path = root / name
        require(path.is_file() and not path.is_symlink() and path.stat().st_size, "E2E_WORK_PKI")
        path.chmod(0o600)
        files[name] = path.read_bytes()
    return files


def _writer(campaign, database):
    # Campaign.sql passes statements on stdin, never in the process argument list.
    password = campaign.r.cli("openssl", ["rand", "-hex", "32"]).decode("ascii").strip()
    require(re.fullmatch(r"[0-9a-f]{64}", password), "E2E_WORK_DATABASE_PASSWORD")
    campaign.sql(f"CREATE ROLE {database} LOGIN PASSWORD '{password}';\n"
                 f"CREATE DATABASE {database};\n"
                 f"REVOKE ALL ON DATABASE {database} FROM PUBLIC;\n"
                 f"GRANT CONNECT ON DATABASE {database} TO {database};")
    # Store::connect creates the proof table and indexes on this writer.
    campaign.sql(f"GRANT USAGE, CREATE ON SCHEMA public TO {database};", database)
    return (f"postgresql://{database}:{password}@postgres.{NS}.svc.cluster.local:5432/{database}"
            f"?sslmode=verify-full&sslrootcert={MOUNT}/ca.crt")


def _match(method, path):
    return {"path": path, "headers": [{"name": ":method", "string_match": {"exact": method}}]}


def _forward(method, path):
    route = {"match": _match(method, path), "route": {"cluster": ROLE}}
    # Match the WorkConnect form extractor's bound on the two registered ACS
    # endpoints. SCIM stays on the separately authenticated private listener.
    if method == "POST" and path in ("/work-connect/northwindsso/acs", "/work-connect/lyra/acs"):
        route["typed_per_filter_config"] = {"envoy.filters.http.buffer": {
            "@type": "type.googleapis.com/envoy.extensions.filters.http.buffer.v3.BufferPerRoute",
            "buffer": {"max_request_bytes": 512 * 1024},
        }}
    return route


def _pilot_routes():
    routes = [_forward("GET", "/work-connect/ready")]
    for slug in SLUGS:
        prefix = f"/work-connect/{slug}/"
        routes.extend(_forward("GET", prefix + path)
                      for path in (".well-known/openid-configuration", "jwks", "authorize"))
        routes.append(_forward("POST", prefix + "token"))
        routes.append(_forward("POST", prefix + ("ldap" if slug == "northwind" else "acs")))
        # A nonempty static page keeps Chromium on the redirect URL without reflecting its query.
        routes.append({
            "match": _match("GET", f"/fixture/{slug}/callback"),
            "direct_response": {"status": 200, "body": {"inline_string": LANDING}},
            "response_headers_to_add": [
                {"header": {"key": key, "value": value}, "append_action": "OVERWRITE_IF_EXISTS_OR_ADD"}
                for key, value in (("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store"),
                                   ("referrer-policy", "no-referrer"), ("content-security-policy", "default-src 'none'"))
            ],
        })
    return routes


def _envoy_config(port, *, enterprise=False):
    def address(number):
        return {"socket_address": {"address": "127.0.0.1", "port_value": number}}

    def transport(kind, context):
        return {"name": "envoy.transport_sockets.tls", "typed_config": {
            "@type": "type.googleapis.com/envoy.extensions.transport_sockets.tls.v3." + kind,
            "common_tls_context": context}}

    host = LDAP_HOST if enterprise else "127.0.0.1"
    public = _pilot_routes()
    if enterprise:
        # Discovery, keys and redemption are available to the in-cluster
        # OAuthConnect client, never through the browser port forward.
        public = [public[0], *[
            _forward(method, f"/work-connect/{slug}/{action}")
            for slug in ENTERPRISE_SLUGS
            for method, action in (("GET", "authorize"), ("POST", "acs" if PROTOCOLS[slug] == "saml" else "ldap"))]]
    # No admin listener, access logs, wildcard host, rewrite, external DNS or fallback route.
    manager = {
        "@type": "type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager",
        "stat_prefix": "work_pilot", "normalize_path": False, "merge_slashes": False,
        "common_http_protocol_options": {"headers_with_underscores_action": "REJECT_REQUEST"},
        "request_timeout": "15s", "stream_idle_timeout": "30s",
        "path_with_escaped_slashes_action": "REJECT_REQUEST",
        "route_config": {"name": "pilot", "virtual_hosts": [
            {"name": "bridge", "domains": [f"{host}:{port}"], "routes": public}]},
        "http_filters": [
            {"name": "envoy.filters.http.buffer", "typed_config": {
                "@type": "type.googleapis.com/envoy.extensions.filters.http.buffer.v3.Buffer",
                "max_request_bytes": 16384}},
            {"name": "envoy.filters.http.router", "typed_config": {
                "@type": "type.googleapis.com/envoy.extensions.filters.http.router.v3.Router"}},
        ],
    }
    listener = {
        "name": "pilot", "address": address(PROXY_PORT), "filter_chains": [{
            "transport_socket": transport("DownstreamTlsContext", {"tls_certificates": [{
                "certificate_chain": {"filename": PROXY + "/pilot.crt"},
                "private_key": {"filename": PROXY + "/pilot.key"}}]}),
            "filters": [{"name": "envoy.filters.network.http_connection_manager", "typed_config": manager}],
        }],
    }
    cluster = {
        "name": ROLE, "type": "STATIC", "connect_timeout": "5s",
        "load_assignment": {"cluster_name": ROLE, "endpoints": [
            {"lb_endpoints": [{"endpoint": {"address": address(8443)}}]}]},
        "transport_socket": transport("UpstreamTlsContext", {"validation_context": {
            "trusted_ca": {"filename": PROXY + "/ca.crt"},
            "match_typed_subject_alt_names": [{"san_type": "IP_ADDRESS", "matcher": {"exact": "127.0.0.1"}}],
        }}),
    }
    return json.dumps({"static_resources": {"listeners": [listener], "clusters": [cluster]}})


def _deployment(name, run_id, image, envoy, files, port, *, enterprise=False):
    host = LDAP_HOST if enterprise else "127.0.0.1"
    labels = {"aiforall.dev/k6-run": run_id, "aiforall.dev/k6-role": LDAP_ROLE if enterprise else ROLE}
    main = container(ROLE, image, [BINARY],
                     [{"name": "RUN_ENV", "value": "k6"},
                      {"name": "WORK_CONNECT_CONFIG", "value": MOUNT + "/work-connect.toml"}],
                     [{"name": "config", "mountPath": MOUNT, "readOnly": True}])
    main["securityContext"]["readOnlyRootFilesystem"] = True
    main["ports"] = [{"name": "https", "containerPort": 8443}]
    # Probe the entire in-Pod route with the browser's authority before opening the forward.
    main["readinessProbe"] = {
        "exec": {"command": ["curl", "--silent", "--fail", "--max-time", "3", "--noproxy", "*",
                             "--cacert", MOUNT + "/ca.crt", "--connect-to",
                             f"{host}:{port}:127.0.0.1:{PROXY_PORT}",
                             f"https://{host}:{port}/work-connect/ready"]},
        "periodSeconds": 3, "timeoutSeconds": 5,
    }
    proxy = container("pilot", envoy, ["/usr/local/bin/envoy", "-c", PROXY + "/envoy.json",
                      "--disable-hot-restart", "--concurrency", "1", "--log-level", "off"],
                      [], [{"name": "pilot", "mountPath": PROXY, "readOnly": True}])
    proxy["imagePullPolicy"] = "IfNotPresent"
    proxy["securityContext"]["readOnlyRootFilesystem"] = True
    proxy["ports"] = [{"name": "pilot", "containerPort": PROXY_PORT}]
    proxy_files = {"pilot.crt", "pilot.key", "envoy.json"}
    volumes = [secret_volume("config", name, sorted(files.keys() - proxy_files)),
               secret_volume("pilot", name, sorted(proxy_files | {"ca.crt"}))]
    return {
        "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": name, "namespace": NS},
        "spec": {"replicas": 1, "selector": {"matchLabels": labels}, "template": {
            "metadata": {"labels": labels | {"aiforall.dev/kind-minimal": "true"}},
            "spec": {"automountServiceAccountToken": False, "securityContext": {
                "runAsNonRoot": True, "runAsUser": 1000, "runAsGroup": 1000, "fsGroup": 1000,
                "seccompProfile": {"type": "RuntimeDefault"}},
                "containers": [main, proxy], "volumes": volumes},
        }},
    }


def _get(context, port, path):
    # Direct connection: neither proxy environment nor HTTP redirects select a second target.
    with closing(HTTPSConnection("127.0.0.1", port, context=context, timeout=10)) as connection:
        connection.request("GET", path)
        response = connection.getresponse()
        require(response.status == 200 and response.headers.get_content_type() == "application/json",
                "E2E_WORK_HTTP")
        raw = response.read(65537)
        require(len(raw) <= 65536, "E2E_WORK_HTTP_LIMIT")
        value = strict_json(raw)
        require(isinstance(value, dict), "E2E_WORK_JSON")
        return value


def _admit_callback(context, port, slug):
    with closing(HTTPSConnection("127.0.0.1", port, context=context, timeout=10)) as connection:
        connection.request("GET", f"/fixture/{slug}/callback?probe=1")
        response = connection.getresponse()
        require(response.status == 200 and response.headers.get("Content-Type") == "text/html; charset=utf-8"
                and response.headers.get("Cache-Control") == "no-store"
                and response.headers.get("Referrer-Policy") == "no-referrer"
                and response.read(len(LANDING) + 1) == LANDING.encode(), "E2E_WORK_CALLBACK")


def _admit(ca, port):
    context = ssl.create_default_context(cafile=str(ca))
    report = _get(context, port, "/work-connect/ready")
    checks = report.get("checks")
    require(report.get("status") == "ready" and report.get("service") == "work-connect-service"
            and isinstance(checks, dict) and isinstance(checks.get("database"), dict)
            and checks["database"].get("status") == "ok", "E2E_WORK_READY")
    for slug in SLUGS:
        issuer = f"https://127.0.0.1:{port}/work-connect/{slug}"
        discovery = _get(context, port, f"/work-connect/{slug}/.well-known/openid-configuration")
        require(discovery == {
            "issuer": issuer, "authorization_endpoint": issuer + "/authorize",
            "token_endpoint": issuer + "/token", "jwks_uri": issuer + "/jwks",
            "scopes_supported": ["openid"], "response_types_supported": ["code"],
            "subject_types_supported": ["pairwise"], "id_token_signing_alg_values_supported": ["RS256"],
            "token_endpoint_auth_methods_supported": ["client_secret_basic"],
            "grant_types_supported": ["authorization_code"], "code_challenge_methods_supported": ["S256"],
        }, "E2E_WORK_DISCOVERY")
        _admit_callback(context, port, slug)


def create_bridge(campaign, *, bridge_origin: str, peers: dict, clients: dict) -> None:
    """Run after companion image loading and peer provisioning, before browser admission."""
    port = _validate(bridge_origin, peers, clients)
    state = campaign.state
    run_id = state["run_id"]
    require(re.fullmatch(r"[a-f0-9]{32}", run_id) and state["name"] == "k6-" + run_id
            and state["values"]["database"] == "k6_" + run_id, "E2E_WORK_SCOPE")
    recovery = state["images"]["roles"].get(RECOVERY_ROLE, {})
    image = recovery.get("tag", "")
    abi = recovery.get("abi", {})
    require(re.fullmatch(r"local/k6-recovery:k6-[1-9][0-9]*-[1-9][0-9]*", image)
            and abi.get("resolution") == "PASS" and BINARY in abi.get("paths", []), "E2E_WORK_IMAGE")
    envoy = strict_json(Path(__file__).with_name("fixtures.lock.json").read_bytes()).get("envoy", "")
    require(re.fullmatch(r"envoyproxy/envoy:v[0-9]+\.[0-9]+\.[0-9]+@sha256:[0-9a-f]{64}", envoy),
            "E2E_WORK_ENVOY_PIN")
    pki = campaign.root / "private/pki"
    files = _material(pki, campaign.r.cli)
    files.update({"work-connect.toml": _config(bridge_origin, peers, run_id), "envoy.json": _envoy_config(port),
                  "directory-ca.pem": peers["ldap_ca"], "idp.xml": peers["saml_metadata"],
                  "metadata-signer.crt": peers["saml_certificate"],
                  "writer-url": _writer(campaign, state["values"]["database"] + "_work")})
    files.update({slug + "-client": clients[slug] for slug in SLUGS})
    name = state["name"] + "-" + ROLE
    campaign.secret(name, files)
    campaign.create(_deployment(name, run_id, image, envoy, files, port))
    campaign.rollout(name)
    campaign.forward(ROLE, port, PROXY_PORT)
    _admit(pki / "ca.crt", port)


def _activate_config(campaign, role, original, extra):
    """Mount a new, run-owned immutable configuration on the exact deployment."""
    require(role in ("iam", "oauth"), "E2E_WORK_CONFIG_ROLE")
    deployment = campaign.receipt("Deployment", campaign.state["name"] + "-" + role)
    old = deployment["name"] + "-config"
    campaign.receipt("Secret", old)
    source = dict(original)
    for key in ("development.toml", "k6.toml"):
        source[key] += "\n" + extra
    name = old + "-orion"
    campaign.secret(name, source)
    # Identify the existing named volume without reading Secret contents.
    volumes = strict_json(campaign.r.k(["get", "deployment", deployment["name"],
        "-o", "jsonpath={.spec.template.spec.volumes}"]))
    index, = [index for index, volume in enumerate(volumes) if volume["name"] == "config"]
    prefix = f"/spec/template/spec/volumes/{index}"
    patch = [{"op": "test", "path": "/metadata/uid", "value": deployment["uid"]},
             {"op": "test", "path": prefix + "/name", "value": "config"},
             {"op": "test", "path": prefix + "/secret/secretName", "value": old},
             {"op": "replace", "path": prefix + "/secret/secretName", "value": name}]
    campaign.r.k(["patch", "deployment", deployment["name"], "--type=json", "-p", json.dumps(patch), "-o", "name"])
    campaign.rollout(deployment["name"])


def _callbacks(slug):
    base = f"{PLATFORM}/iam/api/auth/{slug}/"
    return [base + suffix for suffix in ("callback", "test-callback", "signup-callback")]


def create_enterprise(campaign, peers, organization, archive, iam, oauth, *, ad_seed=None):
    """Deploy four primary authorities and an independent connection for the sealed population."""
    from work_connect_peers import create_dex, create_nova_directory

    state = campaign.state
    run = state["run_id"]
    require(re.fullmatch(r"[a-f0-9]{32}", run) and state["name"] == "k6-" + run
            and state["values"]["database"] == "k6_" + run and str(uuid.UUID(organization)) == organization
            and uuid.UUID(organization).int != 0 and str(uuid.UUID(archive)) == archive
            and uuid.UUID(archive).int != 0 and archive != organization,
            "E2E_WORK_ORGANIZATION_SCOPE")
    require(peers == campaign.work_directory[0] and peers["ldap_endpoint"] ==
            f"ldaps://{state['name']}-openldap.{NS}.svc.cluster.local:6360", "E2E_WORK_DIRECTORY")
    recovery = state["images"]["roles"][RECOVERY_ROLE]
    require(recovery["abi"]["resolution"] == "PASS" and BINARY in recovery["abi"]["paths"],
            "E2E_WORK_IMAGE")
    name = state["name"] + "-" + LDAP_ROLE
    gateway = strict_json(Path(__file__).with_name("fixtures.lock.json").read_bytes())["envoy"]
    require(re.fullmatch(r"envoyproxy/envoy:v[0-9]+\.[0-9]+\.[0-9]+@sha256:[0-9a-f]{64}", gateway),
            "E2E_WORK_ENVOY_PIN")
    files = _material(campaign.root / "private/pki", campaign.r.cli, enterprise=True)
    nova, password = create_nova_directory(campaign)
    directories = {"orion": peers, "nova": nova, "altair": nova}
    protocols = dict(PROTOCOLS)
    if ad_seed is not None:
        from ad_lab import deploy_peer
        directories["orion"] = deploy_peer(campaign, ad_seed)
        protocols["orion"] = "ad"
    require(nova["ldap_endpoint"] == f"ldaps://{state['name']}-nova-ldap.{NS}.svc.cluster.local:6360"
            and nova["ldap_ca"] != peers["ldap_ca"] and files["orion.pem"] != files["nova.pem"],
            "E2E_WORK_DIRECTORY_ISOLATION")
    config = f"""origin = "{LDAP_ORIGIN}"
database_url_file = "{MOUNT}/writer-url"
[server]
host = "0.0.0.0"
port = 0
tls_enabled = true
tls_port = 8443
tls_cert_path = "{MOUNT}/tls.crt"
tls_key_path = "{MOUNT}/tls.key"
"""
    vendors, connectors, slots = {}, {}, {}
    for slug in ENTERPRISE_SLUGS:
        issuer = f"{LDAP_ORIGIN}/work-connect/{slug}"
        callback, test_callback, signup_callback = _callbacks(slug)
        slots[slug] = {"registration": str(uuid.uuid4()), "connection": str(uuid.uuid4()), "issuer": issuer}
        connectors[slug] = secrets.token_hex(32)
        files[slug + "-client"] = secrets.token_urlsafe(32)
        config += f"""[[connections]]
organization = "{archive if slug == 'altair' else organization}"
slug = "{slug}"
client_id = "{slug}"
redirect_uri = "{callback}"
test_redirect_uri = "{test_callback}"
signup_redirect_uri = "{signup_callback}"
client_secret_file = "{MOUNT}/{slug}-client"
signing_key_file = "{MOUNT}/{slug}.pem"
[connections.provider]
"""
        if slug == "lyra":
            files["idp.xml"] = peers["saml_metadata"]
            files["metadata-signer.crt"] = peers["saml_certificate"]
            config += f"""type = "saml"
entity_id = {json.dumps(peers["saml_entity_id"])}
metadata_file = "{MOUNT}/idp.xml"
certificate_file = "{MOUNT}/metadata-signer.crt"
"""
        elif protocols[slug] == "ad":
            require(slug == "orion" and ad_seed is not None, "E2E_AD_PROFILE")
            files["orion-ca.pem"] = directories[slug]["ldap_ca"]
            files["reader-password"] = ad_seed["reader_password"]
            template = (Path(__file__).parent / "config/ad-provider.toml.in").read_text(encoding="utf-8")
            config += template.replace("__AD_ENDPOINT__", directories[slug]["ldap_endpoint"]).replace(
                "__AD_READER__", str(uuid.UUID(ad_seed["reader"]))) + '\nsamba_domain = "EXAMPLE"\n'
        else:
            files[slug + "-ca.pem"] = directories[slug]["ldap_ca"]
            config += f"""type = "ldap"
endpoint = {json.dumps(directories[slug]["ldap_endpoint"])}
people_dn = "dc=example,dc=org"
ca_file = "{MOUNT}/{slug}-ca.pem"
"""
        vendors[slug] = _vendor(slug, issuer, files[slug + "-client"], connectors[slug])
    require(files["orion-client"] != files["nova-client"] and connectors["orion"] != connectors["nova"],
            "E2E_WORK_CLIENTS")
    files.update({"work-connect.toml": config, "envoy.json": _envoy_config(LDAP_PORT, enterprise=True),
                  "writer-url": _writer(campaign, state["values"]["database"] + "_orion")})
    deployment = _deployment(name, run, recovery["tag"], gateway, files, LDAP_PORT, enterprise=True)
    if ad_seed is not None:
        # A single AD reader validation uses the full 512 MiB Argon2id profile.
        deployment["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["memory"] = "1536Mi"
    campaign.secret(name, files)
    campaign.create({"apiVersion": "v1", "kind": "Service", "metadata": {"name": LDAP_ROLE},
                     "spec": {"selector": deployment["spec"]["selector"]["matchLabels"],
                              "ports": [{"name": "https", "port": LDAP_PORT, "targetPort": 8443}]}})
    campaign.create(deployment)
    campaign.rollout(name)
    campaign.forward(LDAP_ROLE, LDAP_PORT, PROXY_PORT)
    dex_secret = secrets.token_urlsafe(32)
    issuer = create_dex(campaign, dex_secret, _callbacks("vega"), ad_seed=ad_seed)
    slots["vega"] = {"registration": str(uuid.uuid4()), "connection": str(uuid.uuid4()), "issuer": issuer}
    connectors["vega"] = secrets.token_hex(32)
    vendors["vega"] = _vendor("vega", issuer, dex_secret, connectors["vega"])
    _activate_config(campaign, "oauth", oauth, "".join(vendors.values()))
    policy = "".join(_policy(state, archive if slug == "altair" else organization,
                             slug, slots[slug], files, vendors[slug], connectors[slug], protocol=protocol)
                     for slug, protocol in protocols.items())
    _activate_config(campaign, "iam", iam, policy)
    campaign.wait_endpoint()
    return {**slots["orion"], "second": {**slots["nova"], "directory_password": password},
            "saml": slots["lyra"], "oidc": slots["vega"], "archive": slots["altair"]}


def _vendor(slug, issuer, client, connector):
    origin = DEX_ORIGIN if slug == "vega" else LDAP_ORIGIN
    return f"""[[providers]]
id = "{slug}"
client_id = "{slug}"
client_secret = "{client}"
hmac_secret = "{connector}"
redirect_uris = {json.dumps(_callbacks(slug))}
scopes = ["openid"]
pkce_supported = true
secrets_mode = "direct"
transport_security = "verified"
ca_cert_file = "/app/certs/ca.crt"
token_auth_method = "client_secret_basic"
[providers.profile]
kind = "oidc"
issuer = "{issuer}"
allowed_endpoint_origins = ["{origin}"]
"""


def _policy(state, organization, slug, slot, files, vendor, connector, *, protocol=None):
    # The approved fixture material is the exact tenant-specific deployment,
    # not a caller-submitted version or an external verification result.
    protocol = protocol or PROTOCOLS[slug]
    trust = {"oidc": ["ca.crt"], "saml": ["idp.xml", "metadata-signer.crt"],
             "ldap": [slug + "-ca.pem"], "ad": [slug + "-ca.pem"]}[protocol]
    if slug in ENTERPRISE_SLUGS:
        trust.extend(["work-connect.toml", slug + ".pem"])
    digest = hashlib.sha256(vendor.encode())
    for key in trust:
        material = files[key]
        digest.update(material.encode() if isinstance(material, str) else material)
    fingerprint = list(digest.digest())
    return f"""[[idp.connectors]]
id = "{slug}"
base_url = "https://{state['name']}-oauth.{NS}.svc.cluster.local:8443/oauth-connect/{slug}"
hmac_secret = "{connector}"
pkce_supported = true
redirect_uris = {json.dumps(_callbacks(slug))}
[[work_connections]]
organization_id = "{organization}"
registration_id = "{slot['registration']}"
connection_id = "{slot['connection']}"
authority_id = "{uuid.uuid4()}"
slug = "{slug}"
protocol = "{protocol}"
issuer = "{slot['issuer']}"
namespace = "{slug}-{state['run_id']}"
client_id = "{slug}"
default_version = 1
[[work_connections.versions]]
version = 1
approved_fingerprint = {fingerprint}
deployed_fingerprint = {fingerprint}
"""
