"""Offline provisioning and loopback rendezvous checks. No cluster or external peer."""
import base64
from collections import Counter
from http.client import HTTPConnection
import json
from pathlib import Path
import secrets
import shutil
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
import work_connect_peers as peers
from binaries import Refused


BRIDGE = "https://127.0.0.1:18446"
IDP = "https://localhost:18447"
ENTITY = "https://sso.example.org/idp"


def metadata(certificate):
    # Structural stand-in only. WorkConnect owns cryptographic XMLDSig validation.
    cert = "".join(certificate.splitlines()[1:-1])
    key = f"<ds:KeyInfo><ds:X509Data><ds:X509Certificate>{cert}</ds:X509Certificate></ds:X509Data></ds:KeyInfo>"
    return f"""<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata"
        xmlns:ds="http://www.w3.org/2000/09/xmldsig#" entityID="{ENTITY}" ID="_run">
      <ds:Signature><ds:SignedInfo><ds:Reference URI="#_run">
        <ds:DigestValue>YWJj</ds:DigestValue></ds:Reference></ds:SignedInfo>
        <ds:SignatureValue>YWJj</ds:SignatureValue>{key}</ds:Signature>
      <md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
        <md:KeyDescriptor use="signing">{key}</md:KeyDescriptor>
        <md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect"
          Location="{IDP}/simplesaml/module.php/saml/idp/singleSignOnService"/>
      </md:IDPSSODescriptor></md:EntityDescriptor>""".encode()


class ObservationTests(unittest.TestCase):
    def test_digest_pins_match_the_native_fixture_images(self):
        for role, fixture in (("saml", "saml_idp"), ("openldap", "openldap")):
            source = (peers.FIXTURES / fixture / "testcontainer.rs").read_text(encoding="utf-8")
            repository, pin = peers.IMAGES[role].split(":", 1)
            self.assertIn(f'"{repository}"', source)
            self.assertIn(f'"{pin}"', source)

    def test_metadata_must_match_this_peer_and_signing_certificate(self):
        cert = ssl.DER_cert_to_PEM_cert(b"fixture signing certificate")
        raw = metadata(cert)
        self.assertEqual(peers._metadata(raw, IDP, cert), raw.decode())
        for invalid in (
            raw.replace(ENTITY.encode(), b"https://other.invalid"),
            raw.replace(IDP.encode(), b"https://127.0.0.1:18447"),
            raw.replace(b"ds:Signature>", b"ds:Other>"),
            raw.replace(b"#_run", b"#other"),
            raw.replace(b"YWJj", b""),
            raw.replace(b"IDPSSODescriptor", b"SPSSODescriptor"),
            metadata(ssl.DER_cert_to_PEM_cert(b"old run")),
            b"<!DOCTYPE md:EntityDescriptor>" + raw,
            b"<malformed",
            b"x" * (peers.MAX_METADATA + 1),
        ):
            with self.assertRaises(Refused):
                peers._metadata(invalid, IDP, cert)

    def test_no_remote_or_ambiguous_origins_and_no_multiline_ldif(self):
        campaign = Mock()
        for bridge, idp, password in (
            (IDP, IDP, "test"), ("http://127.0.0.1:18446", IDP, "test"),
            ("https://localhost:18446", IDP, "test"), (BRIDGE, "https://127.0.0.1:18447", "test"),
            (BRIDGE, "https://localhost:18448", "test"), (BRIDGE, IDP + "/path", "test"),
            (BRIDGE, "https://localhost:65536", "test"), (BRIDGE, "https://else.invalid:443", "test"),
            (BRIDGE, IDP, ""), (BRIDGE, IDP, "a\nuid: other"),
        ):
            with self.assertRaises(Refused):
                peers.create_peers(campaign, bridge_origin=bridge, saml_origin=idp, password=password)
        self.assertFalse(campaign.mock_calls)

    @patch.object(peers.time, "sleep")
    @patch.object(peers, "HTTPSConnection")
    def test_observer_never_follows_redirects_or_retries_untrusted_tls(self, connection, sleep):
        context = ssl.create_default_context()
        client = connection.return_value
        client.getresponse.return_value.status = 302
        with self.assertRaises(Refused):
            peers._observe(context, "")
        client.request.side_effect = ssl.SSLCertVerificationError()
        with self.assertRaises(Refused):
            peers._observe(context, "")
        self.assertEqual(connection.call_count, 2)
        self.assertEqual(client.close.call_count, 2)
        sleep.assert_not_called()

    @patch.object(peers.time, "sleep")
    @patch.object(peers, "HTTPSConnection")
    def test_transient_unavailability_then_ready(self, connection, sleep):
        cert = ssl.DER_cert_to_PEM_cert(b"fixture signing certificate")
        response = Mock(status=200)
        response.read.return_value = metadata(cert)
        connection.return_value.getresponse.side_effect = [Mock(status=503), response]
        self.assertEqual(peers._observe(ssl.create_default_context(), cert), metadata(cert).decode())
        sleep.assert_called_once()
        self.assertEqual(connection.return_value.close.call_count, 2)

    @patch.object(peers.time, "sleep")
    @patch.object(peers, "HTTPSConnection")
    def test_connection_refused_has_a_finite_budget(self, connection, sleep):
        connection.return_value.request.side_effect = ConnectionRefusedError()
        with self.assertRaisesRegex(Refused, "TIMEOUT"):
            peers._observe(ssl.create_default_context(), "")
        self.assertEqual(connection.call_count, peers.ATTEMPTS)
        self.assertEqual(connection.return_value.close.call_count, peers.ATTEMPTS)


