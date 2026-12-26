"""Disposable sealed exports, independent SCIM ingress and private directory controller."""
from base64 import urlsafe_b64encode
from contextlib import contextmanager
from hashlib import sha256
import json
import re
import secrets
import uuid

from binaries import RECOVERY_ROLE, require, strict_json
from recovery_mesh import container, secret_volume
from runtime import NS
from work_connect_bridge import BINARY, MOUNT, _writer
from work_connect_peers import DIRECTORY_FILES, IMAGES, NOVA, _Directory, _DirectoryEndpoint, _deploy, _labels, _leaf

SCIM_PORT = 18450
SUFFIX = "dc=example,dc=org"
READER = f"cn=reader,{SUFFIX}"
STAGES = ("sealed-first", "sealed-next")


def _uuid(value):
    require(type(value) is str and re.fullmatch(r"[a-f0-9-]{36}", value)
            and str(uuid.UUID(value)) == value and uuid.UUID(value).int != 0, "E2E_DIRECTORY_ID")
    return value


def _digest(text):
    return urlsafe_b64encode(sha256(text.encode("utf-8")).digest()).decode("ascii").rstrip("=")


def _binding(organization, kind):
    return {"scope": {"organization": _uuid(organization), "population": str(uuid.uuid4()),
                      "source": str(uuid.uuid4())},
            "kind": kind, "fingerprint": list(secrets.token_bytes(32)), "epoch": 1, "config": 1, "enabled": True}


def _manifest(binding, run, person, group, position):
    """Independent producer over the exact offline LDIF below, without a reader bind."""
    scope = binding["scope"]
    require(binding["kind"] == "Ldap" and position in (1, 2), "E2E_DIRECTORY_EXPORT")
    prefix = b"".join(uuid.UUID(_uuid(scope[name])).bytes for name in ("organization", "population", "source"))

    def key(identity):
        return prefix + b"\x01" + uuid.UUID(_uuid(identity)).bytes

    def number(n):
        return n.to_bytes(8, "big")

    def label(text):
        return number(len(text)) + text

    # Version 1 has one entry of each kind; there is no ordering ambiguity.
    h = sha256(b"work-connect/provisioning/v1\x05" + prefix + b"\x01" + bytes(binding["fingerprint"]))
    h.update(number(binding["epoch"]) + number(binding["config"]) + number(position))
    h.update(number(1) + key(person) + label(b"Alex" if position == 1 else b"Alex Renamed"))
    h.update(b"\x02" if position == 1 else b"\x01")
    h.update(number(1) + key(group) + label(b"Research"))
    h.update(number(1) + key(group) + key(person))
    return dict(binding=binding, export_id=_uuid(run), position=position, projection=list(h.digest()))


