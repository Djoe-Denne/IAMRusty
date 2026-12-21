"""Disposable external protocol peers for the WorkConnect test relying party."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.client import HTTPSConnection, HTTPException
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import re
import secrets
import ssl
import time
import uuid
from xml.etree import ElementTree as ET

from binaries import ROOT, Refused, require, strict_json
from runtime import NS
import samba_lab
from work_connect_bridge import DEX_HOST, DEX_ORIGIN, DEX_PORT, LDAP_ORIGIN, LDAP_ROLE, ROLE as PILOT_ROLE


FIXTURES = ROOT / "services/WorkConnect/tests/fixtures"
# Same multi-architecture indexes as the native fixtures. Schedule only on Linux/amd64.
IMAGES = {
    "openldap": "osixia/openldap:2.6.15@sha256:b804ae8b3f3e50be7315916e929ad7b21897a2f7eb3a482096967f509c61d264",
    "saml": "cirrusid/simplesamlphp:v2.5.3.1.20261023T014150@sha256:ae33d1faa5ce1ca0171ffb30916261bdb90bc4e734154db254c9735de8696240",
    "dex": "dexidp/dex:v2.46.1@sha256:65b72ca0f4b0bf6d4ada84ec21da8851782563404ac7b8f926923d27ceced9ab",
}
ENTITY = "https://sso.example.org/idp"
SAML_PORT = 18447
SAML_ORIGIN = f"https://localhost:{SAML_PORT}"
BASE = "/simplesaml/"
MAX_METADATA = 128 * 1024
ATTEMPTS = 15
DIRECTORY_PHASES = ("administration", "membership", "rename", "disable", "enable", "outage", "restore", "managed", "resume")
NOVA = "nova-ldap"
AD_PEER = "ad-contract"
DIRECTORY_CLIENTS = {"openldap": (PILOT_ROLE, LDAP_ROLE), NOVA: (LDAP_ROLE,), AD_PEER: (LDAP_ROLE, "directory"),
                     "sealed-first": ("directory",), "sealed-next": ("directory",)}
DIRECTORY_FILES = "/container/services/openldap/assets/certs/"
CONTROLLER = "cn=phase,dc=example,dc=org"
# This 6x fragment precedes the image's 65-database-acl anonymous bind grant.
# Disabling an account changes neither its password nor its entryUUID.
DIRECTORY_POLICY = f"""olcAccess: to dn.exact="uid=sam,dc=example,dc=org" filter=(employeeType=disabled) attrs=userPassword by * none
olcAccess: to dn.exact="dc=example,dc=org" attrs=children by dn.exact="{CONTROLLER}" write by * break
olcAccess: to dn.exact="uid=alex,dc=example,dc=org" attrs=entry,uid by dn.exact="{CONTROLLER}" write by * break
olcAccess: to dn.exact="uid=sam,dc=example,dc=org" attrs=entry,uid,employeeType by dn.exact="{CONTROLLER}" write by * break
olcAccess: to dn.one="dc=example,dc=org" attrs=entryUUID by dn.exact="{CONTROLLER}" read by * break
"""
XML_NS = {"md": "urn:oasis:names:tc:SAML:2.0:metadata", "ds": "http://www.w3.org/2000/09/xmldsig#"}


def _leaf(campaign, name, sans=None, *, authority=None):
    pki = campaign.root / "private/pki"
    authority = authority or pki
    stem = pki / "peers" / name
    key, csr, crt, ext = (stem.with_suffix(suffix) for suffix in (".key", ".csr", ".crt", ".ext"))
    usage = "keyUsage=critical,digitalSignature"
    if sans:
        usage += ",keyEncipherment\nextendedKeyUsage=serverAuth\nsubjectAltName=" + sans
    ext.write_text("basicConstraints=critical,CA:FALSE\n" + usage + "\n", encoding="ascii")
    campaign.r.cli("openssl", ["req", "-new", "-newkey", "rsa:2048", "-noenc", "-sha256",
                               "-subj", "/CN=" + name, "-keyout", str(key), "-out", str(csr)])
    key.chmod(0o600)
    campaign.r.cli("openssl", ["x509", "-req", "-sha256", "-days", "1", "-in", str(csr),
                               "-CA", str(authority / "ca.crt"), "-CAkey", str(authority / "ca.key"),
                               "-set_serial", "0x" + secrets.token_hex(16), "-extfile", str(ext), "-out", str(crt)])
    return crt.read_text(encoding="ascii"), key.read_text(encoding="ascii")


def _metadata(raw, origin, certificate):
    """Check readiness and key continuity; WorkConnect verifies the XML signature."""
    require(0 < len(raw) <= MAX_METADATA and b"<!DOCTYPE" not in raw and b"PRIVATE KEY" not in raw,
            "E2E_WORK_METADATA_BODY")
    try:
        xml = raw.decode("utf-8")
        root = ET.fromstring(xml)
    except (UnicodeError, ET.ParseError, ValueError):
        raise Refused("E2E_WORK_METADATA_XML") from None
    require(root.tag == "{" + XML_NS["md"] + "}EntityDescriptor" and root.get("entityID") == ENTITY
            and root.get("ID"), "E2E_WORK_METADATA_ENTITY")
    signatures = root.findall("ds:Signature", XML_NS)
    descriptors = root.findall("md:IDPSSODescriptor", XML_NS)
    require(len(signatures) == len(descriptors) == 1, "E2E_WORK_METADATA_SHAPE")
    signature, descriptor = signatures[0], descriptors[0]
    references = signature.findall("ds:SignedInfo/ds:Reference", XML_NS)
    require(len(references) == 1 and references[0].get("URI") == "#" + root.get("ID")
            and (references[0].findtext("ds:DigestValue", "", XML_NS) or "").strip()
            and (signature.findtext("ds:SignatureValue", "", XML_NS) or "").strip(),
            "E2E_WORK_METADATA_SIGNATURE")
    expected = "".join(certificate.splitlines()[1:-1])
    keys = [key for key in descriptor.findall("md:KeyDescriptor", XML_NS)
            if key.get("use", "signing") == "signing"]
    path = "ds:KeyInfo/ds:X509Data/ds:X509Certificate"
    require(expected and keys and all(
        ["".join((node.text or "").split()) for node in key.findall(path, XML_NS)] == [expected]
        for key in [signature, *keys]), "E2E_WORK_METADATA_CERTIFICATE")
    services = descriptor.findall("md:SingleSignOnService", XML_NS)
    require(any(s.get("Binding") == "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" for s in services)
            and all(s.get("Location", "").startswith(origin + BASE) for s in services),
            "E2E_WORK_METADATA_SSO")
    return xml


def _observe(context, certificate):
    # Direct connection: neither HTTP proxy discovery nor redirect following.
    for _ in range(ATTEMPTS):
        client = HTTPSConnection("localhost", SAML_PORT, context=context, timeout=3)
        try:
            client.request("GET", BASE + "module.php/saml/idp/metadata")
            response = client.getresponse()
            if response.status == 200:
                return _metadata(response.read(MAX_METADATA + 1), SAML_ORIGIN, certificate)
            require(response.status in (502, 503, 504), "E2E_WORK_METADATA_STATUS")
        except ssl.SSLCertVerificationError:
            raise Refused("E2E_WORK_METADATA_TLS") from None
        except (OSError, HTTPException):
            pass
        finally:
            client.close()
        time.sleep(0.4)
    raise Refused("E2E_WORK_METADATA_TIMEOUT")


def _labels(campaign, role):
    return {"aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": role}


def _deploy(campaign, role, uid, port, files, mounts, writable, env, readiness, *, secret_env=(), negotiate=None):
    name = campaign.state["name"] + "-" + role
    labels = _labels(campaign, role)
    campaign.secret(name, files)
    ingress = []
    if role in DIRECTORY_CLIENTS:
        clients = [{"podSelector": {"matchLabels": _labels(campaign, bridge)}}
                   for bridge in DIRECTORY_CLIENTS[role]]
        ingress.append({"from": clients,
                        "ports": [{"protocol": "TCP", "port": port}]})
        campaign.create({"apiVersion": "v1", "kind": "Service", "metadata": {"name": name},
                         "spec": {"selector": labels, "ports": [{"name": "ldaps", "port": port}]}})
    elif role == "dex":
        ingress.append({"from": [{"podSelector": {"matchLabels": _labels(campaign, "oauth")}}],
                        "ports": [{"protocol": "TCP", "port": port}]})
        campaign.create({"apiVersion": "v1", "kind": "Service",
                         "metadata": {"name": "work-dex", "namespace": NS},
                         "spec": {"selector": labels, "ports": [{"name": "https", "port": port}]}})
    campaign.create({"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": {"name": name},
                     "spec": {"podSelector": {"matchLabels": labels}, "policyTypes": ["Ingress", "Egress"],
                              "ingress": ingress, "egress": []}})
    volumes = [{"name": "files", "secret": {"secretName": name, "defaultMode": 0o440}}]
    bindings = [{"name": "files", "subPath": key, "mountPath": path, "readOnly": True}
                for key, path in mounts.items()]
    for index, path in enumerate(writable):
        volume = "scratch-" + str(index)
        volumes.append({"name": volume, "emptyDir": {"sizeLimit": "128Mi"}})
        bindings.append({"name": volume, "mountPath": path})
    environment = [{"name": key, "value": value} for key, value in env.items()]
    environment.extend({"name": key, "valueFrom": {"secretKeyRef": {"name": name, "key": key}}}
                       for key in secret_env)
    capabilities = {"drop": ["ALL"]}
    if role == AD_PEER:
        image = samba_lab.image(campaign.state)
    else:
        image = IMAGES["openldap" if role in DIRECTORY_CLIENTS else role]
    container = {
        "name": role, "image": image, "imagePullPolicy": "IfNotPresent",
        "ports": [{"containerPort": port}], "env": environment, "volumeMounts": bindings,
        "readinessProbe": {**readiness, "periodSeconds": 3, "timeoutSeconds": 3},
        "resources": {"requests": {"cpu": "50m", "memory": "96Mi"}, "limits": {"cpu": "1", "memory": "512Mi"}},
        "securityContext": {"allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True,
                            "capabilities": capabilities},
    }
    if role in DIRECTORY_CLIENTS:
        environment.append({"name": "K6_DIRECTORY_UID", "valueFrom": {"fieldRef": {"fieldPath": "metadata.uid"}}})
    if role in DIRECTORY_CLIENTS and role != AD_PEER:
        # Keep osixia's entrypoint: startup copies the built-ins and overlays
        # into these UID-owned directories before bootstrap reads them.
        container["args"] = ["--pre-startup-cmd",
                             f"mkdir -p {env['OPENLDAP_MODULES_DIR']} {env['OPENLDAP_SCHEMAS_DIR']}"]
    elif role == "dex":
        container["command"] = ["/usr/local/bin/dex", "serve", "/etc/dex/config.json"]
    elif role != AD_PEER:
        # Modules are already installed. Skip the root-only staging script and
        # mount a private key directory traversable by the Apache worker UID.
        container["command"] = ["apache2-foreground"]
        capabilities["add"] = ["NET_BIND_SERVICE"]
        volumes.append({"name": "apache-key", "secret": {"secretName": name, "defaultMode": 0o440,
                                                        "items": [{"key": "local.key", "path": "local.key"}]}})
        bindings.append({"name": "apache-key", "mountPath": "/etc/ssl/private", "readOnly": True})
    pod = {
        "hostname": name, "automountServiceAccountToken": False, "enableServiceLinks": False,
        "nodeSelector": {"kubernetes.io/os": "linux", "kubernetes.io/arch": "amd64"},
        "securityContext": {"runAsNonRoot": True, "runAsUser": uid, "runAsGroup": uid, "fsGroup": uid,
                            "seccompProfile": {"type": "RuntimeDefault"}},
        "containers": [container], "volumes": volumes,
    }
    if role == AD_PEER:
        samba_lab.configure_dc(pod)
    if negotiate is not None:
        require(role == "dex", "E2E_SAMBA_PROVIDER_ROLE")
        samba_lab.add_negotiate(campaign, pod, name, negotiate)
    campaign.create({"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": name},
                     "spec": {"replicas": 1, "selector": {"matchLabels": labels},
                              "template": {"metadata": {"labels": labels}, "spec": pod}}})
    campaign.rollout(name)
    if role == AD_PEER:
        campaign.state["work_connect_peers"][role] = image
        campaign.r.save()


def _directory(campaign, password, ca, *, role="openldap", authority=None):
    require(role in ("openldap", NOVA) and (authority is not None) == (role == NOVA), "E2E_DIRECTORY_ROLE")
    name = campaign.state["name"] + "-" + role
    host = f"{name}.{NS}.svc.cluster.local"
    crt, key = _leaf(campaign, role, f"DNS:{host},DNS:{name}", authority=authority)
    ldif = (FIXTURES / "openldap/resources/user.ldif").read_text(encoding="utf-8")
    require(ldif.count("{{password}}") == 1, "E2E_WORK_LDIF_TEMPLATE")
    internal = {"ready": secrets.token_urlsafe(32)}
    if role == "openldap":
        internal["phase"] = secrets.token_urlsafe(32)
    entries = [ldif.replace("{{password}}", password).strip()]
    # Neither internal principal has a uid DN usable through WorkConnect.
    for cn, key_material in internal.items():
        entries.append(f"dn: cn={cn},dc=example,dc=org\nobjectClass: inetOrgPerson\n"
                       f"cn: {cn}\nsn: Fixture\nuserPassword: {key_material}")
    files = {"tls.crt": crt, "tls.key": key, "ca.crt": ca, "bind": password, **internal,
             "66-self.ldif": "olcAccess: to attrs=entryUUID by self read by * break\n",
             "90-user.ldif": "\n\n".join(entries) + "\n"}
    certs = DIRECTORY_FILES
    bootstrap = "/container/services/openldap-bootstrap/assets/ldif/"
    mounts = {"tls.crt": certs + "tls.crt", "tls.key": certs + "tls.key", "ca.crt": certs + "ca.crt",
              **{key: certs + key for key in internal},
              "66-self.ldif": bootstrap + "config/custom/66-self.ldif",
              "90-user.ldif": bootstrap + "data/custom/90-user.ldif", "bind": certs + "bind"}
    if role == "openldap":
        files["61-phase.ldif"] = DIRECTORY_POLICY
        mounts["61-phase.ldif"] = bootstrap + "config/custom/61-phase.ldif"
    # Supplied, locked root hashes avoid the image's random password log.
    env = {"OPENLDAP_BOOTSTRAP_SUFFIX": "dc=example,dc=org", "OPENLDAP_BOOTSTRAP_ORGANIZATION": "WorkConnect test",
           "OPENLDAP_MODULES_DIR": "/run/ldap-modules", "OPENLDAP_SCHEMAS_DIR": "/run/ldap-schemas",
           "OPENLDAP_BOOTSTRAP_TLS": "true", "OPENLDAP_URLS": "ldaps://:6360",
           "OPENLDAP_BOOTSTRAP_CONFIG_ROOT_PASSWORD_HASHED": "{CRYPT}!",
           "OPENLDAP_BOOTSTRAP_DATA_ROOT_PASSWORD_HASHED": "{CRYPT}!",
           "LDAPTLS_CACERT": certs + "ca.crt", "LDAPTLS_REQCERT": "demand", "LDAPURI": f"ldaps://{name}:6360"}
    # The short name resolves via the Pod's own hostname before Service readiness.
    probe = ('test ! -e /run/k6-offline; ldapsearch -LLL -x -H "$LDAPURI" -D cn=ready,dc=example,dc=org '
             '-y /container/services/openldap/assets/certs/ready -b cn=ready,dc=example,dc=org '
             "-s base '(objectClass=*)' entryUUID | grep -Eq '^entryUUID: [0-9a-fA-F-]{36}$'")
    _deploy(campaign, role, 911, 6360, files, mounts,
            ["/run", "/tmp", "/etc/openldap/slapd.d", "/var/lib/openldap/openldap-data", "/var/lib/openldap/run"],
            env, {"exec": {"command": ["/bin/sh", "-ec", probe]}, "failureThreshold": 1})
    return "ldaps://" + host + ":6360"


def create_nova_directory(campaign):
    """Provision a second private CA and backend, not an alias of the pilot."""
    state = campaign.state
    run = state["run_id"]
    require(re.fullmatch(r"[a-f0-9]{32}", run) and state["name"] == "k6-" + run
            and state["work_connect_peers"] == IMAGES, "E2E_NOVA_SCOPE")
    base = campaign.root / "private/pki/peers"
    root = base / "nova-root"
    require(base.is_dir() and base.resolve() == base and not root.exists() and not root.is_symlink(),
            "E2E_NOVA_PKI")
    root.mkdir(mode=0o700)
    campaign.r.cli("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-noenc", "-sha256", "-days", "1",
                              "-subj", "/CN=Nova disposable directory", "-addext", "basicConstraints=critical,CA:TRUE,pathlen:0",
                              "-addext", "keyUsage=critical,keyCertSign,cRLSign",
                              "-keyout", str(root / "ca.key"), "-out", str(root / "ca.crt")])
    (root / "ca.key").chmod(0o600)
    ca = (root / "ca.crt").read_text(encoding="ascii")
    password = secrets.token_urlsafe(32)
    original, primary_password = campaign.work_directory
    require(ca != original["ldap_ca"] and password != primary_password, "E2E_NOVA_MATERIAL")
    state["work_connect_peers"][NOVA] = IMAGES["openldap"]
    campaign.r.save()
    endpoint = _directory(campaign, password, ca, role=NOVA, authority=root)
    return {"ldap_endpoint": endpoint, "ldap_ca": ca}, password


class _DirectoryEndpoint:
    """Operate only on the original disposable peer, never on a replacement."""

    def __init__(self, campaign, role="openldap"):
        require(role in DIRECTORY_CLIENTS, "E2E_DIRECTORY_ROLE")
        self.campaign = campaign
        self.role = role
        self.name = campaign.state["name"] + "-" + role
        self.uri = f"ldaps://{self.name}:6360"
        self.service_uid = campaign.receipt("Service", self.name)["uid"]
        pod = campaign.pod(role)  # verifies Deployment → ReplicaSet → Pod
        self.pod = pod["metadata"]["name"]
        self.uid = pod["metadata"]["uid"]
        self.ip = pod["status"]["podIP"]
        self.offline = False
        self._endpoint(True)

    def _exec(self, *args, data=None, expected=0):
        # A name alone is not an ownership proof. Check the downward API UID
        # inside the same exec before any writes; never evaluate request data.
        return self.campaign.r.k(["exec", *(["-i"] if data else []), self.pod, "-c", self.role, "--",
                                  "/bin/sh", "-ec", 'test "$K6_DIRECTORY_UID" = "$1"; shift; exec "$@"',
                                  "phase", self.uid, *args], stdin=data, expected=expected, timeout=8)

    def _endpoint(self, ready):
        service = strict_json(self.campaign.r.k(["get", "service", self.name, "-o", "json"], timeout=5))
        require(service["metadata"]["uid"] == self.service_uid and not service["metadata"].get("deletionTimestamp")
                and service["spec"]["selector"] == _labels(self.campaign, self.role)
                and not service["spec"].get("publishNotReadyAddresses"), "E2E_DIRECTORY_SERVICE")
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            slices = strict_json(self.campaign.r.k(["get", "endpointslices", "--selector",
                "kubernetes.io/service-name=" + self.name, "-o", "json"], timeout=5))["items"]
            require(len(slices) == 1 and any(owner["kind"] == "Service" and owner["uid"] == self.service_uid
                    for owner in slices[0]["metadata"]["ownerReferences"])
                    and [port["port"] for port in slices[0]["ports"]] == [6360], "E2E_DIRECTORY_SLICE")
            endpoints = slices[0]["endpoints"]
            require(len(endpoints) == 1 and endpoints[0]["targetRef"]["uid"] == self.uid
                    and endpoints[0]["addresses"] == [self.ip]
                    and not endpoints[0]["conditions"].get("terminating"), "E2E_DIRECTORY_BACKEND")
            if endpoints[0]["conditions"].get("ready") is ready:
                return
            time.sleep(0.25)
        raise Refused("E2E_DIRECTORY_READINESS")


class _Directory(_DirectoryEndpoint):
    """Only the sign-in peers expose test accounts and the rename controls."""

    def __init__(self, campaign, role="openldap"):
        require(role in ("openldap", NOVA), "E2E_DIRECTORY_ROLE")
        super().__init__(campaign, role)
        self.subject = self._subject("alex")

    def _subject(self, user, *, disabled=False):
        dn = f"uid={user},dc=example,dc=org"
        search = ["ldapsearch", "-LLL", "-x", "-H", self.uri, "-D", dn, "-y", DIRECTORY_FILES + "bind",
                  "-b", dn, "-s", "base", "(objectClass=*)", "entryUUID"]
        if disabled:
            # A transport failure, missing attribute or generic exec failure
            # must not count as a refusal of the unchanged, valid password.
            self._exec(*search, expected=49)
            search = ["ldapsearch", "-LLL", "-x", "-H", self.uri, "-D", CONTROLLER, "-y", DIRECTORY_FILES + "phase",
                      "-b", dn, "-s", "base", "(employeeType=disabled)", "entryUUID"]
        ids = re.findall(rb"^entryUUID: ([0-9a-f-]{36})$", self._exec(*search), re.MULTILINE)
        require(len(ids) == 1 and uuid.UUID(ids[0].decode()).int != 0, "E2E_DIRECTORY_SUBJECT")
        return ids[0].decode()

    def _location(self):
        # A lost exec reply says nothing about commit. Use the existing phase
        # principal even when the subject cannot bind, never a name-only lookup.
        raw = self._exec("ldapsearch", "-LLL", "-x", "-H", self.uri, "-D", CONTROLLER,
                         "-y", DIRECTORY_FILES + "phase", "-b", "dc=example,dc=org", "-s", "one",
                         f"(entryUUID={self.subject})", "entryUUID", "employeeType")
        lines = sorted(line for line in raw.splitlines() if line)
        for user, disabled in (("alex", False), ("sam", False), ("sam", True)):
            expected = [f"dn: uid={user},dc=example,dc=org".encode(), f"entryUUID: {self.subject}".encode()]
            if disabled:
                expected.append(b"employeeType: disabled")
            if lines == sorted(expected):
                return user, disabled
        raise Refused("E2E_DIRECTORY_LOCATION")

    def _modify(self, user, changes, *, require_enabled=False):
        assertion = f"(entryUUID={self.subject})"
        if require_enabled:
            # The controller may only clear the marker at sam. Never move a
            # still-disabled subject beyond that ACL if re-enabling failed.
            assertion = f"(&{assertion}(!(employeeType=disabled)))"
        self._exec("ldapmodify", "-x", "-H", self.uri, "-D", CONTROLLER, "-y", DIRECTORY_FILES + "phase",
                   "-e", "!assert=" + assertion,
                   data=f"dn: uid={user},dc=example,dc=org\nchangetype: {changes}\n".encode())

    def _set_disabled(self, disabled):
        operation = "add" if disabled else "delete"
        self._modify("sam", f"modify\n{operation}: employeeType\nemployeeType: disabled\n-")

    def apply(self, phase):
        require(self.role == "openldap", "E2E_DIRECTORY_IMMUTABLE")
        if phase == "rename":
            self._modify("alex", "modrdn\nnewrdn: uid=sam\ndeleteoldrdn: 1")
        elif phase in ("disable", "enable"):
            self._set_disabled(phase == "disable")
        else:
            require(phase in ("outage", "restore"), "E2E_DIRECTORY_PHASE")
            # Withhold the backend, not the bridge. No cluster patches, Pod
            # replacement, process signals, or changes to network policy.
            self.offline = True
            self._exec("mkdir" if phase == "outage" else "rmdir", "/run/k6-offline")
            self.offline = phase == "outage"
        require(self._subject("sam", disabled=phase == "disable") == self.subject, "E2E_DIRECTORY_SUBJECT_CHANGED")
        self._endpoint(not self.offline)

    def restore(self):
        require(self.role == "openldap", "E2E_DIRECTORY_IMMUTABLE")
        errors = []

        def attempt(action, *args, **kwargs):
            try:
                return action(*args, **kwargs)
            except Exception as error:
                errors.append(error)
                return None

        if self.offline:
            attempt(self._exec, "/bin/sh", "-ec", "test ! -e /run/k6-offline || rmdir /run/k6-offline")
        location = attempt(self._location)
        if location == ("sam", True):
            attempt(self._set_disabled, False)
        if location and location[0] == "sam":
            attempt(self._modify, "sam", "modrdn\nnewrdn: uid=alex\ndeleteoldrdn: 1", require_enabled=True)
        original = attempt(self._subject, "alex")
        attempt(self._endpoint, True)
        if errors:
            raise Refused("E2E_DIRECTORY_RESTORE_UNPROVEN") from errors[0]
        require(original == self.subject, "E2E_DIRECTORY_SUBJECT_CHANGED")


@contextmanager
def directory_phases(campaign, verify_test_only, verify_membership, advance):
    """Single-use k6 rendezvous. No arbitrary commands, targets or browser privileges."""
    directory = _Directory(campaign)
    nova = _Directory(campaign, NOVA)
    require(nova.service_uid != directory.service_uid and nova.uid != directory.uid
            and nova.ip != directory.ip and nova.subject != directory.subject, "E2E_DIRECTORY_NOT_DISTINCT")
    def apply(phase):
        if phase == "administration":
            verify_test_only()
        elif phase == "membership":
            verify_membership()
        elif phase in ("managed", "resume"):
            advance(phase)
        else:
            directory.apply(phase)

    try:
        with operator_phases(DIRECTORY_PHASES, apply, "E2E_DIRECTORY_INCOMPLETE") as fixture:
            yield fixture
        nova._endpoint(True)
        require(nova._subject("alex") == nova.subject, "E2E_NOVA_SUBJECT_CHANGED")
    except BaseException as primary:
        try:
            directory.restore()
        except Exception as cleanup:
            raise primary from cleanup
        raise
    else:
        directory.restore()


@contextmanager
def operator_phases(phases, apply, incomplete):
    """Bound a fixed sequence of parent operations to opaque, one-use k6 tickets."""
    tickets = [secrets.token_urlsafe(32) for _ in phases]
    completed = 0
    failure = None

    class Rendezvous(BaseHTTPRequestHandler):
        def setup(self):
            self.request.settimeout(2)
            super().setup()

        def log_message(self, *_):
            pass

        def do_POST(self):
            nonlocal completed, failure
            if (failure or completed == len(tickets) or self.path != "/phase"
                    or self.headers.get_all("Host") != [f"127.0.0.1:{self.server.server_port}"]
                    or self.headers.get_all("Content-Type") != ["application/octet-stream"]
                    or self.headers.get_all("Content-Length") != ["43"]
                    or "Transfer-Encoding" in self.headers or "Origin" in self.headers
                    or not secrets.compare_digest(self.rfile.read(43), tickets[completed].encode())):
                self.send_error(403)
                return
            try:
                apply(phases[completed])
            except Exception as error:
                failure = error
                self.send_error(503)
                return
            completed += 1
            self.send_response(204)
            self.end_headers()

    with HTTPServer(("127.0.0.1", 0), Rendezvous) as server, ThreadPoolExecutor(max_workers=1) as worker:
        listener = worker.submit(server.serve_forever, 0.1)
        try:
            yield {"port": server.server_port, "tickets": tickets}
        finally:
            server.shutdown()
            listener.result()
    if failure is not None:
        raise failure
    require(completed == len(tickets), incomplete)


def create_dex(campaign, client_secret, callbacks, *, ad_seed=None):
    """Use a real OIDC provider with the selected, run-owned upstream."""
    require((campaign.state.get("shard") == "enterprise-ad") == (ad_seed is not None),
            "E2E_SAMBA_PROVIDER_SCOPE")
    crt, key = _leaf(campaign, "dex", "DNS:" + DEX_HOST)
    issuer = DEX_ORIGIN + "/dex"
    config = {
        "issuer": issuer, "storage": {"type": "memory"},
        "web": {"https": f"0.0.0.0:{DEX_PORT}", "tlsCert": "/etc/dex/tls.crt", "tlsKey": "/etc/dex/tls.key"},
        "frontend": {"dir": "/srv/dex/web"},
        "logger": {"level": "error"},
        "oauth2": {"grantTypes": ["authorization_code"], "responseTypes": ["code"],
                   "skipApprovalScreen": False,
                   "pkce": {"enforce": True, "codeChallengeMethodsSupported": ["S256"]}},
        "connectors": [{"type": "mockCallback", "id": "test", "name": "Test workforce"}],
        "staticClients": [{"id": "vega", "name": "Vega", "secret": client_secret, "redirectURIs": callbacks}],
    }
    negotiate = None
    if ad_seed is None:
        files = {"tls.crt": crt, "tls.key": key}
    else:
        negotiate = samba_lab.integrated_provider(config, ad_seed.pop("http_key"), ad_seed["person"], crt, key)
        files = {}
    files["config.json"] = json.dumps(config)
    _deploy(campaign, "dex", 1001, DEX_PORT, files, {key: "/etc/dex/" + key for key in files},
            ["/tmp"], {}, {"httpGet": {"scheme": "HTTPS", "port": DEX_PORT,
                                      "path": "/dex/.well-known/openid-configuration"}}, negotiate=negotiate)
    campaign.forward("dex", DEX_PORT, DEX_PORT)
    return issuer


def _identity_provider(campaign, bridge_origin, saml_origin, ca):
    crt, key = _leaf(campaign, "saml", "DNS:localhost")
    signing, signing_key = _leaf(campaign, "saml-signing")
    mounts = {"local.pem": "/etc/ssl/certs/local.pem", "ports.conf": "/etc/apache2/ports.conf",
              "idp.crt": "/var/simplesamlphp/cert/idp.crt", "idp.key": "/var/simplesamlphp/cert/idp.key"}
    secret_env = ("SSP_SECRET_SALT", "SSP_ADMIN_PASSWORD")
    files = {"local.pem": crt, "local.key": key, "idp.crt": signing, "idp.key": signing_key,
             "ports.conf": "Listen 443\n", **{key: secrets.token_hex(32) for key in secret_env}}
    for filename in ("authsources.php", "config-override.php", "saml20-idp-hosted.php", "saml20-sp-remote.php"):
        folder = "metadata" if filename.startswith("saml20-") else "config"
        mounts[filename] = f"/var/simplesamlphp/{folder}/{filename}"
        files[filename] = (FIXTURES / "saml_idp/resources" / filename).read_text(encoding="utf-8")
    env = {"WORK_TEST_BASE": saml_origin + BASE, "WORK_TEST_ORIGIN": bridge_origin,
           "WORK_ENTERPRISE_SP": LDAP_ORIGIN + "/work-connect/lyra",
           "SSP_ENABLE_IDP": "true", "APACHE_CERT_NAME": "local"}
    _deploy(campaign, "saml", 33, 443, files, mounts,
            ["/tmp", "/run/apache2", "/run/lock/apache2", "/var/log/apache2", "/var/cache/simplesamlphp",
             "/var/simplesamlphp/data", "/var/simplesamlphp/ticketcache"],
            env, {"tcpSocket": {"port": 443}}, secret_env=secret_env)
    campaign.forward("saml", SAML_PORT, 443)
    return _observe(ssl.create_default_context(cadata=ca), signing), signing


def create_peers(campaign, *, bridge_origin: str, saml_origin: str, password: str) -> dict:
    """Provision once under the campaign's exclusive cluster and private PKI lease."""
    # Browser cookies are host-scoped, not port-scoped. Do not alias the two.
    require(bridge_origin == "https://127.0.0.1:18446" and saml_origin == SAML_ORIGIN, "E2E_WORK_PEER_ORIGIN")
    require(re.fullmatch(r"[A-Za-z0-9_~-][A-Za-z0-9._~!@%+=-]{0,255}", password), "E2E_WORK_PEER_PASSWORD")
    pki = campaign.root / "private/pki"
    require(all(path.is_file() and not path.is_symlink() for path in (pki / "ca.crt", pki / "ca.key")),
            "E2E_WORK_PEER_CA")
    try:
        (pki / "peers").mkdir(mode=0o700)
    except FileExistsError:
        raise Refused("E2E_WORK_PEER_COLLISION") from None
    ca = (pki / "ca.crt").read_text(encoding="ascii")
    campaign.state["work_connect_peers"] = dict(IMAGES)
    campaign.r.save()
    endpoint = _directory(campaign, password, ca)
    metadata, signing = _identity_provider(campaign, bridge_origin, saml_origin, ca)
    return {"ldap_endpoint": endpoint, "ldap_ca": ca, "saml_metadata": metadata,
            "saml_certificate": signing, "saml_entity_id": ENTITY}