class DirectoryPhaseTests(unittest.TestCase):
    def observe(self, directory):
        primary = Mock()
        nova = Mock()
        nova._subject.return_value = nova.subject
        directory.side_effect = [primary, nova]
        return primary

    def post(self, fixture, index, **headers):
        client = HTTPConnection("127.0.0.1", fixture["port"], timeout=3)
        try:
            client.request("POST", "/phase", fixture["tickets"][index],
                           {"Content-Type": "application/octet-stream", **headers})
            response = client.getresponse()
            response.read()
            return response.status
        finally:
            client.close()

    @patch.object(peers, "_Directory")
    def test_only_ordered_one_use_tickets_can_advance_the_peer(self, directory):
        self.observe(directory)
        checked, verified, advanced = Mock(), Mock(), Mock()
        with peers.directory_phases(None, checked, verified, advanced) as fixture:
            self.assertEqual(self.post(fixture, 1), 403)
            self.assertEqual(self.post(fixture, 0, Origin="https://example.invalid"), 403)
            for index in range(len(peers.DIRECTORY_PHASES)):
                self.assertEqual(self.post(fixture, index), 204)
                self.assertEqual(self.post(fixture, index), 403)
        checked.assert_called_once_with()
        verified.assert_called_once_with()
        self.assertEqual([item.args for item in advanced.call_args_list], [("managed",), ("resume",)])

    @patch.object(peers, "_Directory")
    def test_outage_without_verified_restoration_is_not_complete(self, directory):
        self.observe(directory)
        with self.assertRaisesRegex(Refused, "DIRECTORY_INCOMPLETE"):
            with peers.directory_phases(None, Mock(), Mock(), Mock()) as fixture:
                for index in range(len(peers.DIRECTORY_PHASES) - 1):
                    self.assertEqual(self.post(fixture, index), 204)

    @patch.object(peers, "_Directory")
    def test_failed_phase_cannot_be_retried_into_a_pass(self, directory):
        primary = self.observe(directory)
        primary.apply.side_effect = [Refused("E2E_DIRECTORY_SUBJECT_CHANGED"), None]
        primary.restore.side_effect = Refused("E2E_DIRECTORY_RESTORE_UNPROVEN")
        with self.assertRaisesRegex(Refused, "SUBJECT_CHANGED") as raised:
            with peers.directory_phases(None, Mock(), Mock(), Mock()) as fixture:
                self.assertEqual(self.post(fixture, 0), 204)
                self.assertEqual(self.post(fixture, 1), 204)
                self.assertEqual(self.post(fixture, 2), 503)
                self.assertEqual(self.post(fixture, 2), 403)
        self.assertEqual(str(raised.exception.__cause__), "E2E_DIRECTORY_RESTORE_UNPROVEN")

    @patch.object(peers._Directory, "_endpoint")
    def test_committed_rename_or_disable_with_lost_reply_is_reconciled(self, _endpoint):
        original = "uid=alex,dc=example,dc=org"
        renamed = "uid=sam,dc=example,dc=org"
        subject = "00000000-0000-4000-8000-000000000001"

        for lost in ("rename", "disable", "disable-and-inverse"):
            with self.subTest(lost=lost):
                dn, disabled = original, False

                def ldap(command, *args, data=None, **_):
                    nonlocal dn, disabled
                    if command == "ldapsearch":
                        reader = args[args.index("-D") + 1]
                        if reader != peers.CONTROLLER and (reader != dn or disabled):
                            raise Refused("BIND_DENIED")
                        marker = "employeeType: disabled\n" if disabled else ""
                        return f"dn: {dn}\nentryUUID: {subject}\n{marker}".encode()
                    if command != "ldapmodify" or not data.startswith(f"dn: {dn}\n".encode()):
                        raise Refused("WRONG_TARGET")
                    if b"newrdn: uid=sam" in data:
                        dn = renamed
                        if lost == "rename":
                            raise Refused("LOST_REPLY")
                    elif b"add: employeeType" in data:
                        disabled = True
                        raise Refused("LOST_REPLY")
                    elif b"delete: employeeType" in data:
                        disabled = False
                        if lost == "disable-and-inverse":
                            raise Refused("LOST_INVERSE_REPLY")
                    elif b"newrdn: uid=alex" in data and not disabled:
                        dn = original
                    else:
                        raise Refused("INVALID_CHANGE")

                with patch.object(peers._Directory, "_exec", side_effect=ldap):
                    directory = peers._Directory(MagicMock(state={"name": "case"}))
                    with self.assertRaisesRegex(Refused, "LOST_REPLY"):
                        directory.apply("rename")
                        directory.apply("disable")
                    if lost == "disable-and-inverse":
                        with self.assertRaisesRegex(Refused, "RESTORE_UNPROVEN"):
                            directory.restore()
                    else:
                        directory.restore()
                    self.assertEqual((dn, disabled), (original, False))

    @patch.object(peers._Directory, "_endpoint")
    def test_cleanup_refuses_an_unrelated_renamed_identity_even_if_alex_binds(self, _endpoint):
        original = b"entryUUID: 00000000-0000-4000-8000-000000000001\n"
        foreign = b"dn: uid=sam,dc=example,dc=org\nentryUUID: 00000000-0000-4000-8000-000000000002\n"
        changed = False

        def read_only(command, *args, **_):
            nonlocal changed
            if command != "ldapsearch":
                changed = True
            return foreign if peers.CONTROLLER in args else original

        with patch.object(peers._Directory, "_exec", side_effect=read_only):
            directory = peers._Directory(MagicMock(state={"name": "case"}))
            with self.assertRaisesRegex(Refused, "RESTORE_UNPROVEN") as raised:
                directory.restore()
            self.assertEqual(str(raised.exception.__cause__), "E2E_DIRECTORY_LOCATION")
            self.assertFalse(changed)

    @patch.object(peers, "_Directory")
    def test_equal_uuid_across_distinct_backends_is_not_the_requested_fixture(self, directory):
        directory.side_effect = [Mock(subject="same"), Mock(subject="same")]
        with self.assertRaisesRegex(Refused, "DIRECTORY_NOT_DISTINCT"):
            with peers.directory_phases(None, Mock(), Mock(), Mock()):
                self.fail("admitted an ambiguous directory fixture")

    def test_same_name_replacement_backend_is_not_the_owned_directory(self):
        campaign = Mock(state={"name": "case", "run_id": "a" * 32})
        campaign.receipt.return_value = {"uid": "service"}
        campaign.pod.return_value = {"metadata": {"name": "peer", "uid": "owned"}, "status": {"podIP": "10.0.0.1"}}
        service = {"metadata": {"uid": "service"}, "spec": {"selector": {
            "aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": "openldap"}}}
        slices = {"items": [{"metadata": {"ownerReferences": [{"kind": "Service", "uid": "service"}]},
                             "ports": [{"port": 6360}], "endpoints": [{
                                 "targetRef": {"uid": "other", "name": "peer"},
                                 "conditions": {"ready": True}, "addresses": ["10.0.0.1"]}]}]}
        campaign.r.k.side_effect = [json.dumps(service).encode(), json.dumps(slices).encode()]
        with self.assertRaisesRegex(Refused, "DIRECTORY_BACKEND"):
            with peers.directory_phases(campaign, Mock(), Mock(), Mock()):
                self.fail("admitted a replacement")