def _sealed(campaign, binding, person, group, position):
    role = STAGES[position - 1]
    name = campaign.state["name"] + "-" + role
    host = f"{name}.{NS}.svc.cluster.local"
    crt, key = _leaf(campaign, role, f"DNS:{host},DNS:{name}")
    marker = str(uuid.uuid4())
    password = secrets.token_urlsafe(32)
    ca = (campaign.root / "private/pki/ca.crt").read_bytes()
    person = _uuid(person)
    group = _uuid(group)
    ldap_name = "Alex" if position == 1 else "Alex Renamed"
    status = "active" if position == 1 else "inactive"
    payload = f"""dn: {READER}
objectClass: organizationalRole
objectClass: simpleSecurityObject
cn: reader
userPassword: {password}

dn: uid=person,{SUFFIX}
objectClass: inetOrgPerson
uid: person
cn: {ldap_name}
sn: Fixture
employeeType: {status}
entryUUID: {person}

dn: cn=Research,{SUFFIX}
objectClass: groupOfNames
cn: Research
entryUUID: {group}
member: uid=person,{SUFFIX}
"""
    files = {"tls.crt": crt, "tls.key": key, "ca.crt": ca, "reader": password,
             "61-reader.ldif": "olcAccess: to attrs=entry,objectClass,entryDN,entryUUID,cn,employeeType,description,member "
                               f'by dn.exact="{READER}" read by * break\n',
             "68-seal.ldif": "olcReadonly: TRUE\n", "09-export.ldif": f"description: {marker}\n",
             "90-export.ldif": payload}
    mounts = {item: DIRECTORY_FILES + item for item in ("tls.crt", "tls.key", "ca.crt", "reader")}
    for path in ("61-reader.ldif", "68-seal.ldif", "09-export.ldif", "90-export.ldif"):
        purpose = "config" if path.startswith("6") else "data"
        mounts[path] = f"/container/services/openldap-bootstrap/assets/ldif/{purpose}/custom/{path}"
    env = {"OPENLDAP_BOOTSTRAP_SUFFIX": SUFFIX, "OPENLDAP_BOOTSTRAP_ORGANIZATION": "Sealed export",
           "OPENLDAP_MODULES_DIR": "/run/ldap-modules", "OPENLDAP_SCHEMAS_DIR": "/run/ldap-schemas",
           "OPENLDAP_BOOTSTRAP_TLS": "true", "OPENLDAP_URLS": "ldaps://:6360",
           "OPENLDAP_BOOTSTRAP_CONFIG_ROOT_PASSWORD_HASHED": "{CRYPT}!",
           "OPENLDAP_BOOTSTRAP_DATA_ROOT_PASSWORD_HASHED": "{CRYPT}!",
           "LDAPTLS_CACERT": DIRECTORY_FILES + "ca.crt", "LDAPTLS_REQCERT": "demand", "LDAPURI": f"ldaps://{name}:6360"}
    probe = ('test ! -e /run/k6-offline; '
             f'ldapsearch -LLL -x -H "$LDAPURI" -D {READER} -y {DIRECTORY_FILES}reader '
             f"-b {SUFFIX} -s base '(objectClass=*)' description | grep -Fx 'description: {marker}'")
    _deploy(campaign, role, 911, 6360, files, mounts,
            ["/run", "/tmp", "/etc/openldap/slapd.d", "/var/lib/openldap/openldap-data", "/var/lib/openldap/run"],
             env, {"exec": {"command": ["/bin/sh", "-ec", probe]}, "failureThreshold": 1})
    campaign.state["work_connect_peers"][role] = IMAGES["openldap"]
    campaign.r.save()
    return {"endpoint": "ldaps://" + host + ":6360", "password": password,
            "manifest": _manifest(binding, marker, person, group, position)}


def _source(binding):
    return "".join(f'{name} = "{_uuid(value)}"\n' for name, value in binding["scope"].items()) + \
        f'fingerprint = {binding["fingerprint"]}\n'


def _login(section, slot):
    return f'[{section}.login]\nconnection = "{_uuid(slot["connection"])}"\nissuer = {json.dumps(slot["issuer"])}\n'


