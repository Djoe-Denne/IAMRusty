"""Disposable external protocol peers for the WorkConnect test relying party."""
from http.client import HTTPSConnection, HTTPException
import re
import secrets
import ssl
import time
from xml.etree import ElementTree as ET

from binaries import ROOT, Refused, require
from runtime import NS
from work_connect_bridge import LDAP_ROLE, ROLE as PILOT_ROLE


FIXTURES = ROOT / "services/WorkConnect/tests/fixtures"
# Same multi-architecture indexes as the native fixtures. Schedule only on Linux/amd64.
IMAGES = {
    "openldap": "osixia/openldap:2.6.15@sha256:b804ae8b3f3e50be7315916e929ad7b21897a2f7eb3a482096967f509c61d264",
    "saml": "cirrusid/simplesamlphp:v2.5.3.1.20261023T014150@sha256:ae33d1faa5ce1ca0171ffb30916261bdb90bc4e734154db254c9735de8696240",
}
ENTITY = "https://sso.example.org/idp"
SAML_PORT = 18447
SAML_ORIGIN = f"https://localhost:{SAML_PORT}"
BASE = "/simplesaml/"
MAX_METADATA = 128 * 1024
ATTEMPTS = 15
XML_NS = {"md": "urn:oasis:names:tc:SAML:2.0:metadata", "ds": "http://www.w3.org/2000/09/xmldsig#"}


def _leaf(campaign, name, sans=None):
    pki = campaign.root / "private/pki"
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
                               "-CA", str(pki / "ca.crt"), "-CAkey", str(pki / "ca.key"),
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


def _deploy(campaign, role, uid, port, files, mounts, writable, env, readiness, *, secret_env=()):
    name = campaign.state["name"] + "-" + role
    labels = _labels(campaign, role)
    campaign.secret(name, files)
    ingress = []
    if role == "openldap":
        clients = [{"podSelector": {"matchLabels": _labels(campaign, bridge)}}
                   for bridge in (PILOT_ROLE, LDAP_ROLE)]
        ingress.append({"from": clients,
                        "ports": [{"protocol": "TCP", "port": port}]})
        campaign.create({"apiVersion": "v1", "kind": "Service", "metadata": {"name": name},
                         "spec": {"selector": labels, "ports": [{"name": "ldaps", "port": port}]}})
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
    container = {
        "name": role, "image": IMAGES[role], "imagePullPolicy": "IfNotPresent",
        "ports": [{"containerPort": port}], "env": environment, "volumeMounts": bindings,
        "readinessProbe": {**readiness, "periodSeconds": 3, "timeoutSeconds": 3},
        "resources": {"requests": {"cpu": "50m", "memory": "96Mi"}, "limits": {"cpu": "1", "memory": "512Mi"}},
        "securityContext": {"allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True,
                            "capabilities": capabilities},
    }
    if role == "openldap":
        # Keep osixia's entrypoint: startup copies the built-ins and overlays
        # into these UID-owned directories before bootstrap reads them.
        container["args"] = ["--pre-startup-cmd",
                             f"mkdir -p {env['OPENLDAP_MODULES_DIR']} {env['OPENLDAP_SCHEMAS_DIR']}"]
    else:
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
    campaign.create({"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": name},
                     "spec": {"replicas": 1, "selector": {"matchLabels": labels},
                              "template": {"metadata": {"labels": labels}, "spec": pod}}})
    campaign.rollout(name)


def _directory(campaign, password, ca):
    name = campaign.state["name"] + "-openldap"
    host = f"{name}.{NS}.svc.cluster.local"
    crt, key = _leaf(campaign, "openldap", f"DNS:{host},DNS:{name}")
    ldif = (FIXTURES / "openldap/resources/user.ldif").read_text(encoding="utf-8")
    require(ldif.count("{{password}}") == 1, "E2E_WORK_LDIF_TEMPLATE")
    files = {"tls.crt": crt, "tls.key": key, "ca.crt": ca, "bind": password,
             "66-self.ldif": "olcAccess: to attrs=entryUUID by self read by * break\n",
             "90-user.ldif": ldif.replace("{{password}}", password)}
    certs = "/container/services/openldap/assets/certs/"
    bootstrap = "/container/services/openldap-bootstrap/assets/ldif/"
    mounts = {"tls.crt": certs + "tls.crt", "tls.key": certs + "tls.key", "ca.crt": certs + "ca.crt",
              "66-self.ldif": bootstrap + "config/custom/66-self.ldif",
              "90-user.ldif": bootstrap + "data/custom/90-user.ldif", "bind": certs + "bind"}
    # Supplied, locked root hashes avoid the image's random password log.
    env = {"OPENLDAP_BOOTSTRAP_SUFFIX": "dc=example,dc=org", "OPENLDAP_BOOTSTRAP_ORGANIZATION": "WorkConnect test",
           "OPENLDAP_MODULES_DIR": "/run/ldap-modules", "OPENLDAP_SCHEMAS_DIR": "/run/ldap-schemas",
           "OPENLDAP_BOOTSTRAP_TLS": "true", "OPENLDAP_URLS": "ldaps://:6360",
           "OPENLDAP_BOOTSTRAP_CONFIG_ROOT_PASSWORD_HASHED": "{CRYPT}!",
           "OPENLDAP_BOOTSTRAP_DATA_ROOT_PASSWORD_HASHED": "{CRYPT}!",
           "LDAPTLS_CACERT": certs + "ca.crt", "LDAPTLS_REQCERT": "demand", "LDAPURI": f"ldaps://{name}:6360"}
    # The short name resolves via the Pod's own hostname before Service readiness.
    probe = ('ldapsearch -LLL -x -H "$LDAPURI" -D uid=alex,dc=example,dc=org '
             '-y /container/services/openldap/assets/certs/bind -b uid=alex,dc=example,dc=org '
             "-s base '(objectClass=*)' entryUUID | grep -Eq '^entryUUID: [0-9a-fA-F-]{36}$'")
    _deploy(campaign, "openldap", 911, 6360, files, mounts,
            ["/run", "/tmp", "/etc/openldap/slapd.d", "/var/lib/openldap/openldap-data", "/var/lib/openldap/run"],
            env, {"exec": {"command": ["/bin/sh", "-ec", probe]}})
    return "ldaps://" + host + ":6360"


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