@unittest.skipUnless(shutil.which("openssl"), "requires the hosted OpenSSL CLI")
class PeerMaterialTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.campaign = Mock(root=Path(directory.name))
        run = secrets.token_hex(16)
        self.campaign.state = {"run_id": run, "name": "k6-" + run}
        self.campaign.r.cli.side_effect = self.cli
        self.pki = self.campaign.root / "private/pki"
        self.pki.mkdir(parents=True)
        self.cli("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-noenc", "-days", "1",
                             "-subj", "/CN=offline", "-addext", "basicConstraints=critical,CA:TRUE",
                             "-keyout", str(self.pki / "ca.key"), "-out", str(self.pki / "ca.crt")])

    def cli(self, name, args):
        self.assertEqual(name, "openssl")
        return subprocess.run([name, *args], check=True, capture_output=True, timeout=30).stdout

    def assert_read_only_startup(self, role, spec):
        uid = 33 if role == "saml" else 911
        self.assertEqual(spec["securityContext"], {
            "runAsNonRoot": True, "runAsUser": uid, "runAsGroup": uid, "fsGroup": uid,
            "seccompProfile": {"type": "RuntimeDefault"},
        })
        self.assertNotIn("initContainers", spec)
        container, = spec["containers"]
        capabilities = {"drop": ["ALL"]}
        if role == "saml":
            capabilities["add"] = ["NET_BIND_SERVICE"]
        self.assertEqual(container["securityContext"], {
            "allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True, "capabilities": capabilities,
        })
        volumes = {volume["name"]: volume for volume in spec["volumes"]}
        scratch = set()
        projected = {}
        for mount in container["volumeMounts"]:
            volume = volumes[mount["name"]]
            if "emptyDir" in volume:
                self.assertFalse(mount.get("readOnly"))
                self.assertEqual(volume["emptyDir"], {"sizeLimit": "128Mi"})
                scratch.add(mount["mountPath"])
            else:
                self.assertTrue(mount["readOnly"])
                self.assertEqual(volume["secret"]["defaultMode"], 0o440)
                projected[mount["mountPath"]] = mount.get("subPath")
        env = {entry["name"]: entry.get("value") for entry in container["env"]}
        if role in ("openldap", "nova-ldap"):
            self.assertEqual(scratch, {"/run", "/tmp", "/etc/openldap/slapd.d",
                                       "/var/lib/openldap/openldap-data", "/var/lib/openldap/run"})
            self.assertNotIn("command", container)
            self.assertEqual(container["args"], ["--pre-startup-cmd", "mkdir -p /run/ldap-modules /run/ldap-schemas"])
            self.assertEqual(env["OPENLDAP_MODULES_DIR"], "/run/ldap-modules")
            self.assertEqual(env["OPENLDAP_SCHEMAS_DIR"], "/run/ldap-schemas")
            self.assertEqual(env["OPENLDAP_URLS"], "ldaps://:6360")
            self.assertEqual(env["LDAPTLS_REQCERT"], "demand")
            self.assertEqual(projected[env["LDAPTLS_CACERT"]], "ca.crt")
            self.assertEqual(projected["/container/services/openldap/assets/certs/tls.key"], "tls.key")
        else:
            self.assertEqual(scratch, {"/tmp", "/run/apache2", "/run/lock/apache2", "/var/log/apache2",
                                       "/var/cache/simplesamlphp", "/var/simplesamlphp/data",
                                       "/var/simplesamlphp/ticketcache"})
            self.assertEqual(container["command"], ["apache2-foreground"])
            self.assertEqual(projected["/etc/ssl/certs/local.pem"], "local.pem")
            self.assertIn("/etc/ssl/private", projected)
            self.assertEqual(projected["/var/simplesamlphp/cert/idp.key"], "idp.key")

    def test_nova_has_separate_trust_and_only_the_enterprise_bridge_can_bind(self):
        campaign = self.campaign
        (self.pki / "peers").mkdir()
        campaign.state["work_connect_peers"] = dict(peers.IMAGES)
        original = secrets.token_urlsafe(32)
        campaign.work_directory = ({"ldap_ca": (self.pki / "ca.crt").read_text()}, original)
        directory, password = peers.create_nova_directory(campaign)
        name = campaign.state["name"] + "-nova-ldap"
        host = f"{name}.{peers.NS}.svc.cluster.local"
        self.assertEqual(directory["ldap_endpoint"], f"ldaps://{host}:6360")
        self.assertTrue(len(password) == 43 and password != original)
        subject, data = campaign.secret.call_args.args
        self.assertEqual(subject, name)
        self.assertTrue("dn: uid=alex,dc=example,dc=org" in data["90-user.ldif"]
                        and data["bind"] == password and password in data["90-user.ldif"])
        self.assertNotIn("phase", data)
        self.assertNotIn("61-phase.ldif", data)
        ca = self.pki / "peers/nova-root/ca.crt"
        leaf = self.pki / "peers/nova-ldap.crt"
        self.assertEqual(directory["ldap_ca"], ca.read_text())
        self.assertEqual(data["ca.crt"], directory["ldap_ca"])
        for dns in (name, host):
            self.cli("openssl", ["verify", "-CAfile", str(ca), "-verify_hostname", dns, str(leaf)])
        for root, dns in ((self.pki / "ca.crt", host), (ca, campaign.state["name"] + "-openldap")):
            with self.assertRaises(subprocess.CalledProcessError):
                self.cli("openssl", ["verify", "-CAfile", str(root), "-verify_hostname", dns, str(leaf)])
        resources = {call.args[0]["kind"]: call.args[0] for call in campaign.create.call_args_list}
        pod = resources["Deployment"]["spec"]["template"]
        self.assert_read_only_startup("nova-ldap", pod["spec"])
        self.assertFalse(pod["spec"]["automountServiceAccountToken"])
        self.assertEqual(pod["spec"]["containers"][0]["image"], peers.IMAGES["openldap"])
        self.assertEqual(campaign.state["work_connect_peers"]["nova-ldap"], peers.IMAGES["openldap"])
        labels = {"aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": "nova-ldap"}
        self.assertEqual(pod["metadata"]["labels"], labels)
        self.assertEqual(resources["Service"]["spec"]["selector"], labels)
        policy = resources["NetworkPolicy"]["spec"]
        self.assertEqual(policy["podSelector"]["matchLabels"], labels)
        self.assertEqual(policy["egress"], [])
        self.assertEqual(policy["ingress"], [{"ports": [{"protocol": "TCP", "port": 6360}],
                                              "from": [{"podSelector": {"matchLabels": {
                                                  **labels, "aiforall.dev/k6-role": "work-orion"}}}]}])
        projection = json.dumps([resources, directory, campaign.state, [c.args for c in campaign.r.cli.call_args_list]])
        for private in (original, password, data["ready"], "PRIVATE KEY"):
            self.assertFalse(private in projection)
        with self.assertRaises(Refused):
            peers.create_nova_directory(campaign)

    @patch.object(peers, "HTTPSConnection")
    def test_pinned_peers_private_inputs_verified_ca_and_receipts(self, connection):
        password = secrets.token_urlsafe(24)
        campaign = self.campaign
        response = connection.return_value.getresponse.return_value
        response.status = 200
        response.read.side_effect = lambda limit: metadata(campaign.secret.call_args.args[1]["idp.crt"])[:limit]
        result = peers.create_peers(campaign, bridge_origin=BRIDGE, saml_origin=IDP, password=password)
        self.assertEqual(set(result), {"ldap_endpoint", "ldap_ca", "saml_metadata", "saml_certificate", "saml_entity_id"})
        self.assertTrue(all(isinstance(value, str) for value in result.values()))
        ldap, saml = [call.args[1] for call in campaign.secret.call_args_list]
        self.assertEqual(result["saml_entity_id"], ENTITY)
        self.assertEqual(result["saml_metadata"], metadata(saml["idp.crt"]).decode())
        self.assertEqual(result["saml_certificate"], saml["idp.crt"])
        self.assertEqual(result["ldap_ca"], (self.pki / "ca.crt").read_text())
        self.assertEqual(result["ldap_endpoint"], f"ldaps://{campaign.state['name']}-openldap.{peers.NS}.svc.cluster.local:6360")
        self.assertTrue(password == ldap["bind"] and password in ldap["90-user.ldif"])
        self.assertEqual(len({password, ldap["phase"], ldap["ready"]}), 3)
        self.assertIn("entryUUID by self read", ldap["66-self.ldif"])
        self.assertIn("exampleauth:StaticSource", saml["authsources.php"])
        self.assertIn("/work-connect/northwindsso", saml["saml20-sp-remote.php"])
        self.assertTrue(saml["local.key"] != saml["idp.key"] != ldap["tls.key"])
        self.assertTrue(all("ca.key" not in peer for peer in (ldap, saml)))
        for key, check, host in (("openldap", "-verify_hostname", result["ldap_endpoint"][8:-5]),
                                 ("saml", "-verify_hostname", "localhost")):
            self.cli("openssl", ["verify", "-CAfile", str(self.pki / "ca.crt"), check, host,
                                 str(self.pki / "peers" / (key + ".crt"))])
        with self.assertRaises(subprocess.CalledProcessError):
            self.cli("openssl", ["verify", "-CAfile", str(self.pki / "ca.crt"), "-verify_ip", "127.0.0.1",
                                 str(self.pki / "peers/saml.crt")])
        self.assertEqual(connection.call_args.args, ("localhost", 18447))
        context = connection.call_args.kwargs["context"]
        self.assertTrue(context.check_hostname)
        self.assertEqual(context.verify_mode, ssl.CERT_REQUIRED)
        self.assertEqual(context.get_ca_certs(binary_form=True), [ssl.PEM_cert_to_DER_cert(result["ldap_ca"])])
        connection.return_value.request.assert_called_once_with("GET", "/simplesaml/module.php/saml/idp/metadata")
        response.read.assert_called_once_with(peers.MAX_METADATA + 1)
        campaign.forward.assert_called_once_with("saml", 18447, 443)
        resources = [call.args[0] for call in campaign.create.call_args_list]
        self.assertEqual(Counter(item["kind"] for item in resources), {"Deployment": 2, "NetworkPolicy": 2, "Service": 1})
        self.assertEqual(campaign.rollout.call_count, 2)
        for item in resources:
            if item["kind"] == "Deployment":
                pod = item["spec"]["template"]
                role = pod["metadata"]["labels"]["aiforall.dev/k6-role"]
                self.assertEqual(item["metadata"]["name"], campaign.state["name"] + "-" + role)
                self.assert_read_only_startup(role, pod["spec"])
                self.assertFalse(pod["spec"]["automountServiceAccountToken"])
                container = pod["spec"]["containers"][0]
                self.assertRegex(container["image"], r"@sha256:[a-f0-9]{64}$")
                self.assertEqual(container["image"], campaign.state["work_connect_peers"][role])
                self.assertIn("readinessProbe", container)
                if role == "saml":
                    env = {entry["name"]: entry.get("value") for entry in container["env"]}
                    self.assertEqual(env["WORK_TEST_BASE"], "https://localhost:18447/simplesaml/")
                    self.assertEqual(env["WORK_TEST_ORIGIN"], "https://127.0.0.1:18446")
                else:
                    probe = container["readinessProbe"]["exec"]["command"][-1]
                    self.assertIn("entryUUID", probe)
                    self.assertNotIn("uid=alex", probe)
                    self.assertNotIn("uid=sam", probe)
            elif item["kind"] == "NetworkPolicy":
                self.assertEqual(item["spec"]["egress"], [])
                if item["metadata"]["name"].endswith("-openldap"):
                    self.assertEqual(item["spec"]["ingress"], [{
                        "ports": [{"protocol": "TCP", "port": 6360}],
                        "from": [{"podSelector": {"matchLabels": {
                            "aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": role,
                        }}} for role in ("work-connect", "work-orion")],
                    }])
                else:
                    self.assertEqual(item["spec"]["ingress"], [])
        projected = json.dumps([result, resources, campaign.state, [c.args for c in campaign.r.cli.call_args_list]])
        for private in (password, ldap["ready"], ldap["phase"], base64.b64encode(password.encode()).decode(), "PRIVATE KEY",
                        saml["SSP_SECRET_SALT"], saml["SSP_ADMIN_PASSWORD"]):
            self.assertFalse(private in projected)
        with self.assertRaises(Refused):
            peers.create_peers(campaign, bridge_origin=BRIDGE, saml_origin=IDP, password=password)
        self.assertEqual(campaign.secret.call_count, 2)