class DirectoryLab:
    """Keep operator material in memory and private mounts. Never write secrets to run state."""

    def __init__(self, campaign, tenants, slots, *, ad_seed=None):
        self.campaign = campaign
        self.material = campaign.directory_material
        self.root = campaign.root / "private/pki"
        self.run = campaign.state["run_id"]
        require(re.fullmatch(r"[a-f0-9]{32}", self.run) and campaign.state["name"] == "k6-" + self.run
                and campaign.state["values"]["database"] == "k6_" + self.run
                and len(set(tenants)) == len(tenants) == 3, "E2E_MANAGED_SCOPE")
        self.db = "k6_" + self.run + "_directory"
        self.writer = _writer(campaign, self.db)
        self.slots = slots
        if ad_seed is not None:
            from ad_lab import exports
            self.bindings = [_binding(tenants[0], "Ad")]
            self.generations = exports(campaign, self.bindings[0], ad_seed)
            self._deploy("directory", self._files("directory"))
            return
        self.bindings = [_binding(tenant, kind) for tenant, kind in zip(tenants, ("Scim", "Scim", "Ldap"), strict=True)]
        self.tokens = [secrets.token_urlsafe(32) for _ in range(2)]
        self.person = _Directory(campaign, NOVA).subject
        group = str(uuid.uuid4())
        self.generations = [_sealed(campaign, self.bindings[2], self.person, group, i) for i in (1, 2)]
        self._deploy("directory", self._files("directory"))
        self._deploy("scim", self._files("scim"))
        campaign.forward("scim", SCIM_PORT, 8443)

    def inputs(self):
        return {"sources": [{"binding_id": b["scope"]["population"], "profile_id": b["scope"]["source"]}
                            for b in self.bindings], "scim": self.tokens}

    def _files(self, role, correlated_id=None, *, next_export=False):
        require(role in ("directory", "scim"), "E2E_MANAGED_ROLE")
        control = role == "directory"
        origin = f"https://{self.material.directory}:8443" if control else f"https://127.0.0.1:{SCIM_PORT}"
        files = {"writer-url": self.writer, "ca.crt": (self.root / "ca.crt").read_bytes(),
                 "tls.crt": (self.root / (role + ".crt")).read_bytes(),
                 "tls.key": (self.root / (role + ".key")).read_bytes()}
        text = f"""origin = "{origin}"
connections = []
database_url_file = "{MOUNT}/writer-url"
[server]
host = "0.0.0.0"
port = 0
tls_enabled = true
tls_port = 8443
tls_cert_path = "{MOUNT}/tls.crt"
tls_key_path = "{MOUNT}/tls.key"
"""
        if control:
            files["control-token"] = self.material.control
            text += f"""tls_client_ca_path = "{MOUNT}/ca.crt"
tls_require_client_cert = true
[directory_peer]
client_leaf_sha256 = {list(self.material.pin("hive-provisioning"))}
token_file = "{MOUNT}/control-token"
"""
        for i, binding in enumerate(self.bindings[:-1]):
            # Only the private SCIM ingress receives the provisioner's actual
            # credential. The controller's distinct credentials never leave its mount.
            files[f"push-{i}"] = secrets.token_urlsafe(32) if control else self.tokens[i]
            text += "[[scim]]\n" + _source(binding)
            text += f'epoch = 1\nconfig_revision = 1\ntoken_file = "{MOUNT}/push-{i}"\n'
            if control and i == 0:
                text += _login("scim", self.slots["second"])
                if correlated_id:
                    scope = binding["scope"]["organization"]
                    issuer = self.slots["second"]["issuer"]
                    subject = _digest(_digest(f"{scope}:{_digest(issuer)}:{self.person}"))
                    text += (f'[[scim.login.correlations]]\nkey = "{_uuid(correlated_id)}"\n'
                             f'subject_digest = "{subject}"\n')
        if control:
            export = self.generations[int(next_export or correlated_id is not None)]
            files["manifest.json"] = json.dumps(export["manifest"])
            files["reader"] = export["password"]
            is_ad = self.bindings[-1]["kind"] == "Ad"
            text += "[[directory_exports]]\n" + _source(self.bindings[-1])
            text += f"""active_directory = {json.dumps(is_ad)}
endpoint = "{export['endpoint']}"
suffix = "{export.get('suffix', SUFFIX)}"
reader_dn = "{export.get('reader_dn', READER)}"
password_file = "{MOUNT}/reader"
ca_file = "{MOUNT}/ca.crt"
manifest_file = "{MOUNT}/manifest.json"
"""
            text += _login("directory_exports", self.slots if is_ad else self.slots["archive"])
        files["work-connect.toml"] = text
        return files

    def _deploy(self, role, files):
        parent = self.campaign
        name = parent.state["name"] + "-" + role
        labels = _labels(parent, role)
        image = parent.state["images"]["roles"][RECOVERY_ROLE]
        require(image["abi"]["resolution"] == "PASS" and BINARY in image["abi"]["paths"], "E2E_MANAGED_IMAGE")
        main = container(role, image["tag"], [BINARY],
                         [{"name": "RUN_ENV", "value": "k6"},
                          {"name": "WORK_CONNECT_CONFIG", "value": MOUNT + "/work-connect.toml"}],
                         [{"name": "config", "mountPath": MOUNT, "readOnly": True}])
        main["securityContext"]["readOnlyRootFilesystem"] = True
        main["ports"] = [{"name": "https", "containerPort": 8443}]
        main["readinessProbe"] = {"tcpSocket": {"port": "https"}, "periodSeconds": 2, "timeoutSeconds": 2}
        parent.secret(name, files)
        ingress = []
        if role == "directory":
            parent.create({"apiVersion": "v1", "kind": "Service", "metadata": {"name": name},
                           "spec": {"selector": labels, "ports": [{"name": "https", "port": 8443}]}})
            ingress.append({"from": [{"podSelector": {"matchLabels": _labels(parent, "mesh-hive")}}],
                            "ports": [{"protocol": "TCP", "port": 8443}]})
        parent.create({"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": {"name": name},
                       "spec": {"podSelector": {"matchLabels": labels}, "policyTypes": ["Ingress"], "ingress": ingress}})
        parent.create({"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": name},
                       "spec": {"replicas": 1, "strategy": {"type": "Recreate"}, "selector": {"matchLabels": labels},
                                "template": {"metadata": {"labels": labels | {"aiforall.dev/kind-minimal": "true"}},
                                             "spec": {"automountServiceAccountToken": False, "securityContext": {
                                                 "runAsNonRoot": True, "runAsUser": 1000, "runAsGroup": 1000,
                                                 "fsGroup": 1000, "seccompProfile": {"type": "RuntimeDefault"}},
                                                 "containers": [main],
                                                 "volumes": [secret_volume("config", name, sorted(files))]}}}})
        parent.rollout(name)

    def advance(self):
        """Publish the next sealed view and the independently trusted Nova correlation."""
        campaign = self.campaign
        org = self.bindings[0]["scope"]["organization"]
        archive = self.bindings[2]["scope"]["organization"]
        result = campaign.sql(
            "SELECT scim_id FROM work_connect_resources WHERE is_person AND NOT confirmed AND block IS NULL "
            f"AND organization_id='{org}'", self.db, record_stage=False)
        require(campaign.sql(
            "SELECT count(*) FROM work_connect_resources WHERE is_person AND confirmed AND block IS NULL "
            f"AND organization_id='{archive}'", self.db, record_stage=False) == "1", "E2E_MANAGED_UNCONFIRMED")
        require(_Directory(campaign, NOVA).subject == self.person, "E2E_MANAGED_SUBJECT")
        self.replace_export(self._files("directory", _uuid(result)))

    def replace_export(self, files):
        campaign = self.campaign
        name = campaign.state["name"] + "-directory"
        deployment = campaign.receipt("Deployment", name)
        campaign.receipt("Secret", name)
        next_name = name + "-next"
        campaign.secret(next_name, files)
        volume = "/spec/template/spec/volumes/0"
        change = [{"op": "test", "path": "/metadata/uid", "value": deployment["uid"]},
                  {"op": "test", "path": volume + "/name", "value": "config"},
                  {"op": "test", "path": volume + "/secret/secretName", "value": name},
                  {"op": "replace", "path": volume + "/secret/secretName", "value": next_name}]
        campaign.r.k(["patch", "deployment", name, "--type=json", "-p", json.dumps(change), "-o", "name"])
        campaign.rollout(name)
        require(campaign.pod("directory")["spec"]["volumes"][0]["secret"]["secretName"] == next_name,
                "E2E_MANAGED_GENERATION")

    @contextmanager
    def withhold_next(self):
        """Only change readiness on the owned second export. Its directory stays read-only."""
        export = _uuid(self.generations[1]["manifest"]["export_id"])
        org = _uuid(self.bindings[2]["scope"]["organization"])
        peer = _DirectoryEndpoint(self.campaign, STAGES[1])
        try:
            peer._exec("mkdir", "/run/k6-offline")
            peer._endpoint(False)
            yield
            observed = self.campaign.sql(
                "SELECT count(*) FROM work_connect_openldap_runs "
                f"WHERE organization_id='{org}' AND run='{export}' AND attempt IS NULL "
                "AND lease_until IS NULL AND outcome::jsonb->>'Incomplete'='Interrupted'",
                self.db, record_stage=False)
            require(observed == "1", "E2E_DIRECTORY_INTERRUPTION")
        finally:
            # The acknowledgement of mkdir may have been lost. The exec and
            # the EndpointSlice observation both require the original Pod UID.
            peer._exec("/bin/sh", "-ec", "test ! -e /run/k6-offline || rmdir /run/k6-offline")
            peer._endpoint(True)

    def effects(self):
        return strict_json(self.campaign.sql("""SELECT json_build_object(
            'managed_sources',(SELECT count(*) FROM work_connect_enrollments),
            'confirmed_targets',(SELECT count(*) FROM work_connect_resources WHERE is_person AND confirmed),
            'sealed_publications',(SELECT count(*) FROM work_connect_openldap_runs),
            'withdrawals',(SELECT count(*) FROM work_connect_resources WHERE block IS NOT NULL),
            'recoveries',(SELECT count(*) FROM work_connect_controls WHERE action='recover'),
            'admin_permits',(SELECT count(*) FROM work_connect_admin_permits WHERE review_id IS NOT NULL),
            'scim_changes',(SELECT count(*) FROM work_connect_scim_requests))""", self.db))
